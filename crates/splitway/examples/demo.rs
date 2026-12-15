//! The real daemon on an imaginary network, for working on the user interface.
//!
//! It takes Splitway's name on the session bus, so run it on a private one:
//! `dbus-run-session`, or `scripts/test-extension.sh`. Nothing it does reaches
//! the computer's network.

#[path = "../tests/support/mod.rs"]
mod support;

use std::time::Duration;

use splitway::bus;
use splitway_dns::Policy;
use support::{Fake, OnConnect, Rig, config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let fake = Fake::new().with_tailscale();
    fake.world().slow_to_leave = true;
    let reached = fake.world().reaches["home"].clone();
    fake.world().reaches.insert("work".into(), reached);
    // `fresh` starts as on a new installation.
    let fresh = std::env::args().any(|argument| argument == "fresh");
    let rules = [
        ("build.example.com", "office"),
        ("*.example.com", "office"),
        ("198.51.100.0/24", "office"),
        ("203.0.113.7", "office"),
        ("docs.example.org", "office"),
    ];
    let config = if fresh {
        config(&[], &[])
    } else {
        config(&rules, &["office"])
    };
    let rig = Rig::with(fake, config, tempfile::tempdir()?).await;
    if !fresh {
        rig.learn(0, [192, 0, 2, 130]).await;
        for last in 131..134 {
            rig.learn(1, [192, 0, 2, last]).await;
        }
    }
    let connection = zbus::Connection::session().await?;
    bus::serve(&connection, rig.daemon.clone()).await?;
    if !bus::claim_name(&connection).await? {
        return Err("another Splitway is on this bus".into());
    }
    println!("ready");
    // Someone opens the last destination: `kill -USR2`.
    let kind = tokio::signal::unix::SignalKind::user_defined2();
    let mut opens = tokio::signal::unix::signal(kind)?;
    let daemon = rig.daemon.clone();
    tokio::spawn(async move {
        while opens.recv().await.is_some() {
            let last = daemon.snapshot().borrow().rules.last().map(|rule| rule.id);
            let Some(last) = last else { continue };
            daemon.policy().wanted(last).await;
            let address = ([100, 64, 0, 9].into(), Duration::from_mins(1));
            daemon.policy().learned(last, &[address]).await;
        }
    });
    // A drop on request: `kill -USR1`.
    let kind = tokio::signal::unix::SignalKind::user_defined1();
    let mut drops = tokio::signal::unix::signal(kind)?;
    while drops.recv().await.is_some() {
        rig.fake
            .world()
            .vpns
            .get_mut("office")
            .ok_or("no office")?
            .on_connect = OnConnect::Fails;
        rig.fake.world().down("office", false);
        tokio::time::sleep(Duration::from_secs(8)).await;
        rig.fake.world().up("office");
    }
    Ok(())
}
