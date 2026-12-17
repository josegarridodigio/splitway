//! The daemon on a simulated system.

mod support;

use std::{fs, net::IpAddr, time::Duration};

use splitway::daemon::{
    Command, CommandError, Notice, Paths, Request, RuleState, VpnHealth, cleanup,
};
use splitway_api::{Cause, Origin, Path};
use splitway_core::{Config, Traffic, VpnConfig, VpnId, Warning};
use splitway_dns::{Policy, Route};
use splitway_nm::{SavedProfile, VpnState};
use splitway_tailscale::{TsProfileId, TsState};
use support::{ALWAYS_ON, Fake, ORIGINAL, OnConnect, Rig, config, office, physical, spawn};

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
        vpn: VpnId("lab".into()),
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
        vpn: VpnId(vpn.into()),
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
        vpn: office(),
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
async fn a_vpn_over_ppp_is_never_managed() {
    let fake = Fake::new();
    fake.world().vpns.get_mut("office").unwrap().routable = false;
    fake.world().up("office");
    let rig = Rig::with(
        fake,
        config(&[("203.0.113.7", "office")], &[]),
        tempfile::tempdir().unwrap(),
    )
    .await;
    assert_eq!(office_view(&rig).health, VpnHealth::Unsupported);

    let refused = rig
        .daemon
        .send(Command::SetVpnConfig(office(), ALWAYS_ON))
        .await;
    assert!(
        matches!(refused, Err(CommandError::Unsupported(_))),
        "{refused:?}"
    );
    let document = Command::ApplyConfig {
        rules: vec![],
        vpns: vec![(office(), ALWAYS_ON)],
        notifications: true,
    };
    let refused = rig.daemon.send(document).await;
    assert!(
        matches!(refused, Err(CommandError::Unsupported(_))),
        "{refused:?}"
    );
    rig.wait(10).await;
    // Its default route stays: the profile is untouched and it is not reconnected.
    assert_eq!(rig.fake.world().vpns["office"].profile, ORIGINAL);
    assert_eq!(rig.fake.world().count("disconnect office"), 0);
    assert!(!office_view(&rig).config.managed);
}

/// A network where an earlier version managed a VPN over PPP: it split the
/// profile as it did with any other, and wrote down what it had.
async fn upgraded(connected: bool) -> Rig {
    let old = Rig::start(&[("203.0.113.7", "office")]).await;
    old.daemon.clone().shutdown().await;
    let Rig { fake, dir, .. } = old;
    {
        let mut world = fake.world();
        assert_eq!(world.vpns["office"].profile, SavedProfile::SPLIT);
        world.down("office", false);
        world.vpns.get_mut("office").unwrap().routable = false;
        if connected {
            world.up("office");
        }
        world.calls.clear();
    }
    Rig::with(fake, config_of_office(), dir).await
}

fn config_of_office() -> Config {
    config(&[("203.0.113.7", "office")], &["office"])
}

#[tokio::test(start_paused = true)]
async fn a_vpn_over_ppp_managed_by_an_older_version_gets_its_settings_back() {
    let rig = upgraded(true).await;
    rig.wait(10).await;
    assert_eq!(rig.fake.world().vpns["office"].profile, ORIGINAL);
    // The settings only count from the next connection on.
    assert_eq!(rig.fake.world().count("disconnect office"), 1);
    assert_eq!(rig.connections(), 1);
    let view = office_view(&rig);
    assert_eq!(view.health, VpnHealth::Unsupported);
    assert!(!view.config.managed && !view.supported);
    assert_eq!(rig.state(0), RuleState::Direct);
    let saved = Config::load(&rig.dir.path().join("config.toml")).unwrap();
    assert!(!saved.vpns[&office()].managed);
    let history = rig.daemon.history().await;
    assert_eq!(
        (history[0].action.as_str(), history[0].origin),
        ("vpn-release", Origin::Daemon)
    );

    // Once is enough.
    let Rig {
        fake, dir, daemon, ..
    } = rig;
    daemon.shutdown().await;
    let rig = Rig::with(fake, saved, dir).await;
    rig.wait(10).await;
    assert_eq!(rig.fake.world().count("disconnect office"), 1);
    assert_eq!(rig.daemon.history().await.len(), history.len());
}

#[tokio::test(start_paused = true)]
async fn a_vpn_over_ppp_that_is_off_gets_its_settings_back_too() {
    let rig = upgraded(false).await;
    rig.wait(600).await;
    assert_eq!(rig.fake.world().vpns["office"].profile, ORIGINAL);
    assert_eq!(rig.connections(), 0);
    let view = office_view(&rig);
    assert_eq!(view.health, VpnHealth::Off);
    assert!(!view.config.managed && !view.supported);
}

