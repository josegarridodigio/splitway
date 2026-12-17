//! The client against a NetworkManager on a private bus.

mod support;

use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

use futures_util::{StreamExt, stream::BoxStream};
use ipnet::IpNet;
use splitway_core::VpnId;
use splitway_nm::{
    ConnectionId, DnsScope, FailReason, Network, NetworkManager, NmError, NmEvent, SavedProfile,
    Tunnel, VpnState,
};
use support::{Fake, OFFICE, Settings, address, entries, path, value};
use tokio::time::timeout;
use zbus::OwnedVariant;

fn office() -> VpnId {
    VpnId(OFFICE.into())
}

fn nets(list: &[&str]) -> BTreeSet<IpNet> {
    list.iter().map(|n| n.parse().unwrap()).collect()
}

fn domains(list: &[&str]) -> DnsScope {
    DnsScope::Domains(list.iter().map(|n| n.parse().unwrap()).collect())
}

async fn tunnel(nm: &NetworkManager) -> Tunnel {
    match nm.state(&office()).await.unwrap() {
        VpnState::Up(tunnel) => tunnel,
        other => panic!("{other:?}"),
    }
}

fn applied_routes(fake: &Fake) -> BTreeSet<IpNet> {
    let settings = fake.world().applied[path("Devices/2").as_str()].0.clone();
    let routes: Vec<HashMap<String, OwnedVariant>> =
        settings["ipv4"]["route-data"].clone().try_into().unwrap();
    let net = |r: &HashMap<String, OwnedVariant>| {
        let dest = String::try_from(r["dest"].clone()).unwrap();
        format!("{dest}/{}", u32::try_from(&*r["prefix"]).unwrap())
            .parse()
            .unwrap()
    };
    routes.iter().map(net).collect()
}

fn office_settings(fake: &Fake) -> Settings {
    fake.world().profiles[path("Settings/2").as_str()].clone()
}

async fn next(events: &mut BoxStream<'static, NmEvent>) -> NmEvent {
    timeout(Duration::from_secs(5), events.next())
        .await
        .expect("an event")
        .unwrap()
}

#[tokio::test]
async fn lists_only_vpn_profiles() {
    let (_fake, nm) = Fake::start().await;
    let profiles = nm.profiles().await.unwrap();
    assert_eq!(
        profiles
            .iter()
            .map(|p| (p.name.as_str(), &p.id, p.routable))
            .collect::<Vec<_>>(),
        [("Office", &office(), true)]
    );
}

#[tokio::test]
async fn a_vpn_over_ppp_is_not_routable() {
    let (fake, nm) = Fake::start().await;
    for (service, routable) in [
        ("org.freedesktop.NetworkManager.l2tp", false),
        ("org.freedesktop.NetworkManager.pptp", false),
        ("org.freedesktop.NetworkManager.sstp", false),
        ("org.freedesktop.NetworkManager.fortisslvpn", false),
        ("org.freedesktop.NetworkManager.openconnect", true),
        ("org.freedesktop.NetworkManager.openvpn", true),
    ] {
        let profile = path("Settings/2").to_string();
        fake.world()
            .profiles
            .get_mut(&profile)
            .and_then(|settings| settings.get_mut("vpn"))
            .unwrap()
            .insert("service-type".to_owned(), value(service));
        let profiles = nm.profiles().await.unwrap();
        assert_eq!(profiles[0].routable, routable, "{service}");
    }
}

#[tokio::test]
async fn states_follow_networkmanager() {
    let (fake, nm) = Fake::start().await;
    assert_eq!(nm.state(&office()).await.unwrap(), VpnState::Down);
    for (code, expected) in [
        (1, VpnState::Connecting),
        (2, VpnState::NeedsAuth),
        (4, VpnState::Connecting),
        (7, VpnState::Down),
    ] {
        fake.world().office_is(code, false);
        assert_eq!(nm.state(&office()).await.unwrap(), expected, "code {code}");
    }
    fake.world().office_is(5, false);
    let expected = Tunnel {
        device: path("Devices/2").to_string(),
        interface: "tun0".into(),
        dns: vec!["198.51.100.129".parse().unwrap()],
        has_ipv6: false,
        routes: vec!["203.0.113.128/25".parse().unwrap()],
    };
    assert_eq!(nm.state(&office()).await.unwrap(), VpnState::Up(expected));
    // The device shows up a moment after the VPN says it is connected.
    fake.world().paths("", "Devices", &["Devices/1"]);
    assert_eq!(nm.state(&office()).await.unwrap(), VpnState::Connecting);
}

