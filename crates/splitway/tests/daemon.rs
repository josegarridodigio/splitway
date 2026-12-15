//! The daemon on a simulated system.

mod support;

use std::{fs, net::IpAddr, time::Duration};

use splitway::daemon::{
    Command, CommandError, Notice, Paths, Request, RuleState, VpnHealth, cleanup,
};
use splitway_api::{Cause, Origin, Path};
use splitway_core::{Config, LocalNet, Traffic, VpnConfig, VpnId, Warning};
use splitway_dns::{Policy, Route};
use splitway_nm::VpnState;
use splitway_tailscale::{TsProfileId, TsState};
use support::{ALWAYS_ON, Fake, ORIGINAL, OnConnect, Rig, config, office, physical};

/// The route to the VPN's own DNS server, present while it is connected.
const DNS: &str = "198.51.100.1/32";

fn lost() -> Notice {
    Notice::VpnLost("OFFICE".into())
}

fn all() -> Notice {
    Notice::AllTraffic("OFFICE".into())
}

fn back() -> Notice {
    Notice::VpnBack("OFFICE".into())
}

#[tokio::test(start_paused = true)]
async fn adding_a_rule_applies_without_reconnect() {
    let rig = Rig::start(&[]).await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
    let outcome = rig.add("203.0.113.7").await;
    assert!(outcome.changed);
    assert_eq!(rig.routes(), [DNS, "203.0.113.7/32"]);
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    assert_eq!(rig.connections(), 1);
    let saved = Config::load(&rig.dir.path().join("config.toml")).unwrap();
    assert_eq!(saved.rules.iter().count(), 1);

    rig.send(Command::RemoveRule(outcome.rule.unwrap())).await;
    assert_eq!(rig.routes(), [DNS]);
}