#[tokio::test(start_paused = true)]
async fn a_profile_over_ppp_that_was_never_changed_is_not_reconnected() {
    let fake = Fake::new();
    fake.world().vpns.get_mut("office").unwrap().routable = false;
    fake.world().up("office");
    let rig = Rig::with(fake, config_of_office(), tempfile::tempdir().unwrap()).await;
    rig.wait(10).await;
    assert_eq!(rig.fake.world().vpns["office"].profile, ORIGINAL);
    assert_eq!(rig.fake.world().count("disconnect office"), 0);
    assert!(!office_view(&rig).config.managed);
}

#[tokio::test(start_paused = true)]
async fn a_vpn_over_ppp_says_how_far_its_connection_is() {
    let fake = Fake::new();
    fake.world().vpns.get_mut("office").unwrap().routable = false;
    let rig = Rig::with(fake, config(&[], &[]), tempfile::tempdir().unwrap()).await;
    for (state, health) in [
        (VpnState::Down, VpnHealth::Off),
        (VpnState::Connecting, VpnHealth::Connecting),
        (VpnState::NeedsAuth, VpnHealth::NeedsAuth),
        (VpnState::Activated, VpnHealth::Unsupported),
    ] {
        rig.fake.world().is("office", state);
        rig.settle().await;
        assert_eq!(rig.health(), health);
    }
    // Any other VPN is like that only until its device appears.
    rig.fake.world().is("lab", VpnState::Activated);
    rig.settle().await;
    let snapshot = rig.snapshot();
    let lab = snapshot.vpns.iter().find(|vpn| vpn.name == "LAB").unwrap();
    assert_eq!((lab.health, lab.supported), (VpnHealth::Connecting, true));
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
        vpn: office(),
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
            vpn: office(),
        },
        Command::RemoveRule(rig.rule(0).id),
        Command::SetVpnOn(office(), false),
        Command::SetVpnConfig(office(), VpnConfig::default()),
        Command::SetNotifications(false),
        Command::ApplyConfig {
            rules: vec![],
            vpns: vec![],
            notifications: true,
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
        vpn: office(),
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
        },
        Command::SetTailscaleOn(false),
        switch_to("home"),
        // In a document as on its own.
        Command::ApplyConfig {
            rules: vec![],
            vpns: vec![(
                office(),
                VpnConfig {
                    traffic: Traffic::All,
                    ..ALWAYS_ON
                },
            )],
            notifications: true,
        },
        // Also when it is not connected: its profile changes.
        Command::SetVpnConfig(VpnId("lab".into()), ALWAYS_ON),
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
            vpn: office(),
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
    let rule = |target: &str, vpn: &str| (target.to_owned(), VpnId(vpn.into()), true);
    let apply = |rules, vpns: &[&str]| Command::ApplyConfig {
        rules,
        vpns: vpns
            .iter()
            .map(|v| (VpnId((*v).into()), ALWAYS_ON))
            .collect(),
        notifications: true,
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
                vpn: office(),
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
    // The rest works meanwhile.
    rig.add("203.0.113.7").await;
    assert_eq!(rig.state(0), RuleState::ViaVpn);
    rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
    rig.wait(6).await;
    assert!(office_view(&rig).carries_all);
}

#[tokio::test(start_paused = true)]
async fn profiles_with_the_same_name_are_told_apart_by_their_network() {
    let rig = with_tailscale(&[]).await;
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

#[tokio::test(start_paused = true)]
async fn what_a_newer_version_wrote_does_not_spoil_the_state() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let change = serde_json::json!({
        "at": now.as_secs(), "origin": "from-the-future", "action": "new", "detail": "x"
    });
    let dir = tempfile::tempdir().unwrap();
    let state = serde_json::json!({ "history": [change], "new": 1 });
    fs::write(dir.path().join("state.json"), state.to_string()).unwrap();
    let rig = Rig::with(Fake::new(), config(&[], &[]), dir).await;
    assert_eq!(rig.daemon.history().await[0].origin, Origin::Other);
}

#[tokio::test(start_paused = true)]
async fn changing_profile_while_tailscale_is_on_keeps_it_on() {
    let rig = with_tailscale(&[]).await;
    rig.fake.world().remembered_off = vec!["home".into(), "work".into()];
    rig.send(switch_to("home")).await;
    assert_eq!(rig.snapshot().tailscale.unwrap().state, TsState::Running);
    // And off if it was off.
    rig.send(Command::SetTailscaleOn(false)).await;
    rig.send(switch_to("work")).await;
    assert_eq!(rig.snapshot().tailscale.unwrap().state, TsState::Stopped);
}