#[tokio::test]
async fn physical_is_found_behind_a_full_tunnel() {
    let (fake, nm) = Fake::start().await;
    for up in [false, true] {
        let mut servers = vec![std::net::IpAddr::from([203, 0, 113, 9])];
        if up {
            fake.world().office_is(5, true);
            // In the local network no route says where the server is.
            servers.push([192, 0, 2, 77].into());
        }
        let physical = nm.physical().await.unwrap().unwrap();
        assert_eq!(physical.interface, "eth0");
        assert_eq!(physical.dns, [std::net::IpAddr::from([192, 0, 2, 53])]);
        assert_eq!(
            physical.local.gateways,
            [std::net::IpAddr::from([192, 0, 2, 1])]
        );
        assert_eq!(physical.local.vpn_servers, servers);
        assert_eq!(
            physical
                .local
                .subnets
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            nets(&["192.0.2.0/24", "198.51.100.0/25"])
        );
    }
    fake.world().set(
        "",
        "PrimaryConnection",
        value(zbus::OwnedObjectPath::try_from("/").unwrap()),
    );
    assert_eq!(nm.physical().await.unwrap(), None);
}

#[tokio::test]
async fn reapply_keeps_foreign_routes() {
    let (fake, nm) = Fake::start().await;
    fake.world().office_is(5, false);
    let tunnel = tunnel(&nm).await;
    nm.apply_routes(
        &tunnel,
        &nets(&["203.0.113.7/32", "203.0.113.8/32"]),
        &nets(&[]),
    )
    .await
    .unwrap();
    assert_eq!(
        applied_routes(&fake),
        nets(&["203.0.113.128/25", "203.0.113.7/32", "203.0.113.8/32"])
    );
    nm.apply_routes(
        &tunnel,
        &nets(&["203.0.113.8/32"]),
        &nets(&["203.0.113.7/32"]),
    )
    .await
    .unwrap();
    assert_eq!(
        applied_routes(&fake),
        nets(&["203.0.113.128/25", "203.0.113.8/32"])
    );
}

#[tokio::test]
async fn reapply_clears_gateway_and_sets_never_default() {
    let (fake, nm) = Fake::start().await;
    fake.world().office_is(5, false);
    nm.apply_routes(&tunnel(&nm).await, &nets(&["203.0.113.7/32"]), &nets(&[]))
        .await
        .unwrap();
    let (settings, _) = fake.world().applied[path("Devices/2").as_str()].clone();
    let ipv4 = &settings["ipv4"];
    assert_eq!(ipv4["never-default"], value(true));
    // The deprecated forms would override the ones we changed.
    for key in ["gateway", "routes", "addresses"] {
        assert!(!ipv4.contains_key(key), "{key} is still there");
    }
    assert_eq!(
        ipv4["address-data"],
        entries(&[&address("198.51.100.200", 32)])
    );
    assert_eq!(settings["connection"]["id"], value("tun0"));
}

#[tokio::test]
async fn nothing_to_change_makes_no_call() {
    let (fake, nm) = Fake::start().await;
    fake.world().office_is(5, false);
    nm.apply_routes(&tunnel(&nm).await, &nets(&[]), &nets(&[]))
        .await
        .unwrap();
    assert_eq!(fake.world().calls, [""; 0]);
}

#[tokio::test]
async fn version_mismatch_is_retried() {
    let (fake, nm) = Fake::start().await;
    fake.world().office_is(5, false);
    let tunnel = tunnel(&nm).await;
    fake.world().races = 1;
    nm.apply_routes(&tunnel, &nets(&["203.0.113.7/32"]), &nets(&[]))
        .await
        .unwrap();
    assert_eq!(
        fake.world().calls,
        [
            "GetAppliedConnection",
            "Reapply",
            "GetAppliedConnection",
            "Reapply"
        ]
    );
    fake.world().races = 100;
    let result = nm
        .apply_routes(&tunnel, &nets(&["203.0.113.8/32"]), &nets(&[]))
        .await;
    assert!(matches!(result, Err(NmError::Contended)), "{result:?}");
}

#[tokio::test]
async fn manage_preserves_other_settings_and_restore_is_exact() {
    let (fake, nm) = Fake::start().await;
    let original = office_settings(&fake);
    let saved = nm.manage(&office()).await.unwrap();
    assert_eq!(
        saved,
        SavedProfile {
            never_default4: false,
            never_default6: true
        }
    );
    let mut expected = original.clone();
    expected
        .get_mut("ipv4")
        .unwrap()
        .insert("never-default".into(), value(true));
    assert_eq!(office_settings(&fake), expected);
    nm.restore(&office(), &saved).await.unwrap();
    expected
        .get_mut("ipv4")
        .unwrap()
        .insert("never-default".into(), value(false));
    assert_eq!(office_settings(&fake), expected);
    let gone = nm.manage(&VpnId("missing".into())).await;
    assert!(matches!(gone, Err(NmError::UnknownVpn)), "{gone:?}");
}