#[tokio::test(start_paused = true)]
async fn adding_twice_changes_nothing() {
    let rig = Rig::start(&[]).await;
    let first = rig.add("build.example.com").await;
    let second = rig.add("https://BUILD.example.com/job").await;
    assert_eq!((second.changed, second.rule), (false, first.rule));
    let other = Command::AddRule {
        target: "build.example.com".into(),
        via: VpnId("lab".into()).into(),
    };
    assert_eq!(
        rig.daemon.send(other).await,
        Err(CommandError::Duplicate("build.example.com".into()))
    );
    assert_eq!(rig.snapshot().rules.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn bad_requests_are_refused_with_a_reason() {
    let rig = Rig::start(&[]).await;
    let add = |target: &str, vpn: &str| Command::AddRule {
        target: target.into(),
        via: VpnId(vpn.into()).into(),
    };
    let sent = rig.daemon.send(add("nonsense", "office")).await;
    assert!(matches!(sent, Err(CommandError::Invalid(_))), "{sent:?}");
    let sent = rig.daemon.send(add("192.0.2.1", "office")).await;
    assert!(matches!(sent, Err(CommandError::Forbidden(_))), "{sent:?}");
    assert_eq!(
        rig.daemon.send(add("203.0.113.7", "nope")).await,
        Err(CommandError::UnknownVpn)
    );
    assert_eq!(
        rig.daemon.send(Command::UndoRemove).await,
        Err(CommandError::NothingToUndo)
    );
    let missing = Command::RemoveRule(splitway_core::RuleId(99));
    assert_eq!(
        rig.daemon.send(missing).await,
        Err(CommandError::UnknownRule)
    );
    let outcome = rig.add("192.0.2.77").await;
    assert_eq!(
        outcome.warnings,
        [Warning::OverlapsLocalSubnet(
            "192.0.2.0/24".parse().unwrap()
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn a_change_that_cannot_be_saved_is_not_made() {
    let rig = Rig::start(&[]).await;
    // A directory in the file's place makes the rename fail.
    fs::create_dir(rig.dir.path().join("config.toml")).unwrap();
    let command = Command::AddRule {
        target: "203.0.113.7".into(),
        via: office().into(),
    };
    assert!(matches!(
        rig.daemon.send(command).await,
        Err(CommandError::Storage(_))
    ));
    assert_eq!(rig.snapshot().rules, []);
    assert_eq!(rig.routes(), [DNS]);
}

#[tokio::test(start_paused = true)]
async fn removing_then_undo_restores_the_rule_and_its_route() {
    let rig = Rig::start(&[("*.example.com", "office"), ("203.0.113.7", "office")]).await;
    rig.learn(0, [203, 0, 113, 20]).await;
    let removed = rig.rule(0);
    rig.send(Command::RemoveRule(removed.id)).await;
    assert_eq!(rig.routes(), [DNS, "203.0.113.7/32"]);
    rig.send(Command::UndoRemove).await;
    assert_eq!(rig.rule(0), removed);
    assert_eq!(rig.routes(), [DNS, "203.0.113.7/32", "203.0.113.20/32"]);
}

#[tokio::test(start_paused = true)]
async fn disabled_rules_have_no_route_and_no_dns() {
    let rig = Rig::start(&[("build.example.com", "office")]).await;
    rig.learn(0, [203, 0, 113, 20]).await;
    assert_eq!(
        rig.fake.world().domains.iter().collect::<Vec<_>>(),
        ["build.example.com"]
    );
    rig.send(Command::SetRuleEnabled(rig.rule(0).id, false))
        .await;
    assert_eq!(rig.state(0), RuleState::Disabled);
    assert_eq!(rig.routes(), [DNS]);
    assert!(rig.fake.world().domains.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_learned_address_is_routed_when_learned_returns() {
    let rig = Rig::start(&[("*.example.com", "office")]).await;
    assert_eq!(rig.state(0), RuleState::Pending);
    let start = tokio::time::Instant::now();
    rig.learn(0, [203, 0, 113, 20]).await;
    assert!(start.elapsed() < Duration::from_millis(100));
    assert_eq!(rig.routes(), [DNS, "203.0.113.20/32"]);
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    assert_eq!(rig.rule(0).addresses, [IpAddr::from([203, 0, 113, 20])]);
}

#[tokio::test(start_paused = true)]
async fn via_vpn_needs_kernel_confirmation() {
    let rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.fake.world().kernel_ignores_routes = true;
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.settle().await;
    let rule = rig.rule(0);
    assert_eq!(rule.state, RuleState::Error);
    assert!(rule.cause.unwrap().to_string().contains("eth0"));
}

#[tokio::test(start_paused = true)]
async fn lost_routes_are_put_back() {
    let rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.fake
        .world()
        .routes
        .values_mut()
        .for_each(std::collections::BTreeSet::clear);
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.wait(2).await;
    assert_eq!(rig.routes(), [DNS, "203.0.113.7/32"]);
    assert_eq!(rig.state(0), RuleState::ViaVpn);
}

#[tokio::test(start_paused = true)]
async fn refused_routes_are_pending_and_tried_again() {
    let rig = Rig::start(&[]).await;
    rig.fake.world().refuse_routes = true;
    rig.add("203.0.113.7").await;
    assert_eq!(rig.state(0), RuleState::Pending);
    rig.fake.world().refuse_routes = false;
    rig.wait(6).await;
    assert_eq!(rig.state(0), RuleState::ViaVpn);
}

#[tokio::test(start_paused = true)]
async fn three_failed_checks_withdraw_routes_and_two_successes_restore_them() {
    let mut rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.wait(5).await;
    rig.fake.world().vpns.get_mut("office").unwrap().alive = false;
    rig.wait(30).await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
    rig.wait(15).await;
    assert_eq!(rig.health(), VpnHealth::Unresponsive);
    assert_eq!(rig.state(0), RuleState::Direct);
    // Only the way to its DNS server stays, to notice when it is back.
    assert_eq!(rig.routes(), [DNS]);
    rig.wait(6).await;
    assert_eq!(rig.notices(), [lost()]);

    rig.fake.world().vpns.get_mut("office").unwrap().alive = true;
    rig.wait(30).await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    assert_eq!(rig.notices(), [back()]);
}

#[tokio::test(start_paused = true)]
async fn health_check_waits_for_a_first_answer() {
    let fake = Fake::new();
    fake.world().vpns.get_mut("office").unwrap().alive = false;
    let rig = Rig::with(
        fake,
        config(&[("203.0.113.7", "office")], &["office"]),
        tempfile::tempdir().unwrap(),
    )
    .await;
    rig.wait(300).await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
}

#[tokio::test(start_paused = true)]
async fn backoff_is_5_10_20_up_to_300_seconds() {
    let rig = Rig::start(&[]).await;
    rig.fake.world().vpns.get_mut("office").unwrap().on_connect = OnConnect::Fails;
    rig.fake.world().calls.clear();
    rig.fake.world().down("office", false);
    rig.wait(2000).await;
    let calls = rig.fake.world().calls.clone();
    let at: Vec<u64> = calls
        .iter()
        .filter(|(_, c)| c == "connect office")
        .map(|(t, _)| t.as_secs())
        .collect();
    let gaps: Vec<u64> = at.windows(2).map(|w| w[1] - w[0]).collect();
    assert!((5..=7).contains(&at[0]), "{at:?}");
    for (gap, expected) in gaps.iter().zip([10, 20, 40, 80, 160, 300, 300]) {
        assert!(gap.abs_diff(expected) <= 1, "{gaps:?}");
    }
    assert!(gaps.len() >= 7, "{gaps:?}");
}

#[tokio::test(start_paused = true)]
async fn auth_failure_stops_retries_until_turned_on_again() {
    let mut rig = Rig::start(&[]).await;
    rig.fake.world().vpns.get_mut("office").unwrap().on_connect = OnConnect::RejectsPassword;
    rig.fake.world().down("office", false);
    rig.wait(3600).await;
    assert_eq!(rig.connections(), 2);
    assert_eq!(rig.health(), VpnHealth::AuthFailed);
    assert!(rig.notices().contains(&Notice::AuthFailed("OFFICE".into())));
    rig.fake.world().vpns.get_mut("office").unwrap().on_connect = OnConnect::Works;
    rig.send(Command::SetVpnOn(office(), true)).await;
    rig.settle().await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
}

#[tokio::test(start_paused = true)]
async fn manual_off_is_silent_and_stops_reconnect() {
    let mut rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.send(Command::SetVpnOn(office(), false)).await;
    rig.wait(3600).await;
    assert_eq!(
        (rig.health(), rig.state(0)),
        (VpnHealth::Off, RuleState::Direct)
    );
    // The same from GNOME's own menu, after turning it on there.
    rig.fake.world().up("office");
    rig.settle().await;
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    rig.fake.world().down("office", true);
    rig.wait(3600).await;
    assert_eq!(rig.connections(), 1);
    assert_eq!(rig.notices(), [all()]);
}

#[tokio::test(start_paused = true)]
async fn a_drop_after_being_turned_on_outside_is_recovered() {
    let rig = Rig::start(&[]).await;
    rig.send(Command::SetVpnOn(office(), false)).await;
    rig.fake.world().up("office");
    rig.settle().await;
    rig.fake.world().down("office", false);
    rig.wait(10).await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
}

#[tokio::test(start_paused = true)]
async fn short_drop_is_silent() {
    let mut rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.fake.world().down("office", false);
    rig.wait(3).await;
    assert_eq!(rig.state(0), RuleState::Direct);
    rig.fake.world().up("office");
    rig.wait(60).await;
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    assert_eq!(rig.notices(), [all()]);
}

#[tokio::test(start_paused = true)]
async fn one_notice_per_drop_and_recovery() {
    let mut rig = Rig::start(&[]).await;
    rig.fake.world().vpns.get_mut("office").unwrap().on_connect = OnConnect::Fails;
    rig.fake.world().down("office", false);
    rig.wait(600).await;
    assert_eq!(rig.notices(), [lost()]);
    rig.fake.world().up("office");
    rig.wait(60).await;
    assert_eq!(rig.notices(), [all(), back()]);

    rig.send(Command::SetNotifications(false)).await;
    rig.fake.world().down("office", false);
    rig.wait(60).await;
    assert_eq!(rig.notices(), []);
}

#[tokio::test(start_paused = true)]
async fn sleep_is_silent_and_waking_reconnects() {
    let mut rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.daemon.suspending(true).await;
    rig.fake.world().network_is(None);
    rig.fake.world().down("office", false);
    rig.wait(3600).await;
    assert_eq!(rig.connections(), 1);
    rig.daemon.suspending(false).await;
    rig.wait(3).await;
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.wait(10).await;
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    assert_eq!(rig.notices(), []);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_tried_without_a_network() {
    let rig = Rig::start(&[]).await;
    rig.fake.world().network_is(None);
    rig.fake.world().down("office", false);
    rig.wait(600).await;
    assert_eq!(rig.connections(), 1);
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.wait(7).await;
    assert_eq!(rig.connections(), 2);
}

#[tokio::test(start_paused = true)]
async fn network_change_rereads_physical_dns() {
    let rig = Rig::start(&[("build.example.com", "office")]).await;
    let policy = rig.daemon.policy();
    assert_eq!(
        policy.physical().unwrap().servers,
        ["192.0.2.53:53".parse().unwrap()]
    );
    rig.fake.world().down("office", false);
    rig.fake
        .world()
        .network_is(Some(physical([198, 51, 100, 53])));
    rig.settle().await;
    assert_eq!(
        policy.physical().unwrap().servers,
        ["198.51.100.53:53".parse().unwrap()]
    );
    let name = "build.example.com".parse().unwrap();
    assert!(matches!(
        policy.classify(&name),
        Route::Vpn { upstream: None, .. }
    ));
    rig.wait(10).await;
    let Route::Vpn {
        upstream: Some(upstream),
        ..
    } = policy.classify(&name)
    else {
        panic!()
    };
    assert_eq!(
        (upstream.interface.as_str(), &upstream.servers[..]),
        ("tun-office", &["198.51.100.1:53".parse().unwrap()][..])
    );
}

#[tokio::test(start_paused = true)]
async fn a_dead_vpn_sends_its_destinations_direct_even_inside_another() {
    let rig = Rig::start(&[("203.0.113.0/24", "lab"), ("203.0.113.10", "office")]).await;
    assert_eq!(
        (rig.state(0), rig.state(1)),
        (RuleState::ViaVpn, RuleState::ViaVpn)
    );
    rig.send(Command::SetVpnOn(office(), false)).await;
    assert_eq!(rig.state(1), RuleState::Direct);
    // The DNS server's route, and the range without one address.
    assert_eq!(rig.fake.world().routes_of("lab").len(), 1 + 8);
}

#[tokio::test(start_paused = true)]
async fn conflicts_are_shown_on_the_later_rule() {
    let rig = Rig::start(&[("a.example.com", "office"), ("b.example.com", "lab")]).await;
    rig.learn(0, [203, 0, 113, 10]).await;
    rig.learn(1, [203, 0, 113, 10]).await;
    assert_eq!(
        (rig.state(0), rig.state(1)),
        (RuleState::ViaVpn, RuleState::Conflict)
    );
    assert!(
        rig.rule(1)
            .cause
            .unwrap()
            .to_string()
            .contains("a.example.com")
    );
}

#[tokio::test(start_paused = true)]
async fn exact_domains_refresh_every_5_minutes() {
    let rig = Rig::start(&[("build.example.com", "office"), ("*.example.net", "office")]).await;
    let refreshed = || rig.fake.world().refreshed.clone();
    assert_eq!(refreshed(), ["build.example.com"]);
    rig.wait(301).await;
    assert_eq!(refreshed().len(), 2);
    rig.add("new.example.com").await;
    rig.settle().await;
    assert_eq!(refreshed().last().unwrap(), "new.example.com");
}

#[tokio::test(start_paused = true)]
async fn learned_addresses_and_stale_routes_survive_a_restart() {
    let rig = Rig::start(&[("*.example.com", "office"), ("203.0.113.7", "office")]).await;
    rig.learn(0, [203, 0, 113, 20]).await;
    rig.settle().await;
    let Rig {
        fake, daemon, dir, ..
    } = rig;
    // Killed without a chance to clean up, and a rule edited away meanwhile.
    drop(daemon);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let rig = Rig::with(
        fake,
        config(&[("*.example.com", "office")], &["office"]),
        dir,
    )
    .await;
    assert_eq!(rig.routes(), [DNS, "203.0.113.20/32"]);
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    assert_eq!(rig.connections(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_restart_of_networkmanager_is_repaired() {
    let rig = Rig::start(&[("build.example.com", "office"), ("203.0.113.7", "office")]).await;
    rig.fake.world().networkmanager_restarts();
    rig.settle().await;
    assert_eq!(rig.fake.world().domains.len(), 1);
    assert_eq!(rig.routes(), [DNS, "203.0.113.7/32"]);
}

#[tokio::test(start_paused = true)]
async fn managing_and_unmanaging_a_vpn_reconnects_it_and_restores_the_profile() {
    let fake = Fake::new();
    fake.world().up("office");
    let mut rig = Rig::with(
        fake,
        config(&[("203.0.113.7", "office")], &[]),
        tempfile::tempdir().unwrap(),
    )
    .await;
    assert_eq!(rig.state(0), RuleState::Direct);
    assert_eq!(rig.fake.world().calls, []);

    rig.send(Command::SetVpnConfig(office(), ALWAYS_ON)).await;
    rig.wait(10).await;
    assert!(rig.fake.world().vpns["office"].profile.never_default4);
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    assert_eq!(rig.connections(), 1);

    rig.send(Command::SetVpnConfig(office(), VpnConfig::default()))
        .await;
    rig.wait(10).await;
    assert_eq!(rig.fake.world().vpns["office"].profile, ORIGINAL);
    assert!(matches!(
        rig.fake.world().vpns["office"].state,
        VpnState::Up(_)
    ));
    assert_eq!(rig.state(0), RuleState::Direct);
    assert_eq!(rig.routes(), [""; 0]);
    assert_eq!(rig.notices(), []);
}

#[tokio::test(start_paused = true)]
async fn changing_only_preferences_does_not_reconnect() {
    let rig = Rig::start(&[]).await;
    let config = VpnConfig {
        reconnect: false,
        ..ALWAYS_ON
    };
    rig.send(Command::SetVpnConfig(office(), config)).await;
    rig.fake.world().down("office", false);
    rig.wait(600).await;
    assert_eq!(rig.connections(), 1);
    assert_eq!(rig.fake.world().count("disconnect office"), 0);
}

#[tokio::test(start_paused = true)]
async fn connect_at_login_is_optional() {
    let mut config = config(&[], &["office"]);
    config.vpns.insert(
        office(),
        VpnConfig {
            connect_at_login: false,
            ..ALWAYS_ON
        },
    );
    let rig = Rig::with(Fake::new(), config, tempfile::tempdir().unwrap()).await;
    rig.wait(600).await;
    assert_eq!(rig.connections(), 0);
    rig.send(Command::SetVpnOn(office(), true)).await;
    rig.settle().await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
}

#[tokio::test(start_paused = true)]
async fn shutdown_returns_dns_to_normal() {
    let rig = Rig::start(&[("build.example.com", "office")]).await;
    let policy = rig.daemon.policy();
    rig.daemon.clone().shutdown().await;
    assert!(rig.fake.world().domains.is_empty());
    assert_eq!(
        rig.daemon.send(Command::UndoRemove).await,
        Err(CommandError::Stopped)
    );
    // An answer still in flight must not hang.
    policy.learned(splitway_core::RuleId(1), &[]).await;
}

async fn with_tailscale(rules: &[(&str, &str)]) -> Rig {
    Rig::with(
        Fake::new().with_tailscale(),
        config(rules, &["office"]),
        tempfile::tempdir().unwrap(),
    )
    .await
}

fn switch_to(id: &str) -> Command {
    Command::SwitchTailscale(TsProfileId(id.into()))
}

#[tokio::test(start_paused = true)]
async fn without_tailscale_there_is_nothing_to_show() {
    let rig = Rig::start(&[]).await;
    assert_eq!(rig.snapshot().tailscale, None);
    assert!(rig.add("100.100.100.100").await.changed);
    let refused = rig.daemon.send(Command::SetTailscaleOn(true)).await;
    assert!(
        matches!(refused, Err(CommandError::Tailscale(_))),
        "{refused:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn switching_profile_recomputes_shadowed_rules() {
    let rig = with_tailscale(&[("203.0.113.7", "office"), ("198.51.100.7", "office")]).await;
    assert_eq!(
        (rig.state(0), rig.state(1)),
        (RuleState::Shadowed, RuleState::ViaVpn)
    );
    let forbidden = Command::AddRule {
        target: "100.64.0.9".into(),
        via: office().into(),
    };
    assert!(matches!(
        rig.daemon.send(forbidden).await,
        Err(CommandError::OnlyTailscale(_))
    ));

    assert!(rig.send(switch_to("home")).await.changed);
    assert_eq!(
        (rig.state(0), rig.state(1)),
        (RuleState::ViaVpn, RuleState::ViaVpn)
    );
    let active = |rig: &Rig| {
        rig.snapshot()
            .tailscale
            .unwrap()
            .profiles
            .into_iter()
            .find(|p| p.active)
            .unwrap()
            .label
    };
    assert_eq!(active(&rig), "HOME");
    assert!(!rig.send(switch_to("home")).await.changed);
    rig.send(switch_to("work")).await;
    assert_eq!(rig.state(0), RuleState::Shadowed);

    assert_eq!(
        rig.daemon.send(switch_to("nope")).await,
        Err(CommandError::UnknownProfile)
    );
}

#[tokio::test(start_paused = true)]
async fn an_exit_node_shadows_every_rule_and_says_which() {
    let rig = with_tailscale(&[("198.51.100.7", "office")]).await;
    rig.fake.world().tailscale.as_mut().unwrap().exit_node = Some("server".into());
    rig.wait(16).await;
    assert_eq!(rig.state(0), RuleState::Shadowed);
    assert!(rig.rule(0).cause.unwrap().to_string().contains("server"));
    rig.fake.world().tailscale.as_mut().unwrap().exit_node = None;
    rig.wait(16).await;
    assert_eq!(rig.state(0), RuleState::ViaVpn);
}

#[tokio::test(start_paused = true)]
async fn tailscale_is_turned_on_and_off() {
    let rig = with_tailscale(&[]).await;
    assert!(!rig.send(Command::SetTailscaleOn(true)).await.changed);
    assert!(rig.send(Command::SetTailscaleOn(false)).await.changed);
    assert_eq!(rig.snapshot().tailscale.unwrap().state, TsState::Stopped);
    rig.fake.world().tailscale.as_mut().unwrap().can_control = false;
    rig.wait(16).await;
    let refused = rig.daemon.send(Command::SetTailscaleOn(true)).await;
    assert_eq!(refused, Err(CommandError::TailscaleReadOnly));
    assert_eq!(
        rig.daemon.send(switch_to("home")).await,
        Err(CommandError::TailscaleReadOnly)
    );
}

#[tokio::test(start_paused = true)]
async fn switching_is_refused_when_profiles_cannot_be_read() {
    let rig = with_tailscale(&[]).await;
    rig.fake.world().tailscale.as_mut().unwrap().can_switch = false;
    rig.wait(16).await;
    let refused = rig.daemon.send(switch_to("home")).await;
    assert!(
        matches!(refused, Err(CommandError::Tailscale(_))),
        "{refused:?}"
    );
    assert!(rig.send(Command::SetTailscaleOn(false)).await.changed);
}

#[tokio::test(start_paused = true)]
async fn a_hung_tailscale_never_blocks_rules() {
    let rig = with_tailscale(&[]).await;
    rig.fake.world().tailscale_hangs = true;
    rig.wait(15).await;
    for last in 0..10 {
        let start = tokio::time::Instant::now();
        rig.add(&format!("198.51.100.{}", 100 + last)).await;
        assert!(start.elapsed() < Duration::from_millis(50));
        rig.wait(1).await;
    }
    // What was known stays until there is news.
    assert_eq!(rig.snapshot().tailscale.unwrap().state, TsState::Running);
}

#[tokio::test(start_paused = true)]
async fn rules_can_change_while_a_profile_switches() {
    let rig = with_tailscale(&[]).await;
    let daemon = rig.daemon.clone();
    let switching = tokio::spawn(async move { daemon.send(switch_to("home")).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(rig.snapshot().tailscale.unwrap().state, TsState::Starting);
    let start = tokio::time::Instant::now();
    rig.add("198.51.100.7").await;
    assert!(start.elapsed() < Duration::from_millis(50));
    assert!(switching.await.unwrap().unwrap().changed);
    assert_eq!(rig.snapshot().tailscale.unwrap().state, TsState::Running);
}

fn request(command: Command) -> Request {
    Request {
        command,
        origin: Origin::Mcp,
        dry_run: false,
        confirmed: false,
    }
}

#[tokio::test(start_paused = true)]
async fn a_rehearsal_changes_nothing() {
    let rig = Rig::start(&[("203.0.113.7", "office")]).await;
    let before = rig.snapshot();
    let calls = rig.fake.world().calls.len();
    let commands = [
        Command::AddRule {
            target: "198.51.100.7".into(),
            via: office().into(),
        },
        Command::RemoveRule(rig.rule(0).id),
        Command::SetVpnOn(office(), false),
        Command::SetVpnConfig(office(), VpnConfig::default()),
        Command::SetNotifications(false),
        Command::ApplyConfig {
            rules: vec![],
            vpns: vec![],
            notifications: true,
            tailscale_on_demand: true,
        },
    ];
    for command in commands {
        let outcome = rig
            .daemon
            .request(Request {
                dry_run: true,
                ..request(command.clone())
            })
            .await;
        let outcome = outcome.unwrap();
        assert!(outcome.changed && outcome.dry_run, "{command:?}");
    }
    let bad = Command::AddRule {
        target: "nonsense".into(),
        via: office().into(),
    };
    assert!(
        rig.daemon
            .request(Request {
                dry_run: true,
                ..request(bad)
            })
            .await
            .is_err()
    );
    rig.settle().await;
    assert_eq!(rig.snapshot(), before);
    assert_eq!(rig.fake.world().calls.len(), calls);
    assert_eq!(rig.daemon.history().await, []);
}

#[tokio::test(start_paused = true)]
async fn risky_requests_need_confirmation() {
    let rig = Rig::with(
        Fake::new().with_tailscale(),
        config(&[], &["office"]),
        tempfile::tempdir().unwrap(),
    )
    .await;
    let risky = [
        Command::SetVpnOn(office(), false),
        Command::SetVpnConfig(office(), VpnConfig::default()),
        Command::ApplyConfig {
            rules: vec![],
            vpns: vec![],
            notifications: true,
            tailscale_on_demand: true,
        },
        Command::SetTailscaleOn(false),
        switch_to("home"),
    ];
    let calls = rig.fake.world().calls.len();
    for command in &risky {
        let refused = rig.daemon.request(request(command.clone())).await;
        assert!(
            matches!(refused, Err(CommandError::NeedsConfirmation(_))),
            "{command:?} {refused:?}"
        );
    }
    assert_eq!(rig.fake.world().calls.len(), calls);
    // What cannot cut anything does not ask.
    let preferences = VpnConfig {
        reconnect: false,
        ..ALWAYS_ON
    };
    let safe = [
        Command::AddRule {
            target: "203.0.113.7".into(),
            via: office().into(),
        },
        Command::SetVpnConfig(office(), preferences),
        Command::SetNotifications(false),
        Command::SetVpnOn(office(), true),
    ];
    for command in safe {
        assert!(
            rig.daemon.request(request(command.clone())).await.is_ok(),
            "{command:?}"
        );
    }
    let confirmed = Request {
        confirmed: true,
        ..request(switch_to("home"))
    };
    assert!(rig.daemon.request(confirmed).await.unwrap().changed);
}

#[tokio::test(start_paused = true)]
async fn applying_a_document_is_all_or_nothing() {
    let rig = Rig::start(&[("*.example.com", "office"), ("203.0.113.7", "office")]).await;
    rig.learn(0, [203, 0, 113, 20]).await;
    let before = rig.snapshot();
    let rule = |target: &str, vpn: &str| (target.to_owned(), VpnId(vpn.into()).into(), true);
    let apply = |rules, vpns: &[&str]| Command::ApplyConfig {
        rules,
        vpns: vpns
            .iter()
            .map(|v| (VpnId((*v).into()), ALWAYS_ON))
            .collect(),
        notifications: true,
        tailscale_on_demand: true,
    };
    // A bad rule at the end, then a VPN that refuses after another accepted.
    let bad = rig
        .daemon
        .send(apply(
            vec![rule("a.example.com", "office"), rule("nonsense", "office")],
            &["office"],
        ))
        .await;
    assert!(matches!(bad, Err(CommandError::Invalid(_))), "{bad:?}");
    rig.fake.world().locked.push("office".into());
    let mut unmanaged = config(&[], &[]);
    unmanaged.vpns.clear();
    let fresh = Fake::new();
    fresh.world().locked.push("office".into());
    let other = Rig::with(fresh, unmanaged, tempfile::tempdir().unwrap()).await;
    let refused = other
        .daemon
        .send(apply(vec![rule("203.0.113.7", "lab")], &["lab", "office"]))
        .await;
    assert!(
        matches!(refused, Err(CommandError::Network(_))),
        "{refused:?}"
    );
    assert_eq!(other.fake.world().vpns["lab"].profile, ORIGINAL);
    assert_eq!(other.snapshot().rules, []);
    assert_eq!(rig.snapshot(), before);

    // The rule that stays keeps its id and what is known about it.
    let outcome = rig
        .send(apply(
            vec![
                rule("198.51.100.7", "office"),
                rule("*.example.com", "office"),
            ],
            &["office"],
        ))
        .await;
    assert!(outcome.changed);
    assert_eq!(rig.rule(1).id, before.rules[0].id);
    assert_eq!(rig.routes(), [DNS, "198.51.100.7/32", "203.0.113.20/32"]);
    let again = apply(
        vec![
            rule("198.51.100.7", "office"),
            rule("*.example.com", "office"),
        ],
        &["office"],
    );
    assert!(!rig.send(again).await.changed);
}

#[tokio::test(start_paused = true)]
async fn history_keeps_the_last_50_with_their_origin() {
    let rig = Rig::start(&[]).await;
    for last in 1..=60 {
        let target = format!("203.0.113.{last}");
        rig.daemon
            .request(request(Command::AddRule {
                target,
                via: office().into(),
            }))
            .await
            .unwrap();
    }
    // Doing nothing and failing leave no trace.
    rig.add("203.0.113.60").await;
    let _ = rig.daemon.send(Command::UndoRemove).await;
    let history = rig.daemon.history().await;
    assert_eq!(history.len(), 50);
    assert_eq!(
        (history[0].origin, history[0].action.as_str()),
        (Origin::Mcp, "rule-add")
    );
    assert_eq!(history[0].detail, "203.0.113.60/32 → OFFICE");
    let Rig {
        fake, daemon, dir, ..
    } = rig;
    drop(daemon);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let rig = Rig::with(fake, config(&[], &["office"]), dir).await;
    assert_eq!(rig.daemon.history().await, history);
}

#[tokio::test(start_paused = true)]
async fn check_explains_every_path() {
    let fake = Fake::new().with_tailscale();
    fake.world().names = std::collections::BTreeMap::from([
        (
            "build.example.com".to_owned(),
            vec![[203, 0, 112, 7].into()],
        ),
        ("www.example.net".to_owned(), vec![[198, 51, 100, 9].into()]),
    ]);
    let rules = [
        ("build.example.com", "office"),
        ("198.51.100.7", "office"),
        ("203.0.113.5", "office"),
    ];
    let rig = Rig::with(
        fake,
        config(&rules, &["office"]),
        tempfile::tempdir().unwrap(),
    )
    .await;
    rig.learn(0, [203, 0, 112, 7]).await;
    let check = async |text: &str| rig.daemon.check(text).await.unwrap();

    let listed = check("https://build.example.com/x").await;
    assert_eq!(
        (listed.path, listed.vpn.as_deref()),
        (Path::Vpn, Some("OFFICE"))
    );
    assert_eq!(listed.rule, Some(rig.rule(0).id.0));
    assert_eq!(listed.destination, "build.example.com");
    assert_eq!(check("198.51.100.7").await.path, Path::Vpn);
    let unlisted = check("www.example.net").await;
    assert_eq!((unlisted.path, unlisted.rule), (Path::Direct, None));
    assert!(unlisted.reason.contains("no rule"), "{}", unlisted.reason);
    assert_eq!(check("missing.example.org").await.path, Path::Unreachable);
    let shadowed = check("203.0.113.5").await;
    assert!(shadowed.reason.contains("Tailscale"), "{}", shadowed.reason);

    rig.send(Command::SetVpnOn(office(), false)).await;
    let down = check("198.51.100.7").await;
    assert_eq!(down.path, Path::Direct);
    assert!(
        down.reason.contains("OFFICE, which is not connected"),
        "{}",
        down.reason
    );
    for bad in ["*.example.com", "203.0.113.0/24", "nonsense"] {
        assert!(
            matches!(rig.daemon.check(bad).await, Err(CommandError::Invalid(_))),
            "{bad}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn cleanup_restores_everything_and_is_idempotent() {
    let rig = Rig::start(&[("build.example.com", "office"), ("203.0.113.7", "office")]).await;
    let Rig {
        fake, daemon, dir, ..
    } = rig;
    drop(daemon);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let paths = Paths {
        config: dir.path().join("config.toml"),
        state: dir.path().join("state.json"),
    };
    config(&[("203.0.113.7", "office")], &["office"])
        .save(&paths.config)
        .unwrap();
    assert_eq!(cleanup(&fake, &paths).await.unwrap(), 1);
    assert_eq!(fake.world().vpns["office"].profile, ORIGINAL);
    assert_eq!(fake.world().routes_of("office"), [""; 0]);
    assert!(fake.world().domains.is_empty());
    let config = Config::load(&paths.config).unwrap();
    assert!(!config.vpns[&office()].managed);
    assert_eq!(config.rules.iter().count(), 1);

    // The user's later choice is not undone by a second cleanup.
    fake.world().vpns.get_mut("office").unwrap().profile = splitway_nm::SavedProfile::SPLIT;
    assert_eq!(cleanup(&fake, &paths).await.unwrap(), 0);
    assert_eq!(
        fake.world().vpns["office"].profile,
        splitway_nm::SavedProfile::SPLIT
    );
}

#[tokio::test(start_paused = true)]
async fn routes_are_applied_once_and_then_left_alone() {
    let rig = Rig::start(&[("build.example.com", "office"), ("203.0.113.7", "office")]).await;
    rig.learn(0, [203, 0, 113, 20]).await;
    let changes = rig.fake.world().count("routes tun-office");
    for _ in 0..20 {
        rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
        rig.settle().await;
        assert_eq!(rig.routes(), [DNS, "203.0.113.7/32", "203.0.113.20/32"]);
    }
    assert_eq!(rig.fake.world().count("routes tun-office"), changes);
    // Ours are not shown as the server's.
    assert_eq!(
        rig.snapshot()
            .vpns
            .iter()
            .find(|v| v.id == office())
            .unwrap()
            .pushed,
        []
    );
}

#[tokio::test(start_paused = true)]
async fn routes_of_the_server_are_never_touched() {
    let rig = Rig::start(&[]).await;
    rig.fake.world().routes.values_mut().for_each(|routes| {
        routes.insert("203.0.113.0/25".parse().unwrap());
    });
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.settle().await;
    let added = rig.add("203.0.113.0/25").await;
    rig.settle().await;
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    rig.send(Command::RemoveRule(added.rule.unwrap())).await;
    rig.settle().await;
    assert_eq!(rig.routes(), [DNS, "203.0.113.0/25"]);
    let pushed = rig
        .snapshot()
        .vpns
        .iter()
        .find(|v| v.id == office())
        .unwrap()
        .pushed
        .clone();
    assert_eq!(pushed, ["203.0.113.0/25".parse().unwrap()]);
}

#[tokio::test(start_paused = true)]
async fn a_dns_device_that_vanishes_is_made_again() {
    let rig = Rig::start(&[("build.example.com", "office")]).await;
    rig.fake.world().domains.clear();
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.settle().await;
    assert_eq!(rig.fake.world().domains.len(), 1);
}

/// Every health the menu would see of the office VPN, from now on.
fn watch_health(rig: &Rig) -> std::sync::Arc<std::sync::Mutex<Vec<VpnHealth>>> {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(vec![rig.health()]));
    let (mut snapshots, log) = (rig.daemon.snapshot(), seen.clone());
    tokio::spawn(async move {
        while snapshots.changed().await.is_ok() {
            let health = snapshots
                .borrow()
                .vpns
                .iter()
                .find(|v| v.id == office())
                .unwrap()
                .health;
            let mut log = log.lock().unwrap();
            if log.last() != Some(&health) {
                log.push(health);
            }
        }
    });
    seen
}

#[tokio::test(start_paused = true)]
async fn turning_a_vpn_off_and_on_never_looks_undone() {
    let rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.fake.world().slow_to_leave = true;
    let seen = watch_health(&rig);
    rig.send(Command::SetVpnOn(office(), false)).await;
    assert_eq!(rig.health(), VpnHealth::Disconnecting);
    rig.wait(3).await;
    rig.send(Command::SetVpnOn(office(), true)).await;
    assert_ne!(rig.health(), VpnHealth::Off);
    rig.wait(3).await;
    let seen = seen.lock().unwrap().clone();
    let expected = [
        VpnHealth::Healthy,
        VpnHealth::Disconnecting,
        VpnHealth::Off,
        VpnHealth::Connecting,
        VpnHealth::Healthy,
    ];
    assert_eq!(seen, expected);
}

const HALVES: [&str; 2] = ["0.0.0.0/1", "128.0.0.0/1"];

fn office_view(rig: &Rig) -> splitway::daemon::VpnView {
    rig.snapshot()
        .vpns
        .into_iter()
        .find(|v| v.id == office())
        .unwrap()
}

#[tokio::test(start_paused = true)]
async fn all_traffic_can_be_sent_and_taken_back_without_reconnecting() {
    let mut rig = Rig::start(&[("build.example.com", "office"), ("203.0.113.7", "office")]).await;
    let name = "www.example.org".parse().unwrap();
    rig.send(Command::SetVpnTraffic(office(), Traffic::All))
        .await;
    assert!(office_view(&rig).carries_all);
    let routes = rig.routes();
    assert!(
        HALVES
            .iter()
            .all(|half| routes.contains(&(*half).to_owned())),
        "{routes:?}"
    );
    assert_eq!(rig.fake.world().domains.iter().collect::<Vec<_>>(), ["."]);
    let policy = rig.daemon.policy();
    assert!(matches!(
        policy.classify(&name),
        Route::All {
            upstream: Some(_),
            has_ipv6: false
        }
    ));
    let check = rig.daemon.check("9.9.9.9").await.unwrap();
    assert_eq!(check.path, Path::Vpn);
    assert!(check.reason.contains("all traffic"), "{}", check.reason);

    assert!(
        !rig.send(Command::SetVpnTraffic(office(), Traffic::All))
            .await
            .changed
    );
    rig.send(Command::SetVpnTraffic(office(), Traffic::Chosen))
        .await;
    assert!(!office_view(&rig).carries_all);
    assert_eq!(rig.routes(), [DNS, "203.0.113.7/32"]);
    assert_eq!(
        rig.fake.world().domains.iter().collect::<Vec<_>>(),
        ["build.example.com"]
    );
    assert!(matches!(policy.classify(&name), Route::Plain));
    assert_eq!(rig.connections(), 1);
    assert_eq!(rig.notices(), []);
}

#[tokio::test(start_paused = true)]
async fn turning_it_on_from_the_system_menu_means_all_traffic() {
    let mut rig = Rig::start(&[("203.0.113.7", "office")]).await;
    rig.fake.world().down("office", true);
    rig.settle().await;
    rig.fake.world().up("office");
    rig.settle().await;
    assert!(office_view(&rig).carries_all);
    assert_eq!(rig.notices(), [all()]);
    let history = rig.daemon.history().await;
    assert_eq!(
        (history[0].origin, history[0].action.as_str()),
        (Origin::System, "traffic-all")
    );
    let saved = Config::load(&rig.dir.path().join("config.toml")).unwrap();
    assert_eq!(saved.vpns[&office()].traffic, Traffic::All);

    // From Splitway's own switch it keeps the last choice, and it does after a drop.
    rig.send(Command::SetVpnTraffic(office(), Traffic::Chosen))
        .await;
    rig.send(Command::SetVpnOn(office(), false)).await;
    rig.send(Command::SetVpnOn(office(), true)).await;
    rig.settle().await;
    assert!(!office_view(&rig).carries_all);
    rig.fake.world().down("office", false);
    rig.wait(10).await;
    assert_eq!(rig.health(), VpnHealth::Healthy);
    assert!(!office_view(&rig).carries_all);
    assert!(!rig.notices().contains(&all()));
}

#[tokio::test(start_paused = true)]
async fn a_restart_of_the_daemon_is_not_the_user_turning_it_on() {
    let fake = Fake::new();
    fake.world().up("office");
    let config = config(&[("203.0.113.7", "office")], &["office"]);
    let rig = Rig::with(fake, config, tempfile::tempdir().unwrap()).await;
    rig.wait(10).await;
    assert_eq!(office_view(&rig).config.traffic, Traffic::Chosen);
}

#[tokio::test(start_paused = true)]
async fn all_traffic_goes_out_directly_when_the_vpn_stops_answering() {
    let mut rig = Rig::start(&[]).await;
    rig.send(Command::SetVpnTraffic(office(), Traffic::All))
        .await;
    rig.wait(5).await;
    rig.fake.world().vpns.get_mut("office").unwrap().alive = false;
    rig.wait(60).await;
    assert_eq!(rig.routes(), [DNS]);
    assert!(!office_view(&rig).carries_all);
    assert!(rig.fake.world().domains.is_empty());
    assert_eq!(rig.notices(), [lost()]);
    rig.fake.world().vpns.get_mut("office").unwrap().alive = true;
    rig.wait(45).await;
    assert!(office_view(&rig).carries_all);
}

#[tokio::test(start_paused = true)]
async fn only_one_vpn_carries_everything() {
    let rig = Rig::start(&[("203.0.113.7", "lab")]).await;
    let lab = VpnId("lab".into());
    rig.send(Command::SetVpnTraffic(office(), Traffic::All))
        .await;
    rig.send(Command::SetVpnTraffic(lab.clone(), Traffic::All))
        .await;
    let all: Vec<_> = rig
        .snapshot()
        .vpns
        .into_iter()
        .filter(|v| v.carries_all)
        .map(|v| v.id)
        .collect();
    assert_eq!(all, std::slice::from_ref(&lab));
    let both = [
        (
            office(),
            VpnConfig {
                traffic: Traffic::All,
                ..ALWAYS_ON
            },
        ),
        (
            lab,
            VpnConfig {
                traffic: Traffic::All,
                ..ALWAYS_ON
            },
        ),
    ];
    let document = Command::ApplyConfig {
        rules: vec![],
        vpns: both.to_vec(),
        notifications: true,
        tailscale_on_demand: true,
    };
    assert!(matches!(
        rig.daemon.send(document).await,
        Err(CommandError::Invalid(_))
    ));
    let unmanaged = Rig::with(Fake::new(), config(&[], &[]), tempfile::tempdir().unwrap()).await;
    let refused = unmanaged
        .daemon
        .send(Command::SetVpnTraffic(office(), Traffic::All))
        .await;
    assert_eq!(refused, Err(CommandError::NotManaged));
}

#[tokio::test(start_paused = true)]
async fn the_tunnel_never_carries_itself() {
    let rig = Rig::start(&[]).await;
    let mut network = physical([192, 0, 2, 53]);
    network.local.vpn_servers.clear();
    rig.fake.world().network_is(Some(network));
    rig.settle().await;
    rig.send(Command::SetVpnTraffic(office(), Traffic::All))
        .await;
    assert_eq!(rig.routes(), [DNS]);
    assert!(!office_view(&rig).carries_all);
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.wait(6).await;
    assert!(office_view(&rig).carries_all);
}

fn home() -> TsProfileId {
    TsProfileId("home".into())
}

/// A daemon with Tailscale off, and one rule for the account that is not active.
async fn with_home_rule() -> Rig {
    let fake = Fake::new().with_tailscale();
    fake.world().tailscale.as_mut().unwrap().state = TsState::Stopped;
    fake.world().tailscale_settles_in = Duration::from_millis(500);
    let mut config = config(&[], &["office"]);
    let target = "app.example.org".parse().unwrap();
    config
        .rules
        .add(target, home(), &LocalNet::default())
        .unwrap();
    Rig::with(fake, config, tempfile::tempdir().unwrap()).await
}

/// What a program does: it asks for the name, and gets the address.
async fn open(rig: &Rig) -> Duration {
    let start = tokio::time::Instant::now();
    let rule = rig.snapshot().rules[0].id;
    let answer = async {
        rig.daemon.policy().wanted(rule).await;
        rig.learn(0, [100, 64, 0, 9]).await;
    };
    // The responder waits no longer than this.
    let _ = tokio::time::timeout(Duration::from_secs(3), answer).await;
    start.elapsed()
}

fn cause(rig: &Rig) -> Cause {
    rig.rule(0).cause.unwrap()
}

#[tokio::test(start_paused = true)]
async fn opening_a_destination_turns_tailscale_on_with_its_account() {
    let mut rig = with_home_rule().await;
    assert_eq!(rig.state(0), RuleState::Standby);
    assert_eq!(cause(&rig), Cause::TailscaleOff);
    assert!(rig.fake.world().domains.contains("app.example.org"));
    open(&rig).await;
    // When the program gets its answer, the way is ready.
    assert_eq!(rig.state(0), RuleState::ViaTailscale);
    assert_eq!(rig.fake.world().count("tailscale switch home"), 1);
    assert_eq!(rig.fake.world().count("tailscale up"), 1);
    let on = Notice::TailscaleOn {
        account: "HOME".into(),
        destination: "app.example.org".into(),
    };
    assert_eq!(rig.notices(), [on]);
    let history = rig.daemon.history().await;
    assert_eq!(
        (history[0].origin, history[0].action.as_str()),
        (Origin::OnDemand, "tailscale-connect")
    );
    assert_eq!(rig.routes(), [DNS]);

    // From then on there is nothing to do, nor to wait for.
    assert_eq!(open(&rig).await, Duration::ZERO);
    assert_eq!(rig.fake.world().count("tailscale up"), 1);
    assert_eq!(rig.notices(), []);
    let check = rig.daemon.check("100.64.0.9").await.unwrap();
    assert_eq!(check.path, Path::Tailscale);
}

#[tokio::test(start_paused = true)]
async fn several_programs_turn_it_on_once() {
    let rig = with_home_rule().await;
    tokio::join!(open(&rig), open(&rig), open(&rig));
    assert_eq!(rig.fake.world().count("tailscale up"), 1);
}

#[tokio::test(start_paused = true)]
async fn another_account_in_use_is_never_cut() {
    let mut rig = with_home_rule().await;
    rig.fake.world().tailscale.as_mut().unwrap().state = TsState::Running;
    // The daemon does not know yet, and finds out just before switching.
    open(&rig).await;
    let needed = Notice::TailscaleNeeded {
        account: "HOME".into(),
        profile: home(),
        destination: "app.example.org".into(),
        in_use: Some("WORK".into()),
    };
    assert_eq!(rig.notices(), std::slice::from_ref(&needed));
    let other = Cause::OtherAccount {
        wanted: "HOME".into(),
        in_use: "WORK".into(),
    };
    assert_eq!((rig.state(0), cause(&rig)), (RuleState::Standby, other));
    assert_eq!(rig.fake.world().count("tailscale switch home"), 0);
    // A page that insists does not repeat the notice, for a while.
    open(&rig).await;
    assert_eq!(rig.notices(), []);
    rig.wait(301).await;
    assert_eq!(open(&rig).await, Duration::ZERO);
    assert_eq!(rig.notices(), [needed]);

    // The button of the notice. It is risky, so it has to be confirmed.
    let connect = Command::ConnectTailscale(home());
    let refused = rig.daemon.request(request(connect.clone())).await;
    assert!(matches!(refused, Err(CommandError::NeedsConfirmation(_))));
    assert!(rig.send(connect).await.changed);
    rig.wait(2).await;
    assert_eq!(rig.state(0), RuleState::ViaTailscale);
}

#[tokio::test(start_paused = true)]
async fn turned_off_by_hand_it_stays_off_for_a_while() {
    let mut rig = with_home_rule().await;
    open(&rig).await;
    rig.send(Command::SetTailscaleOn(false)).await;
    rig.notices();
    open(&rig).await;
    assert_eq!(rig.state(0), RuleState::Standby);
    assert!(matches!(
        &rig.notices()[..],
        [Notice::TailscaleNeeded { in_use: None, .. }]
    ));
    rig.wait(301).await;
    open(&rig).await;
    assert_eq!(rig.state(0), RuleState::ViaTailscale);
}

#[tokio::test(start_paused = true)]
async fn it_only_asks_when_the_user_prefers_so() {
    let mut rig = with_home_rule().await;
    assert!(rig.send(Command::SetTailscaleOnDemand(false)).await.changed);
    open(&rig).await;
    assert_eq!(rig.fake.world().count("tailscale up"), 0);
    assert!(matches!(
        &rig.notices()[..],
        [Notice::TailscaleNeeded { .. }]
    ));
    let saved = Config::load(&rig.dir.path().join("config.toml")).unwrap();
    assert!(!saved.tailscale_on_demand);
}

#[tokio::test(start_paused = true)]
async fn an_address_the_account_does_not_reach_is_said_so() {
    let rig = with_home_rule().await;
    rig.fake.world().reaches.clear();
    open(&rig).await;
    assert_eq!(rig.state(0), RuleState::Pending);
    rig.wait(25).await;
    let address = [100, 64, 0, 9].into();
    assert_eq!(
        (rig.state(0), cause(&rig)),
        (RuleState::Error, Cause::OutOfReach { address })
    );
    // The device comes back, and nobody has to do anything.
    rig.fake
        .world()
        .reaches
        .insert("home".into(), vec![address]);
    rig.wait(16).await;
    assert_eq!(rig.state(0), RuleState::ViaTailscale);
}

#[tokio::test(start_paused = true)]
async fn rules_for_tailscale_need_one_of_its_profiles() {
    let rig = with_home_rule().await;
    let add = |target: &str, id: &str| Command::AddRule {
        target: target.into(),
        via: TsProfileId(id.into()).into(),
    };
    let unknown = rig.daemon.send(add("a.example.org", "nope")).await;
    assert_eq!(unknown, Err(CommandError::UnknownProfile));
    let one = rig.send(add("100.64.0.9", "home")).await;
    assert_eq!(one.warnings, [Warning::NotOnDemand]);
    assert!(!rig.send(add("app.example.org", "home")).await.changed);
    // With a VPN, such a name explains what to do instead.
    rig.add("other.example.org").await;
    rig.learn(2, [100, 64, 0, 9]).await;
    assert_eq!(rig.rule(2).cause, Some(Cause::TailscaleAddress));
    // The account is removed from Tailscale.
    rig.fake.world().tailscale.as_mut().unwrap().profiles.pop();
    rig.wait(16).await;
    assert_eq!(
        (rig.state(0), cause(&rig)),
        (RuleState::Error, Cause::ProfileMissing)
    );
}

#[tokio::test(start_paused = true)]
async fn names_of_the_account_are_asked_to_tailscale() {
    let rig = with_home_rule().await;
    let name = "app.example.org".parse().unwrap();
    let upstream = |rig: &Rig| match rig.daemon.policy().classify(&name) {
        Route::Tailscale { upstream, .. } => upstream,
        other => panic!("{other:?}"),
    };
    assert_eq!(upstream(&rig), None);
    rig.fake.world().tailscale.as_mut().unwrap().dns_suffixes =
        vec!["example.org".parse().unwrap()];
    open(&rig).await;
    assert_eq!(upstream(&rig).unwrap().interface, "tailscale0");
}

#[tokio::test(start_paused = true)]
async fn profiles_with_the_same_name_are_told_apart_by_their_network() {
    let rig = with_home_rule().await;
    let set = |tailnet: &str| {
        let mut world = rig.fake.world();
        let status = world.tailscale.as_mut().unwrap();
        status.tailnet = Some(tailnet.into());
        for profile in &mut status.profiles {
            profile.label = format!("me ({})", profile.id.0);
            profile.shared_label = Some("me".into());
        }
    };
    let labels = || -> Vec<String> {
        let status = rig.snapshot().tailscale.unwrap();
        status
            .profiles
            .into_iter()
            .map(|profile| profile.label)
            .collect()
    };
    set("work.example.net");
    rig.wait(16).await;
    assert_eq!(labels(), ["me · work.example.net", "me (home)"]);
    rig.send(switch_to("home")).await;
    set("home.example.net");
    rig.wait(16).await;
    assert_eq!(labels(), ["me · work.example.net", "me · home.example.net"]);
}

#[tokio::test(start_paused = true)]
async fn changes_can_be_forgotten_and_old_ones_are() {
    let rig = Rig::start(&[]).await;
    rig.add("203.0.113.7").await;
    rig.daemon.clear_history().await;
    assert_eq!(rig.daemon.history().await, []);
    assert_eq!(rig.state(0), RuleState::ViaVpn);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let change = |days: u64| {
        let at = now - days * 24 * 3600;
        serde_json::json!({ "at": at, "origin": "menu", "action": "rule-add", "detail": days.to_string() })
    };
    let dir = tempfile::tempdir().unwrap();
    let state = serde_json::json!({ "history": [change(1), change(29), change(31)] });
    fs::write(dir.path().join("state.json"), state.to_string()).unwrap();
    let rig = Rig::with(Fake::new(), config(&[], &[]), dir).await;
    let kept: Vec<String> = rig
        .daemon
        .history()
        .await
        .into_iter()
        .map(|c| c.detail)
        .collect();
    assert_eq!(kept, ["1", "29"]);
}
