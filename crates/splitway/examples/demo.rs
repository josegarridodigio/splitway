//! The real daemon on an imaginary network, for working on the user interface.
//!
//! It takes Splitway's name on the session bus, so run it on a private one:
//! `dbus-run-session`, or `scripts/test-extension.sh`. Nothing it does reaches
//! the computer's network.

#[path = "../tests/support/mod.rs"]
mod support;

use std::time::Duration;

use splitway::bus;
use support::{Fake, OnConnect, Rig, config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `fresh` starts as on a new installation, without Tailscale.
    let fresh = std::env::args().any(|argument| argument == "fresh");
    let fake = if fresh {
        Fake::new()
    } else {
        Fake::new().with_tailscale()
    };
    fake.world().slow_to_leave = true;
    // The other one runs over PPP, so it cannot be managed.
    if let Some(lab) = fake.world().vpns.get_mut("lab") {
        lab.routable = false;
    }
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