#[tokio::test]
async fn connect_and_disconnect() {
    let (fake, nm) = Fake::start().await;
    nm.connect(&office()).await.unwrap();
    assert_eq!(nm.state(&office()).await.unwrap(), VpnState::Connecting);
    nm.disconnect(&office()).await.unwrap();
    assert_eq!(nm.state(&office()).await.unwrap(), VpnState::Down);
    // Already down: nothing to do.
    nm.disconnect(&office()).await.unwrap();
    assert_eq!(
        fake.world()
            .calls
            .iter()
            .filter(|c| *c == "DeactivateConnection")
            .count(),
        1
    );
}

#[tokio::test]
async fn dns_tun_is_owned_by_the_user() {
    let (fake, nm) = Fake::start().await;
    nm.ensure_dns_tun(&domains(&["example.com", "a.example.net"]))
        .await
        .unwrap();
    assert!(
        fake.world()
            .calls
            .contains(&"AddConnectionUnsaved".to_owned())
    );
    let (settings, _) = fake.world().applied[path("Devices/9").as_str()].clone();
    let user = nix::unistd::User::from_uid(nix::unistd::getuid())
        .unwrap()
        .unwrap();
    assert_eq!(settings["connection"]["interface-name"], value("splitway0"));
    assert_eq!(settings["connection"]["type"], value("tun"));
    assert_eq!(settings["connection"]["autoconnect"], value(false));
    assert_eq!(
        settings["connection"]["permissions"],
        value(vec![format!("user:{}:", user.name)])
    );
    assert_eq!(settings["tun"]["mode"], value(1u32));
    assert_eq!(settings["tun"]["owner"], value(user.uid.to_string()));
    let ipv4 = &settings["ipv4"];
    assert_eq!(ipv4["method"], value("manual"));
    assert_eq!(
        ipv4["address-data"],
        entries(&[&address("198.18.53.1", 30)])
    );
    assert_eq!(ipv4["dns-data"], value(vec!["198.18.53.2"]));
    assert_eq!(
        ipv4["dns-search"],
        value(vec!["~a.example.net", "~example.com"])
    );
    assert_eq!(ipv4["dns-priority"], value(-50i32));
    assert_eq!(ipv4["never-default"], value(true));
    assert_eq!(settings["ipv6"]["method"], value("disabled"));
}

#[tokio::test]
async fn dns_tun_is_updated_in_place_and_removed() {
    let (fake, nm) = Fake::start().await;
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    fake.world().calls.clear();
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    assert!(!fake.world().calls.contains(&"Reapply".to_owned()));
    nm.ensure_dns_tun(&domains(&["example.com", "example.net"]))
        .await
        .unwrap();
    assert!(
        !fake
            .world()
            .calls
            .contains(&"AddConnectionUnsaved".to_owned())
    );
    let (settings, _) = fake.world().applied[path("Devices/9").as_str()].clone();
    assert_eq!(
        settings["ipv4"]["dns-search"],
        value(vec!["~example.com", "~example.net"])
    );
    nm.remove_dns_tun().await.unwrap();
    assert_eq!(fake.world().profiles.len(), 2);
    nm.remove_dns_tun().await.unwrap();
}

#[tokio::test]
async fn no_domains_means_no_dns_tun() {
    let (fake, nm) = Fake::start().await;
    nm.ensure_dns_tun(&domains(&[])).await.unwrap();
    assert_eq!(fake.world().profiles.len(), 2);
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    nm.ensure_dns_tun(&domains(&[])).await.unwrap();
    assert_eq!(fake.world().profiles.len(), 2);
}

#[tokio::test]
async fn credential_failure_is_distinguished() {
    let (fake, nm) = Fake::start().await;
    let mut events = nm.events().await.unwrap();
    fake.world().office_is(3, false);
    fake.vpn_state_signal(3, 1).await;
    assert_eq!(next(&mut events).await, NmEvent::VpnChanged(office()));
    // NetworkManager may have dropped the object by the time the signal arrives.
    fake.world().set("ActiveConnection/2", "Uuid", value(""));
    for (reason, expected) in [
        (9, FailReason::Credentials),
        (10, FailReason::Credentials),
        (6, FailReason::Other(6)),
    ] {
        fake.vpn_state_signal(6, reason).await;
        assert_eq!(
            next(&mut events).await,
            NmEvent::VpnFailed(office(), expected)
        );
    }
    for (reason, by_user) in [(2, true), (3, false)] {
        fake.vpn_state_signal(7, reason).await;
        assert_eq!(
            next(&mut events).await,
            NmEvent::VpnStopped {
                vpn: office(),
                connection: ConnectionId(path("ActiveConnection/2").to_string()),
                by_user
            }
        );
    }
}

