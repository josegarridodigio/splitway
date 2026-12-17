//! [`Network`] on the real NetworkManager.

use std::{
    collections::{BTreeSet, HashMap},
    net::IpAddr,
    time::Duration,
};

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use ipnet::IpNet;
use splitway_core::{LocalNet, VpnId};
use tokio::time::sleep;
use tracing::debug;
use zbus::{Connection, OwnedObjectPath, Variant};

use crate::{
    ConnectionId, DNS_TUN, DnsScope, Network, NmError, NmEvent, Permissions, Physical,
    SavedProfile, Tunnel, VpnProfile, VpnState,
    bus::{Bus, NM, NOTHING, ROOT, Section, Settings, read},
    events,
    profile::set_never_default,
    reapply::{edit_routes, entry_net},
    tun,
};

const SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";
const SETTINGS_IFACE: &str = "org.freedesktop.NetworkManager.Settings";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
pub(crate) const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const VPN: &str = "org.freedesktop.NetworkManager.VPN.Connection";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
pub(crate) const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
pub(crate) const IP6: &str = "org.freedesktop.NetworkManager.IP6Config";

const REAPPLY_ATTEMPTS: u32 = 3;
/// A new device is there in a few milliseconds.
const DNS_TUN_WAIT: Duration = Duration::from_millis(20);
const DNS_TUN_CHECKS: u32 = 100;
/// How many tunnels inside tunnels are followed to find the physical connection.
const MAX_NESTING: u32 = 4;
/// Tun, WireGuard and loopback devices have no local network behind them.
const VIRTUAL_DEVICES: [u32; 3] = [16, 29, 32];
/// VPN plugins whose tunnel is a PPP link. NetworkManager leaves that device
/// disconnected, with no interface of its own, so its routes cannot be changed.
/// Seen with L2TP; the others are here because they run over pppd too.
const PPP_SERVICES: [&str; 4] = [
    "org.freedesktop.NetworkManager.l2tp",
    "org.freedesktop.NetworkManager.pptp",
    "org.freedesktop.NetworkManager.sstp",
    "org.freedesktop.NetworkManager.fortisslvpn",
];

#[derive(Debug, Clone)]
pub struct NetworkManager {
    bus: Bus,
}

/// The addressing of an active connection or device, IPv4 and IPv6 together.
#[derive(Debug, Default)]
struct Addressing {
    addresses: Vec<Section>,
    routes: Vec<Section>,
    dns: Vec<IpAddr>,
    gateways: Vec<IpAddr>,
}

impl NetworkManager {
    /// Uses an open connection to the system bus.
    pub fn new(connection: Connection) -> Self {
        Self {
            bus: Bus(connection),
        }
    }

