//! A NetworkManager that lives on a private bus.
//!
//! It keeps a table of properties and answers the methods Splitway may call.
//! Any other method, `GetSecrets` above all, is recorded as a violation.

use std::{
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
};

use futures_util::StreamExt;
use splitway_nm::NetworkManager;
use zbus::{
    Connection, Message, MessageStream, OwnedObjectPath, OwnedVariant, Variant,
    connection::Builder, message,
};

pub const NM: &str = "org.freedesktop.NetworkManager";
pub const ROOT: &str = "/org/freedesktop/NetworkManager";
pub const OFFICE: &str = "00000000-0000-4000-8000-00000000000a";

pub type Settings = HashMap<String, HashMap<String, OwnedVariant>>;

#[derive(Default)]
pub struct World {
    props: BTreeMap<(String, String), OwnedVariant>,
    pub profiles: BTreeMap<String, Settings>,
    pub applied: BTreeMap<String, (Settings, u64)>,
    pub calls: Vec<String>,
    pub violations: Vec<String>,
    /// How many `Reapply` calls fail because someone else changed the device first.
    pub races: u32,
    pub deny: bool,
    /// How many signals follow each activation. A real one brings hundreds: every
    /// device, address and route changes several times.
    pub burst: usize,
    /// How many times the list of devices is read before a new one is in it.
    pub device_delay: u32,
    late: Vec<&'static str>,
    next: u32,
}

pub fn path(text: &str) -> OwnedObjectPath {
    format!("{ROOT}/{text}")
        .trim_end_matches('/')
        .try_into()
        .unwrap()
}

pub fn value<'a>(value: impl Into<Variant<'a>>) -> OwnedVariant {
    value.into().try_into_owned().unwrap()
}