#[tokio::test(start_paused = true)]
async fn a_name_only_tailscale_reaches_says_so_while_it_is_off() {
    let rig = with_tailscale(&[("app.example.org", "office")]).await;
    rig.learn(0, [100, 64, 0, 9]).await;
    assert_eq!(rig.rule(0).cause, Some(Cause::Tailscale));
    rig.send(Command::SetTailscaleOn(false)).await;
    assert_eq!(rig.rule(0).cause, Some(Cause::TailscaleAddress));
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_negotiates_again_keeps_its_traffic() {
    let fake = Fake::new();
    // Split already, so the daemon has no reason to reconnect it.
    fake.world().vpns.get_mut("office").unwrap().profile = SavedProfile::SPLIT;
    fake.world().up("office");
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::with(fake, config(&[], &["office"]), dir).await;
    // It was up before the daemon, so nobody here connected it.
    for state in [VpnState::NeedsAuth, VpnState::Connecting] {
        rig.fake.world().vpns.get_mut("office").unwrap().state = state;
        rig.fake.world().network_is(Some(physical([192, 0, 2, 53])));
        rig.settle().await;
        rig.fake.world().up("office");
        rig.settle().await;
        assert_eq!(office_view(&rig).config.traffic, Traffic::Chosen);
    }
    assert_eq!(rig.notices(), []);
}

#[tokio::test(start_paused = true)]
async fn after_a_refused_attempt_the_system_menu_still_means_all_traffic() {
    let rig = Rig::start(&[]).await;
    rig.send(Command::SetVpnOn(office(), false)).await;
    rig.fake.world().vpns.get_mut("office").unwrap().on_connect = OnConnect::IsRefused;
    rig.send(Command::SetVpnOn(office(), true)).await;
    rig.wait(2).await;
    rig.fake.world().up("office");
    rig.settle().await;
    assert!(office_view(&rig).carries_all);
}

#[tokio::test(start_paused = true)]
async fn a_profile_is_not_touched_unless_its_original_is_safe() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::with(Fake::new(), config(&[], &[]), dir).await;
    let state = rig.dir.path().join("state.json");
    let _ = fs::remove_file(&state);
    fs::create_dir(&state).unwrap();
    let refused = rig
        .daemon
        .send(Command::SetVpnConfig(office(), ALWAYS_ON))
        .await;
    assert!(
        matches!(refused, Err(CommandError::Storage(_))),
        "{refused:?}"
    );
    assert_eq!(rig.fake.world().vpns["office"].profile, ORIGINAL);
}

#[tokio::test(start_paused = true)]
async fn our_own_change_is_never_taken_for_the_original() {
    let fake = Fake::new();
    fake.world().vpns.get_mut("office").unwrap().profile = SavedProfile::SPLIT;
    // Managed since before, but what it had is lost.
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::with(fake, config(&[], &["office"]), dir).await;
    rig.send(Command::SetVpnConfig(office(), VpnConfig::default()))
        .await;
    assert_eq!(
        rig.fake.world().vpns["office"].profile,
        SavedProfile::DEFAULT
    );
}

#[tokio::test(start_paused = true)]
async fn a_rule_is_not_called_direct_while_another_vpn_carries_it() {
    let rules = [
        ("203.0.113.7", "office"),
        ("a.example.com", "office"),
        ("198.51.100.7", "lab"),
    ];
    let rig = Rig::start(&rules).await;
    rig.send(Command::SetVpnTraffic(VpnId("lab".into()), Traffic::All))
        .await;
    rig.send(Command::SetVpnOn(office(), false)).await;
    rig.settle().await;
    let other = Some(Cause::OtherVpn { vpn: "LAB".into() });
    for index in [0, 1] {
        assert_eq!(
            (rig.state(index), rig.rule(index).cause),
            (RuleState::OtherVpn, other.clone())
        );
    }
    let check = rig.daemon.check("203.0.113.7").await.unwrap();
    assert!(check.reason.contains("LAB"), "{}", check.reason);
    rig.send(Command::SetVpnTraffic(VpnId("lab".into()), Traffic::Chosen))
        .await;
    assert_eq!((rig.state(0), rig.rule(0).cause), (RuleState::Direct, None));
}