#[tokio::test]
async fn network_changes_and_restarts_are_events() {
    let (mut fake, nm) = Fake::start().await;
    fake.world().office_is(5, false);
    let mut events = nm.events().await.unwrap();
    nm.disconnect(&office()).await.unwrap();
    assert_eq!(next(&mut events).await, NmEvent::NetworkChanged);
    fake.restart().await;
    assert_eq!(next(&mut events).await, NmEvent::Restarted);
    assert_eq!(nm.profiles().await.unwrap().len(), 1);
}

#[tokio::test]
async fn refusals_and_absence_are_told_apart() {
    let (fake, nm) = Fake::start().await;
    fake.world().deny = true;
    let denied = nm.connect(&office()).await;
    assert!(matches!(denied, Err(NmError::Denied(_))), "{denied:?}");
    fake.connection.release_name(support::NM).await.unwrap();
    let absent = nm.profiles().await;
    assert!(matches!(absent, Err(NmError::Unavailable)), "{absent:?}");
}

#[tokio::test]
async fn secrets_are_never_requested() {
    let (fake, nm) = Fake::start().await;
    let saved = nm.manage(&office()).await.unwrap();
    nm.connect(&office()).await.unwrap();
    fake.world().office_is(5, true);
    nm.apply_routes(&tunnel(&nm).await, &nets(&["203.0.113.7/32"]), &nets(&[]))
        .await
        .unwrap();
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    nm.remove_dns_tun().await.unwrap();
    nm.disconnect(&office()).await.unwrap();
    nm.restore(&office(), &saved).await.unwrap();
    assert_eq!(fake.world().violations, [""; 0]);
}

#[tokio::test]
async fn the_dns_tun_is_not_waited_for() {
    let (fake, nm) = Fake::start().await;
    assert!(!nm.has_dns_tun().await.unwrap());
    let start = std::time::Instant::now();
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(nm.has_dns_tun().await.unwrap());
    fake.world().paths("", "Devices", &["Devices/1"]);
    assert!(!nm.has_dns_tun().await.unwrap());
}

#[tokio::test]
async fn the_dns_tun_can_answer_for_everything_and_go_back() {
    let (fake, nm) = Fake::start().await;
    let search = || {
        let (settings, _) = fake.world().applied[path("Devices/9").as_str()].clone();
        settings["ipv4"]["dns-search"].clone()
    };
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    nm.ensure_dns_tun(&DnsScope::Everything).await.unwrap();
    assert_eq!(search(), value(vec!["~."]));
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    assert_eq!(search(), value(vec!["~example.com"]));
}

#[tokio::test]
async fn the_end_of_a_vpn_that_was_already_up_is_recognised() {
    let (fake, nm) = Fake::start().await;
    fake.world().office_is(5, false);
    let mut events = nm.events().await.unwrap();
    // NetworkManager drops the object before the signal arrives.
    fake.world().set("ActiveConnection/2", "Uuid", value(""));
    fake.vpn_state_signal(7, 2).await;
    let stopped = NmEvent::VpnStopped {
        vpn: office(),
        connection: ConnectionId(path("ActiveConnection/2").to_string()),
        by_user: true,
    };
    assert_eq!(next(&mut events).await, stopped);
}

/// What the engine does: it subscribes, and is busy with calls meanwhile.
#[tokio::test]
async fn calls_are_answered_while_the_signals_of_a_vpn_pile_up() {
    let (fake, nm) = Fake::start().await;
    fake.world().burst = 500;
    let mut events = nm.events().await.unwrap();
    let busy = async {
        nm.manage(&office()).await.unwrap();
        nm.connect(&office()).await.unwrap();
        nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
        nm.profiles().await.unwrap();
        // And another one right after it.
        nm.connect(&office()).await.unwrap();
        nm.state(&office()).await.unwrap();
        nm.physical().await.unwrap();
    };
    let done = timeout(Duration::from_secs(5), busy).await;
    done.expect("NetworkManager was not heard among its own signals");

    // Nothing that matters is lost, and the rest does not come one by one.
    fake.vpn_state_signal(7, 2).await;
    let mut before = 0;
    let stopped = NmEvent::VpnStopped {
        vpn: office(),
        connection: ConnectionId(path("ActiveConnection/2").to_string()),
        by_user: true,
    };
    while next(&mut events).await != stopped {
        before += 1;
    }
    assert!(before < 20, "{before} events");
}

#[tokio::test]
async fn a_dns_tun_that_takes_a_moment_is_not_made_again() {
    let (fake, nm) = Fake::start().await;
    fake.world().device_delay = 3;
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    assert!(nm.has_dns_tun().await.unwrap());
    nm.ensure_dns_tun(&domains(&["example.com"])).await.unwrap();
    let made = |call: &&String| call.contains("AddConnectionUnsaved");
    assert_eq!(fake.world().calls.iter().filter(made).count(), 1);
}