    async fn list(
        &self,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Result<Vec<OwnedObjectPath>, NmError> {
        Ok(self
            .bus
            .get(path, interface, name)
            .await?
            .unwrap_or_default())
    }

    async fn all_settings(&self) -> Result<Vec<(OwnedObjectPath, Settings)>, NmError> {
        let paths: Vec<OwnedObjectPath> = self
            .bus
            .call(SETTINGS, SETTINGS_IFACE, "ListConnections", &())
            .await?;
        let mut all = Vec::with_capacity(paths.len());
        for path in paths {
            // A profile can be deleted while we read the list.
            match self
                .bus
                .call(path.as_str(), PROFILE, "GetSettings", &())
                .await
            {
                Ok(settings) => all.push((path, settings)),
                Err(NmError::Unavailable) => return Err(NmError::Unavailable),
                Err(error) => debug!(%error, "a profile could not be read"),
            }
        }
        Ok(all)
    }

    async fn profile(&self, vpn: &VpnId) -> Result<(OwnedObjectPath, Settings), NmError> {
        let all = self.all_settings().await?;
        all.into_iter()
            .find(|(_, s)| text(s, "connection", "uuid").as_deref() == Some(&vpn.0))
            .ok_or(NmError::UnknownVpn)
    }

    async fn active(&self, vpn: &VpnId) -> Result<Option<OwnedObjectPath>, NmError> {
        for path in self.list(ROOT, NM, "ActiveConnections").await? {
            let uuid: Option<String> = self.bus.get(path.as_str(), ACTIVE, "Uuid").await?;
            if uuid.as_deref() == Some(&vpn.0) {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    async fn addressing(&self, path: &str, interface: &str) -> Result<Addressing, NmError> {
        let mut all = Addressing::default();
        for (property, family) in [("Ip4Config", IP4), ("Ip6Config", IP6)] {
            let config: Option<OwnedObjectPath> = self.bus.get(path, interface, property).await?;
            let Some(config) = config.filter(|c| c.as_str() != NOTHING) else {
                continue;
            };
            let config = config.as_str();
            let entries = |name| self.bus.get::<Vec<Section>>(config, family, name);
            all.addresses
                .extend(entries("AddressData").await?.unwrap_or_default());
            all.routes
                .extend(entries("RouteData").await?.unwrap_or_default());
            if family == IP4 {
                let servers = entries("NameserverData").await?.unwrap_or_default();
                all.dns
                    .extend(servers.iter().filter_map(|s| ip(s, "address")));
            } else {
                let servers: Option<Vec<Vec<u8>>> =
                    self.bus.get(config, family, "Nameservers").await?;
                let servers = servers.unwrap_or_default().into_iter();
                all.dns.extend(
                    servers.filter_map(|s| Some(IpAddr::from(<[u8; 16]>::try_from(s).ok()?))),
                );
            }
            let gateway: Option<String> = self.bus.get(config, family, "Gateway").await?;
            all.gateways
                .extend(gateway.and_then(|g| g.parse::<IpAddr>().ok()));
        }
        Ok(all)
    }

    /// Finds the device of a connected VPN. NetworkManager lists the physical
    /// device under the VPN, so the tunnel is the one that has its addresses.
    async fn tunnel(&self, active: &str) -> Result<Option<Tunnel>, NmError> {
        let vpn = self.addressing(active, ACTIVE).await?;
        let own: BTreeSet<IpAddr> = vpn
            .addresses
            .iter()
            .filter_map(|a| ip(a, "address"))
            .collect();
        let parents = self.list(active, ACTIVE, "Devices").await?;
        for device in self.list(ROOT, NM, "Devices").await? {
            if parents.contains(&device) {
                continue;
            }
            let found = self.addressing(device.as_str(), DEVICE).await?.addresses;
            if !found
                .iter()
                .filter_map(|a| ip(a, "address"))
                .any(|a| own.contains(&a))
            {
                continue;
            }
            let interface: Option<String> =
                self.bus.get(device.as_str(), DEVICE, "IpInterface").await?;
            let Some(interface) = interface.filter(|name| !name.is_empty()) else {
                continue;
            };
            let peers: BTreeSet<IpAddr> =
                vpn.addresses.iter().filter_map(|a| ip(a, "peer")).collect();
            let routes = vpn
                .routes
                .iter()
                .filter_map(|r| entry_net(r, "dest"))
                .filter(|net| {
                    let host = net.prefix_len() == net.max_prefix_len();
                    let own_link =
                        host && (peers.contains(&net.addr()) || own.contains(&net.addr()));
                    net.prefix_len() > 0 && !own_link && !is_link_scope(net.addr())
                });
            return Ok(Some(Tunnel {
                device: device.to_string(),
                interface,
                routes: routes.collect(),
                dns: vpn.dns,
                has_ipv6: own.iter().any(|ip| ip.is_ipv6() && !is_link_scope(*ip)),
            }));
        }
        Ok(None)
    }

    async fn applied(&self, device: &str) -> Result<(Settings, u64), NmError> {
        self.bus
            .call(device, DEVICE, "GetAppliedConnection", &0u32)
            .await
    }

    /// Edits the live settings of a device, again if someone else did meanwhile.
    async fn reapply(
        &self,
        device: &str,
        edit: impl Fn(&mut Settings) -> Result<(), zbus::Error> + Send + Sync,
    ) -> Result<(), NmError> {
        for _ in 0..REAPPLY_ATTEMPTS {
            let (mut settings, version) = self.applied(device).await?;
            edit(&mut settings)?;
            match self
                .bus
                .call(device, DEVICE, "Reapply", &(settings, version, 0u32))
                .await
            {
                Err(NmError::Bus(zbus::Error::MethodError(name, ..)))
                    if name.as_str().ends_with(".VersionIdMismatch") => {}
                result => return result,
            }
        }
        Err(NmError::Contended)
    }

    /// The DNS tun's profiles. There is one at most, unless something went wrong.
    async fn dns_tun_profiles(&self) -> Result<Vec<OwnedObjectPath>, NmError> {
        let all = self.all_settings().await?.into_iter();
        let ours = all.filter(|(_, s)| {
            text(s, "connection", "id").as_deref() == Some(DNS_TUN)
                && text(s, "connection", "type").as_deref() == Some("tun")
        });
        Ok(ours.map(|(path, _)| path).collect())
    }

    async fn dns_tun_device(&self) -> Result<Option<OwnedObjectPath>, NmError> {
        for device in self.list(ROOT, NM, "Devices").await? {
            let name: Option<String> = self.bus.get(device.as_str(), DEVICE, "IpInterface").await?;
            if name.as_deref() == Some(DNS_TUN) {
                return Ok(Some(device));
            }
        }
        Ok(None)
    }

    /// The servers of the connected VPNs that are in these networks. There the way
    /// to them is the network's own, and NetworkManager pins no other.
    async fn servers_in(&self, subnets: &[IpNet]) -> Result<Vec<IpAddr>, NmError> {
        let mut connected = BTreeSet::new();
        for path in self.list(ROOT, NM, "ActiveConnections").await? {
            if self.bus.get(path.as_str(), ACTIVE, "Vpn").await? == Some(true)
                && let Some(VpnId(id)) = self.active_id(path.as_str()).await?
            {
                connected.insert(id);
            }
        }
        if connected.is_empty() {
            return Ok(Vec::new());
        }
        let all = self.all_settings().await?.into_iter();
        let profiles = all.filter(|(_, s)| {
            text(s, "connection", "uuid").is_some_and(|id| connected.contains(&id))
        });
        let servers: BTreeSet<IpAddr> = profiles.flat_map(|(_, s)| servers(&s)).collect();
        let near = |ip: &IpAddr| subnets.iter().any(|net| net.contains(ip));
        Ok(servers.into_iter().filter(near).collect())
    }

    async fn activate(&self, profile: &OwnedObjectPath) -> Result<OwnedObjectPath, NmError> {
        let any = OwnedObjectPath::try_from(NOTHING)?;
        self.bus
            .call(ROOT, NM, "ActivateConnection", &(profile, &any, &any))
            .await
    }

    async fn set_profile(&self, vpn: &VpnId, to: SavedProfile) -> Result<SavedProfile, NmError> {
        let (path, mut settings) = self.profile(vpn).await?;
        let was = set_never_default(&mut settings, to);
        if was != to {
            // The secrets are absent here, and NetworkManager keeps the ones it has.
            let () = self
                .bus
                .call(path.as_str(), PROFILE, "Update", &settings)
                .await?;
        }
        Ok(was)
    }
}

#[async_trait]
impl Network for NetworkManager {
    async fn profiles(&self) -> Result<Vec<VpnProfile>, NmError> {
        let all = self.all_settings().await?.into_iter();
        let vpns = all.filter(|(_, s)| text(s, "connection", "type").as_deref() == Some("vpn"));
        let profile = |(_, s): (_, Settings)| {
            let id = VpnId(text(&s, "connection", "uuid")?);
            let service = text(&s, "vpn", "service-type");
            Some(VpnProfile {
                id,
                name: text(&s, "connection", "id")?,
                routable: service.as_deref().is_none_or(is_routable),
            })
        };
        Ok(vpns.filter_map(profile).collect())
    }

    async fn status(&self, vpn: &VpnId) -> Result<(VpnState, Option<ConnectionId>), NmError> {
        let Some(active) = self.active(vpn).await? else {
            return Ok((VpnState::Down, None));
        };
        let path = active.as_str();
        let state = match self.bus.get::<u32>(path, VPN, "VpnState").await? {
            None | Some(6 | 7) => return Ok((VpnState::Down, None)),
            Some(2) => VpnState::NeedsAuth,
            Some(5) => self
                .tunnel(path)
                .await?
                .map_or(VpnState::Activated, VpnState::Up),
            Some(_) => VpnState::Connecting,
        };
        Ok((state, Some(ConnectionId(path.to_owned()))))
    }

    async fn physical(&self) -> Result<Option<Physical>, NmError> {
        let primary: Option<OwnedObjectPath> = self.bus.get(ROOT, NM, "PrimaryConnection").await?;
        let Some(mut active) = primary else {
            return Ok(None);
        };
        for _ in 0..MAX_NESTING {
            if self.bus.get(active.as_str(), ACTIVE, "Vpn").await? != Some(true) {
                break;
            }
            let parent = self
                .bus
                .get(active.as_str(), ACTIVE, "SpecificObject")
                .await?;
            let Some(parent) = parent else {
                return Ok(None);
            };
            active = parent;
        }
        if active.as_str() == NOTHING {
            return Ok(None);
        }
        let devices = self.list(active.as_str(), ACTIVE, "Devices").await?;
        let Some(device) = devices.first() else {
            return Ok(None);
        };
        let interface = self.bus.get(device.as_str(), DEVICE, "IpInterface").await?;
        let Some(interface) = interface else {
            return Ok(None);
        };
        let own = self.addressing(device.as_str(), DEVICE).await?;

        let mut local = LocalNet::default();
        // NetworkManager pins the way to each VPN server with a host route.
        let pinned = own.routes.iter().filter(|r| ip(r, "next-hop").is_some());
        let pinned = pinned.filter_map(|r| entry_net(r, "dest"));
        let hosts = pinned.filter(|net| net.prefix_len() == net.max_prefix_len());
        local.vpn_servers = hosts.map(|net| net.addr()).collect();
        for device in self.list(ROOT, NM, "Devices").await? {
            let kind: Option<u32> = self.bus.get(device.as_str(), DEVICE, "DeviceType").await?;
            if kind.is_none_or(|kind| VIRTUAL_DEVICES.contains(&kind)) {
                continue;
            }
            let found = self.addressing(device.as_str(), DEVICE).await?;
            local.gateways.extend(found.gateways);
            let subnets = found
                .addresses
                .iter()
                .filter_map(|a| entry_net(a, "address"));
            local
                .subnets
                .extend(subnets.filter(|net| !is_link_scope(net.addr())));
        }
        let near = self.servers_in(&local.subnets).await?;
        local.vpn_servers.extend(near);
        Ok(Some(Physical {
            interface,
            dns: own.dns,
            local,
        }))
    }

    async fn connect(&self, vpn: &VpnId) -> Result<ConnectionId, NmError> {
        let (profile, _) = self.profile(vpn).await?;
        let active = self.activate(&profile).await?;
        Ok(ConnectionId(active.to_string()))
    }

    async fn disconnect(&self, vpn: &VpnId) -> Result<(), NmError> {
        let Some(active) = self.active(vpn).await? else {
            return Ok(());
        };
        self.bus
            .call(ROOT, NM, "DeactivateConnection", &active)
            .await
    }

    async fn settings(&self, vpn: &VpnId) -> Result<SavedProfile, NmError> {
        let (_, mut settings) = self.profile(vpn).await?;
        Ok(set_never_default(&mut settings, SavedProfile::SPLIT))
    }

    async fn manage(&self, vpn: &VpnId) -> Result<SavedProfile, NmError> {
        self.set_profile(vpn, SavedProfile::SPLIT).await
    }

    async fn restore(&self, vpn: &VpnId, saved: &SavedProfile) -> Result<(), NmError> {
        self.set_profile(vpn, *saved).await.map(drop)
    }

    async fn apply_routes(
        &self,
        tunnel: &Tunnel,
        add: &BTreeSet<IpNet>,
        remove: &BTreeSet<IpNet>,
    ) -> Result<(), NmError> {
        if add.is_empty() && remove.is_empty() {
            return Ok(());
        }
        self.reapply(&tunnel.device, |settings| {
            edit_routes(settings, add, remove)
        })
        .await
    }

    async fn ensure_dns_tun(&self, scope: &DnsScope) -> Result<(), NmError> {
        if *scope == DnsScope::Domains(BTreeSet::new()) {
            return self.remove_dns_tun().await;
        }
        let profiles = self.dns_tun_profiles().await?;
        if let ([_], Some(device)) = (&profiles[..], self.dns_tun_device().await?) {
            let search = tun::search(scope);
            let (applied, _) = self.applied(device.as_str()).await?;
            let current: Option<Vec<String>> = applied
                .get("ipv4")
                .and_then(|ipv4| read(ipv4, "dns-search"));
            let same =
                current.is_some_and(|c| BTreeSet::from_iter(&c) == BTreeSet::from_iter(&search));
            if same {
                return Ok(());
            }
            return self
                .reapply(device.as_str(), |settings| {
                    let ipv4 = settings.entry("ipv4".to_owned()).or_default();
                    let search = Variant::from(search.clone()).try_into_owned()?;
                    ipv4.insert("dns-search".to_owned(), search);
                    Ok(())
                })
                .await;
        }
        self.remove_dns_tun().await?;
        let settings = tun::settings(scope)?;
        let profile: OwnedObjectPath = self
            .bus
            .call(SETTINGS, SETTINGS_IFACE, "AddConnectionUnsaved", &settings)
            .await?;
        self.activate(&profile).await?;
        // Only until it exists. It stays "activating" for seconds after it works,
        // but while it is in no list it would look gone, and be made again.
        let mut left = DNS_TUN_CHECKS;
        while left > 0 && self.dns_tun_device().await?.is_none() {
            left -= 1;
            sleep(DNS_TUN_WAIT).await;
        }
        Ok(())
    }

    async fn remove_dns_tun(&self) -> Result<(), NmError> {
        for profile in self.dns_tun_profiles().await? {
            let () = self
                .bus
                .call(profile.as_str(), PROFILE, "Delete", &())
                .await?;
        }
        Ok(())
    }

    async fn has_dns_tun(&self) -> Result<bool, NmError> {
        Ok(self.dns_tun_device().await?.is_some())
    }

    async fn events(&self) -> Result<BoxStream<'static, NmEvent>, NmError> {
        events::follow(self).await
    }

    async fn permissions(&self) -> Result<Permissions, NmError> {
        let all: HashMap<String, String> = self.bus.call(ROOT, NM, "GetPermissions", &()).await?;
        let has = |name: &str| all.get(&format!("{NM}.{name}")).is_some_and(|v| v == "yes");
        Ok(Permissions {
            own: has("network-control") && has("settings.modify.own"),
            shared: has("settings.modify.system"),
        })
    }
}

impl NetworkManager {
    pub(crate) fn connection(&self) -> &Connection {
        &self.bus.0
    }

    /// Which profile an active connection comes from, while it exists.
    pub(crate) async fn active_id(&self, path: &str) -> Result<Option<VpnId>, NmError> {
        Ok(self.bus.get(path, ACTIVE, "Uuid").await?.map(VpnId))
    }

    /// Which profile each active connection comes from.
    pub(crate) async fn active_ids(&self) -> Result<HashMap<String, VpnId>, NmError> {
        let mut ids = HashMap::new();
        for path in self.list(ROOT, NM, "ActiveConnections").await? {
            if let Some(id) = self.active_id(path.as_str()).await? {
                ids.insert(path.to_string(), id);
            }
        }
        Ok(ids)
    }
}

/// The servers a profile gives as addresses: `host:port:protocol`, one or more.
fn servers(settings: &Settings) -> Vec<IpAddr> {
    let data = settings
        .get("vpn")
        .and_then(|vpn| read::<HashMap<String, String>>(vpn, "data"));
    let remote = data
        .and_then(|mut data| data.remove("remote"))
        .unwrap_or_default();
    let host = |server: &str| {
        let server = server.replace('\\', "");
        let whole = server.parse().ok();
        whole.or_else(|| server.split(':').next()?.parse().ok())
    };
    remote.split([',', ' ']).filter_map(host).collect()
}

/// Whether a VPN of this plugin has a device whose routes can be changed.
fn is_routable(service: &str) -> bool {
    !PPP_SERVICES.contains(&service)
}

fn text(settings: &Settings, section: &str, key: &str) -> Option<String> {
    read(settings.get(section)?, key)
}

fn ip(entry: &Section, key: &str) -> Option<IpAddr> {
    read::<String>(entry, key)?.parse().ok()
}

/// Addresses that only mean something on one link.
fn is_link_scope(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_link_local() || ip.is_multicast(),
        IpAddr::V6(ip) => ip.is_unicast_link_local() || ip.is_multicast(),
    }
}