/// A list of dictionaries, the form of `AddressData` and its siblings.
pub fn entries(list: &[&[(&str, Variant<'static>)]]) -> OwnedVariant {
    let list: Vec<HashMap<String, Variant>> = list
        .iter()
        .map(|e| {
            e.iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect()
        })
        .collect();
    value(list)
}

pub fn address(ip: &'static str, prefix: u32) -> Vec<(&'static str, Variant<'static>)> {
    vec![("address", ip.into()), ("prefix", prefix.into())]
}

pub fn route(dest: &'static str, prefix: u32) -> Vec<(&'static str, Variant<'static>)> {
    vec![("dest", dest.into()), ("prefix", prefix.into())]
}

fn section(values: Vec<(&str, OwnedVariant)>) -> HashMap<String, OwnedVariant> {
    values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

impl World {
    pub fn set(&mut self, at: &str, name: &str, to: OwnedVariant) {
        self.props
            .insert((path(at).to_string(), name.to_owned()), to);
    }

    pub fn paths(&mut self, at: &str, name: &str, to: &[&str]) {
        self.set(
            at,
            name,
            value(to.iter().map(|p| path(p)).collect::<Vec<_>>()),
        );
    }

    fn device(&mut self, number: u32, kind: u32, interface: &'static str, config: &str) {
        let at = format!("Devices/{number}");
        self.set(&at, "DeviceType", value(kind));
        self.set(&at, "IpInterface", value(interface));
        self.set(&at, "Ip4Config", value(path(config)));
        self.set(
            &at,
            "Ip6Config",
            value(OwnedObjectPath::try_from("/").unwrap()),
        );
    }

    fn config(
        &mut self,
        at: &str,
        gateway: &'static str,
        dns: &'static str,
        addresses: OwnedVariant,
        routes: OwnedVariant,
    ) {
        self.set(at, "Gateway", value(gateway));
        self.set(at, "NameserverData", entries(&[&[("address", dns.into())]]));
        self.set(at, "AddressData", addresses);
        self.set(at, "RouteData", routes);
    }

    /// One wired connection, one bridge and the profile of a VPN that is down.
    #[allow(clippy::too_many_lines)] // One machine, described in one place.
    fn desktop() -> Self {
        let mut w = Self {
            next: 10,
            ..Self::default()
        };
        w.set(
            "",
            "ActiveConnections",
            value(vec![path("ActiveConnection/1")]),
        );
        w.set("", "PrimaryConnection", value(path("ActiveConnection/1")));
        w.paths("", "Devices", &["Devices/1", "Devices/3"]);
        w.active(
            1,
            "wired",
            "802-3-ethernet",
            false,
            "Devices/1",
            "IP4Config/1",
        );
        w.device(1, 1, "eth0", "IP4Config/1");
        let default: &[_] = &[
            ("dest", "0.0.0.0".into()),
            ("prefix", 0u32.into()),
            ("next-hop", "192.0.2.1".into()),
        ];
        let server: &[_] = &[
            ("dest", "203.0.113.9".into()),
            ("prefix", 32u32.into()),
            ("next-hop", "192.0.2.1".into()),
        ];
        w.config(
            "IP4Config/1",
            "192.0.2.1",
            "192.0.2.53",
            entries(&[&address("192.0.2.20", 24)]),
            entries(&[&route("192.0.2.0", 24), default, server]),
        );
        w.device(3, 13, "br0", "IP4Config/3");
        w.config(
            "IP4Config/3",
            "",
            "192.0.2.53",
            entries(&[&address("198.51.100.1", 25)]),
            entries(&[]),
        );
        w.profiles.insert(
            path("Settings/1").to_string(),
            HashMap::from([(
                "connection".to_owned(),
                section(vec![
                    ("id", value("wired")),
                    ("uuid", value("wired")),
                    ("type", value("802-3-ethernet")),
                ]),
            )]),
        );
        let data = HashMap::from([
            (
                "remote",
                "vpn.example.com:1194, 192.0.2.77\\:1194:udp 203.0.113.200:443",
            ),
            ("password-flags", "1"),
        ]);
        w.profiles.insert(
            path("Settings/2").to_string(),
            HashMap::from([
                (
                    "connection".to_owned(),
                    section(vec![
                        ("id", value("Office")),
                        ("uuid", value(OFFICE)),
                        ("type", value("vpn")),
                    ]),
                ),
                (
                    "vpn".to_owned(),
                    section(vec![
                        ("data", value(data)),
                        (
                            "service-type",
                            value("org.freedesktop.NetworkManager.openvpn"),
                        ),
                    ]),
                ),
                (
                    "ipv4".to_owned(),
                    section(vec![
                        ("method", value("auto")),
                        ("route-metric", value(-1i64)),
                    ]),
                ),
                (
                    "ipv6".to_owned(),
                    section(vec![
                        ("method", value("auto")),
                        ("never-default", value(true)),
                    ]),
                ),
            ]),
        );
        w
    }

    fn active(
        &mut self,
        number: u32,
        uuid: &'static str,
        kind: &'static str,
        vpn: bool,
        device: &str,
        config: &str,
    ) {
        let at = format!("ActiveConnection/{number}");
        self.set(&at, "Uuid", value(uuid));
        self.set(&at, "Type", value(kind));
        self.set(&at, "Vpn", value(vpn));
        self.set(&at, "State", value(2u32));
        self.set(&at, "SpecificObject", value(path("ActiveConnection/1")));
        self.paths(&at, "Devices", &[device]);
        self.set(&at, "Ip4Config", value(path(config)));
        self.set(
            &at,
            "Ip6Config",
            value(OwnedObjectPath::try_from("/").unwrap()),
        );
    }

    /// Brings the VPN up in the given NetworkManager VPN state, as a full tunnel or not.
    pub fn office_is(&mut self, state: u32, full_tunnel: bool) {
        self.active(2, OFFICE, "vpn", true, "Devices/1", "IP4Config/2");
        self.set("ActiveConnection/2", "VpnState", value(state));
        self.paths(
            "",
            "ActiveConnections",
            &[
                "ActiveConnection/1",
                "ActiveConnection/2",
                "ActiveConnection/3",
            ],
        );
        // The tunnel's own device appears as a separate, external connection.
        self.active(3, "external", "tun", false, "Devices/2", "IP4Config/4");
        self.device(2, 16, "tun0", "IP4Config/4");
        self.paths("", "Devices", &["Devices/1", "Devices/2", "Devices/3"]);
        let own: &[_] = &[
            ("address", "198.51.100.200".into()),
            ("prefix", 32u32.into()),
            ("peer", "198.51.100.201".into()),
        ];
        let routes = [
            &route("198.51.100.201", 32)[..],
            &route("0.0.0.0", 0),
            &route("203.0.113.128", 25),
        ];
        self.config(
            "IP4Config/2",
            "",
            "198.51.100.129",
            entries(&[own]),
            entries(&routes),
        );
        self.config(
            "IP4Config/4",
            "",
            "198.51.100.129",
            entries(&[own]),
            entries(&routes),
        );
        if full_tunnel {
            self.set("", "PrimaryConnection", value(path("ActiveConnection/2")));
        }
        let ipv4 = section(vec![
            ("method", value("manual")),
            ("gateway", value("198.51.100.201")),
            ("address-data", entries(&[&address("198.51.100.200", 32)])),
            ("addresses", value(vec![vec![1u32, 32, 2]])),
            ("route-data", entries(&[&route("203.0.113.128", 25)])),
            ("routes", value(vec![vec![1u32, 25, 2, 0]])),
        ]);
        let applied = HashMap::from([
            ("ipv4".to_owned(), ipv4),
            (
                "connection".to_owned(),
                section(vec![("id", value("tun0"))]),
            ),
        ]);
        self.applied
            .insert(path("Devices/2").to_string(), (applied, 7));
    }
}

pub struct Fake {
    pub world: Arc<Mutex<World>>,
    pub connection: Connection,
    address: String,
    bus: Child,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.bus.kill();
        let _ = self.bus.wait();
    }
}

type Answer = Result<Message, (&'static str, &'static str)>;

impl Fake {
    pub async fn start() -> (Self, NetworkManager) {
        let mut bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon");
        let mut address = String::new();
        BufReader::new(bus.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let address = address.trim().to_owned();
        let world = Arc::new(Mutex::new(World::desktop()));
        let connection = Self::serve(&address, world.clone()).await;
        let client = Builder::address(address.as_str()).build().await.unwrap();
        (
            Self {
                world,
                connection,
                address,
                bus,
            },
            NetworkManager::new(client),
        )
    }

    async fn serve(address: &str, world: Arc<Mutex<World>>) -> Connection {
        let connection = Builder::address(address).build().await.unwrap();
        let mut calls = MessageStream::from(&connection);
        let replies = connection.clone();
        tokio::spawn(async move {
            while let Some(Ok(call)) = calls.next().await {
                if call.header().message_type() != message::Type::MethodCall {
                    continue;
                }
                let (answer, signals) = world.lock().unwrap().answer(&call);
                let reply = answer.unwrap_or_else(|(name, text)| {
                    Message::error(&call.header(), name).build(&text).unwrap()
                });
                replies.send(&reply).await.unwrap();
                for signal in signals {
                    replies.send(&signal).await.unwrap();
                }
            }
        });
        connection.request_name(NM).await.unwrap();
        connection
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    /// Replaces the service, as a restart of NetworkManager does.
    pub async fn restart(&mut self) {
        self.connection.release_name(NM).await.unwrap();
        self.connection = Self::serve(&self.address, self.world.clone()).await;
    }

    pub async fn vpn_state_signal(&self, state: u32, reason: u32) {
        let signal = vpn_state_changed("ActiveConnection/2", state, reason);
        self.connection.send(&signal).await.unwrap();
    }
}

fn vpn_state_changed(at: &str, state: u32, reason: u32) -> Message {
    Message::signal(
        path(at),
        "org.freedesktop.NetworkManager.VPN.Connection",
        "VpnStateChanged",
    )
    .build(&(state, reason))
    .unwrap()
}

fn changed(at: &str, interface: &str, name: &str, to: &OwnedVariant) -> Message {
    let values = HashMap::from([(name, &**to)]);
    Message::signal(
        path(at),
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
    )
    .build(&(interface, values, Vec::<String>::new()))
    .unwrap()
}

impl World {
    #[allow(clippy::too_many_lines)] // One arm per method reads better than a dozen functions.
    fn answer(&mut self, call: &Message) -> (Answer, Vec<Message>) {
        let header = call.header();
        let at = header.path().unwrap().to_string();
        let member = header.member().unwrap().to_string();
        let reply = || Message::method_return(&header);
        let unknown = Err(("org.freedesktop.DBus.Error.UnknownObject", "no such object"));
        if member != "Get" {
            self.calls.push(member.clone());
        }
        let denied = self.deny && !member.starts_with("Get") && member != "ListConnections";
        if denied {
            return (
                Err((
                    "org.freedesktop.NetworkManager.PermissionDenied",
                    "not authorized",
                )),
                vec![],
            );
        }
        let mut signals = vec![];
        let answer = match member.as_str() {
            "Get" => {
                let (_, name): (String, String) = call.body().deserialize().unwrap();
                if name == "Devices" && !self.late.is_empty() {
                    if self.device_delay == 0 {
                        let devices = std::mem::take(&mut self.late);
                        self.paths("", "Devices", &devices);
                    } else {
                        self.device_delay -= 1;
                    }
                }
                match self.props.get(&(at, name)) {
                    Some(value) => Ok(reply().build(&value).unwrap()),
                    None => unknown,
                }
            }
            "ListConnections" => {
                let all: Vec<_> = self
                    .profiles
                    .keys()
                    .map(|p| OwnedObjectPath::try_from(p.as_str()).unwrap())
                    .collect();
                Ok(reply().build(&all).unwrap())
            }
            "GetSettings" => match self.profiles.get(&at) {
                Some(settings) => Ok(reply().build(settings).unwrap()),
                None => unknown,
            },
            "Update" => {
                self.profiles.insert(at, call.body().deserialize().unwrap());
                Ok(reply().build(&()).unwrap())
            }
            "Delete" => {
                self.profiles.remove(&at);
                self.paths("", "ActiveConnections", &["ActiveConnection/1"]);
                Ok(reply().build(&()).unwrap())
            }
            "AddConnectionUnsaved" => {
                self.next += 1;
                let at = path(&format!("Settings/{}", self.next));
                self.profiles
                    .insert(at.to_string(), call.body().deserialize().unwrap());
                Ok(reply().build(&at).unwrap())
            }
            "ActivateConnection" => {
                let (profile, _, _): (OwnedObjectPath, OwnedObjectPath, OwnedObjectPath) =
                    call.body().deserialize().unwrap();
                let settings = self.profiles[profile.as_str()].clone();
                let kind = String::try_from(settings["connection"]["type"].clone()).unwrap();
                for number in 0..self.burst {
                    let device = format!("Devices/{}", number % 40);
                    let (interface, name) = match number % 3 {
                        0 => ("org.freedesktop.NetworkManager.Device", "State"),
                        1 => ("org.freedesktop.NetworkManager.IP4Config", "RouteData"),
                        _ => (
                            "org.freedesktop.NetworkManager.Device.Statistics",
                            "TxBytes",
                        ),
                    };
                    signals.push(changed(&device, interface, name, &value(1u32)));
                }
                if kind == "vpn" {
                    self.office_is(3, false);
                    signals.push(vpn_state_changed("ActiveConnection/2", 3, 1));
                    Ok(reply().build(&path("ActiveConnection/2")).unwrap())
                } else {
                    self.active(9, "dns-tun", "tun", false, "Devices/9", "IP4Config/9");
                    // It says "activating" for seconds, although the device is there.
                    self.set("ActiveConnection/9", "State", value(1u32));
                    self.paths(
                        "",
                        "ActiveConnections",
                        &["ActiveConnection/1", "ActiveConnection/9"],
                    );
                    self.device(9, 16, "splitway0", "IP4Config/9");
                    if self.device_delay > 0 {
                        self.late = vec!["Devices/1", "Devices/3", "Devices/9"];
                    } else {
                        self.paths("", "Devices", &["Devices/1", "Devices/3", "Devices/9"]);
                    }
                    self.applied
                        .insert(path("Devices/9").to_string(), (settings, 1));
                    Ok(reply().build(&path("ActiveConnection/9")).unwrap())
                }
            }
            "DeactivateConnection" => {
                self.paths("", "ActiveConnections", &["ActiveConnection/1"]);
                let now =
                    self.props[&(path("").to_string(), "ActiveConnections".to_owned())].clone();
                signals.push(changed("", NM, "ActiveConnections", &now));
                Ok(reply().build(&()).unwrap())
            }
            "GetAppliedConnection" => match self.applied.get(&at) {
                Some(applied) => Ok(reply().build(applied).unwrap()),
                None => unknown,
            },
            "Reapply" => {
                let (settings, version, _): (Settings, u64, u32) =
                    call.body().deserialize().unwrap();
                let (applied, current) = self.applied.get_mut(&at).unwrap();
                if self.races > 0 {
                    self.races -= 1;
                    *current += 1;
                }
                if version == *current {
                    (*applied, *current) = (settings, version + 1);
                    Ok(reply().build(&()).unwrap())
                } else {
                    Err((
                        "org.freedesktop.NetworkManager.Device.VersionIdMismatch",
                        "changed meanwhile",
                    ))
                }
            }
            other => {
                self.violations.push(other.to_owned());
                Err((
                    "org.freedesktop.DBus.Error.UnknownMethod",
                    "not allowed here",
                ))
            }
        };
        (answer, signals)
    }
}