#[tokio::test(start_paused = true)]
async fn turned_off_by_hand_it_stays_off_until_the_next_login() {
    let rules = [("203.0.113.7", "office")];
    let rig = Rig::start(&rules).await;
    rig.send(Command::SetVpnOn(office(), false)).await;
    rig.settle().await;
    let Rig {
        fake, daemon, dir, ..
    } = rig;
    daemon.shutdown().await;
    let rig = Rig::with(fake, config(&rules, &["office"]), dir).await;
    rig.wait(60).await;
    assert_eq!((rig.health(), rig.connections()), (VpnHealth::Off, 1));

    let Rig {
        fake, daemon, dir, ..
    } = rig;
    daemon.shutdown().await;
    fake.world().session = "second".into();
    let rig = Rig::with(fake, config(&rules, &["office"]), dir).await;
    rig.wait(10).await;
    assert_eq!((rig.health(), rig.connections()), (VpnHealth::Healthy, 2));
}

#[tokio::test(start_paused = true)]
async fn cleanup_works_without_a_valid_configuration() {
    let rig = Rig::start(&[("203.0.113.7", "office")]).await;
    let Rig {
        fake, daemon, dir, ..
    } = rig;
    drop(daemon);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let paths = Paths {
        config: dir.path().join("config.toml"),
        state: dir.path().join("state.json"),
    };
    fs::write(&paths.config, "not valid").unwrap();
    assert_eq!(cleanup(&fake, &paths).await.unwrap(), 1);
    assert_eq!(fake.world().vpns["office"].profile, ORIGINAL);
    assert_eq!(fs::read_to_string(&paths.config).unwrap(), "not valid");
}

#[tokio::test(start_paused = true)]
async fn it_stops_at_once_while_networkmanager_does_not_answer() {
    let rig = Rig::start(&[("build.example.com", "office")]).await;
    rig.fake.world().network_hangs = true;
    let daemon = rig.daemon.clone();
    let change = tokio::spawn(async move {
        let rule = Command::AddRule {
            target: "203.0.113.7".into(),
            vpn: office(),
        };
        daemon.send(rule).await
    });
    rig.settle().await;
    let start = tokio::time::Instant::now();
    rig.daemon.clone().shutdown().await;
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    // Whoever was waiting hears about it, and the rule was already safe.
    assert_eq!(change.await.unwrap(), Err(CommandError::Stopped));
    let saved = Config::load(&rig.dir.path().join("config.toml")).unwrap();
    assert_eq!(saved.rules.iter().count(), 2);
}

/// The menu's "use it only for chosen sites" on a VPN that is already on.
#[tokio::test(start_paused = true)]
async fn managing_a_connected_vpn_and_turning_it_on_connects_it_once() {
    let fake = Fake::new();
    fake.world().slow_to_connect = true;
    let mut rig = Rig::with(fake, config(&[], &[]), tempfile::tempdir().unwrap()).await;
    for round in 1..=3 {
        // Connected from outside, carrying everything, and not ours.
        rig.fake.world().up("office");
        rig.settle().await;
        rig.send(Command::SetVpnConfig(office(), ALWAYS_ON)).await;
        for _ in 0..4 {
            rig.send(Command::SetVpnOn(office(), true)).await;
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        rig.wait(3).await;
        assert_eq!(rig.health(), VpnHealth::Healthy);
        assert_eq!(
            rig.connections(),
            round,
            "asked for more connections than needed"
        );
        assert_eq!(
            office_view(&rig).config.traffic,
            Traffic::Chosen,
            "round {round}"
        );
        assert_eq!(rig.notices(), []);
        rig.send(Command::SetVpnOn(office(), false)).await;
        rig.send(Command::SetVpnConfig(office(), VpnConfig::default()))
            .await;
        rig.settle().await;
    }
}

#[tokio::test(start_paused = true)]
async fn it_is_ready_once_it_knows_the_vpns() {
    let (fake, dir) = (Fake::new(), tempfile::tempdir().unwrap());
    fake.world().network_delay = Duration::from_millis(800);
    let daemon = spawn(&fake, config(&[], &["office"]), &dir);
    daemon.started().await;
    assert_eq!(daemon.snapshot().borrow().vpns.len(), 2);

    // Without NetworkManager it says so in time, instead of never being ready.
    let (fake, dir) = (Fake::new(), tempfile::tempdir().unwrap());
    fake.world().network_hangs = true;
    let start = tokio::time::Instant::now();
    spawn(&fake, config(&[], &[]), &dir).started().await;
    assert!(
        start.elapsed() <= Duration::from_secs(15),
        "{:?}",
        start.elapsed()
    );
}
