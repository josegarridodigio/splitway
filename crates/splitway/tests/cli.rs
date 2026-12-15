//! The real program against a daemon on a private bus.

mod support;

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Output, Stdio},
};

use serde_json::{Value, json};
use splitway::bus;
use support::{Fake, Rig, config};
use zbus::connection::Builder;

struct PrivateBus {
    process: Child,
    address: String,
    home: tempfile::TempDir,
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl PrivateBus {
    fn start() -> Self {
        let mut process = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon");
        let mut address = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Self {
            process,
            address: address.trim().to_owned(),
            home: tempfile::tempdir().unwrap(),
        }
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_splitway"));
        command
            .args(arguments)
            .env("DBUS_SESSION_BUS_ADDRESS", &self.address)
            .env("HOME", self.home.path())
            .env("XDG_RUNTIME_DIR", self.home.path())
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_DATA_HOME");
        command
    }

    async fn run(&self, arguments: &[&str]) -> Output {
        let mut command = self.command(arguments);
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    /// Runs with `--json`, checks the output against the schema and returns it with the exit status.
    async fn json(&self, schema: &str, arguments: &[&str]) -> (Value, i32) {
        let output = self.run(&[&["--json"], arguments].concat()).await;
        let text = String::from_utf8(output.stdout).unwrap();
        let value: Value = serde_json::from_str(&text)
            .unwrap_or_else(|_| panic!("{arguments:?} printed {text:?}"));
        let schemas = splitway_api::schemas();
        let schema = if value.get("error").is_some() {
            "error"
        } else {
            schema
        };
        let validator = jsonschema::validator_for(schemas[schema].as_value()).unwrap();
        let problems: Vec<_> = validator
            .iter_errors(&value)
            .map(|e| e.to_string())
            .collect();
        assert!(problems.is_empty(), "{arguments:?}: {problems:?}");
        (value, output.status.code().unwrap())
    }

    async fn daemon(&self, rules: &[(&str, &str)]) -> (Rig, zbus::Connection) {
        let rig = Rig::with(
            Fake::new().with_tailscale(),
            config(rules, &["office"]),
            tempfile::tempdir().unwrap(),
        )
        .await;
        let connection = Builder::address(self.address.as_str())
            .build()
            .await
            .unwrap();
        bus::serve(&connection, rig.daemon.clone()).await.unwrap();
        assert!(bus::claim_name(&connection).await.unwrap());
        (rig, connection)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_from_the_command_line() {
    let bus = PrivateBus::start();
    let (rig, _connection) = bus.daemon(&[]).await;
    // The only managed VPN needs no name.
    let (added, code) = bus
        .json("change", &["rule", "add", "https://Build.example.com/x"])
        .await;
    assert_eq!((&added["changed"], code), (&json!(true), 0));
    let (again, code) = bus
        .json(
            "change",
            &["rule", "add", "build.example.com", "--vpn", "Office"],
        )
        .await;
    assert_eq!(
        (&again["changed"], &again["rule"], code),
        (&json!(false), &added["rule"], 0)
    );
    assert_eq!(
        rig.daemon.history().await[0].origin,
        splitway_api::Origin::Cli
    );

    let text = String::from_utf8(bus.run(&["rule", "list"]).await.stdout).unwrap();
    assert!(
        text.contains("build.example.com") && text.contains("OFFICE"),
        "{text}"
    );
    let (_, code) = bus
        .json("change", &["rule", "disable", "build.example.com"])
        .await;
    assert_eq!(code, 0);
    assert!(!rig.snapshot().rules[0].enabled);
    let (_, code) = bus
        .json("change", &["rule", "remove", "build.example.com"])
        .await;
    assert_eq!((code, rig.snapshot().rules.len()), (0, 0));
    let (_, code) = bus.json("change", &["rule", "undo"]).await;
    assert_eq!((code, rig.snapshot().rules.len()), (0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_codes_match_the_documentation() {
    let bus = PrivateBus::start();
    let (missing, code) = bus.json("status", &["status"]).await;
    assert_eq!(
        (&missing["error"]["code"], code),
        (&json!("not-running"), 3)
    );
    assert!(
        missing["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("systemctl --user start")
    );
    let people = bus.run(&["status"]).await;
    assert_eq!(people.status.code(), Some(3));
    assert!(people.stdout.is_empty() && !people.stderr.is_empty());

    let (rig, _connection) = bus.daemon(&[("203.0.113.7", "office")]).await;
    for (arguments, expected, status) in [
        (&["rule", "add", "nonsense"][..], "invalid", 4),
        (&["rule", "add", "192.0.2.1"], "forbidden", 4),
        (
            &["rule", "add", "203.0.113.7", "--vpn", "lab"],
            "duplicate",
            4,
        ),
        (
            &["rule", "add", "203.0.113.8", "--vpn", "nope"],
            "unknown-vpn",
            4,
        ),
        (&["rule", "remove", "nope.example.com"], "unknown-rule", 4),
        (&["rule", "undo"], "nothing-to-undo", 4),
        (&["tailscale", "switch", "nope"], "unknown-profile", 4),
        (&["vpn", "off", "office"], "needs-confirmation", 5),
        (&["tailscale", "down"], "needs-confirmation", 5),
        (&["tailscale", "switch", "HOME"], "needs-confirmation", 5),
        (
            &["vpn", "set", "office", "--managed", "off"],
            "needs-confirmation",
            5,
        ),
    ] {
        let (value, code) = bus.json("change", arguments).await;
        assert_eq!(
            (&value["error"]["code"], code),
            (&json!(expected), status),
            "{arguments:?}"
        );
    }
    assert_eq!(
        bus.run(&["rule", "frobnicate"]).await.status.code(),
        Some(2)
    );
    assert_eq!(rig.daemon.history().await, []);

    rig.fake.world().locked.push("lab".into());
    let (value, code) = bus
        .json("change", &["vpn", "set", "lab", "--managed", "on"])
        .await;
    assert_eq!((&value["error"]["code"], code), (&json!("network"), 1));
    let (_, code) = bus
        .json("change", &["--yes", "tailscale", "switch", "HOME"])
        .await;
    assert_eq!(code, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_reading_command_matches_its_schema() {
    let bus = PrivateBus::start();
    let (rig, _connection) = bus
        .daemon(&[("203.0.113.7", "office"), ("*.example.com", "office")])
        .await;
    rig.add("198.51.100.7").await;
    let (status, _) = bus.json("status", &["status"]).await;
    assert_eq!(status["rules"][0]["state"], "shadowed");
    assert_eq!(status["tailscale"]["profiles"][0]["label"], "WORK");
    let (check, _) = bus.json("check", &["check", "198.51.100.7"]).await;
    assert_eq!(
        (&check["path"], &check["vpn"]),
        (&json!("vpn"), &json!("OFFICE"))
    );
    let (history, _) = bus.json("history", &["history"]).await;
    assert_eq!(history["changes"].as_array().unwrap().len(), 1);
    let (_, code) = bus.json("config", &["config", "export"]).await;
    assert_eq!(code, 0);
    let (change, _) = bus
        .json("change", &["--dry-run", "vpn", "off", "office"])
        .await;
    assert_eq!(
        (&change["dry_run"], change["risk"].is_string()),
        (&json!(true), true)
    );
    for arguments in [
        &["status"][..],
        &["vpn", "list"],
        &["tailscale", "status"],
        &["history"],
        &["check", "203.0.113.7"],
    ] {
        let output = bus.run(arguments).await;
        assert!(
            output.status.success() && !output.stdout.is_empty(),
            "{arguments:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exported_configuration_applies_back() {
    let bus = PrivateBus::start();
    let (rig, _connection) = bus.daemon(&[("203.0.113.7", "office")]).await;
    let exported = bus.run(&["config", "export"]).await.stdout;
    let file = bus.home.path().join("config.json");
    std::fs::write(&file, &exported).unwrap();
    let file = file.to_str().unwrap();
    let (same, code) = bus.json("change", &["config", "apply", file]).await;
    assert_eq!((&same["changed"], code), (&json!(false), 0));

    let mut document: Value = serde_json::from_slice(&exported).unwrap();
    document["rules"] = json!([{ "target": "*.example.com", "vpn": "office" }]);
    let mut child = bus
        .command(&["--json", "config", "apply", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(document.to_string().as_bytes())
        .unwrap();
    let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    assert!(status.success());
    assert_eq!(rig.snapshot().rules[0].target, "*.example.com");

    for bad in [
        json!({ "api": 2 }),
        json!({ "api": 1, "surprise": 1 }),
        json!([]),
    ] {
        std::fs::write(file, bad.to_string()).unwrap();
        let (value, code) = bus.json("change", &["config", "apply", file]).await;
        assert_eq!(
            (&value["error"]["code"], code),
            (&json!("invalid"), 4),
            "{bad}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_are_announced_on_the_bus() {
    use futures_util::StreamExt;
    let bus = PrivateBus::start();
    let (rig, _connection) = bus.daemon(&[]).await;
    let listener = Builder::address(bus.address.as_str())
        .build()
        .await
        .unwrap();
    let mut changes = Box::pin(splitway_api::Client::new(listener).changes().await.unwrap());
    rig.add("198.51.100.7").await;
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), changes.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.rules[0].target, "198.51.100.7/32");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_daemon_and_a_bad_configuration_stop_with_a_reason() {
    let bus = PrivateBus::start();
    let (_rig, _connection) = bus.daemon(&[]).await;
    let second = bus.run(&["daemon"]).await;
    assert_eq!(second.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&second.stderr).contains("already running"));

    // The same when the other one has not reached the bus yet.
    let alone = PrivateBus::start();
    let uid = nix::unistd::getuid();
    let lock =
        std::fs::File::create(alone.home.path().join(format!("splitway-{uid}.lock"))).unwrap();
    lock.lock().unwrap();
    assert_eq!(alone.run(&["daemon"]).await.status.code(), Some(1));

    let file = bus.home.path().join(".config/splitway/config.toml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "nonsense").unwrap();
    let invalid = bus.run(&["daemon"]).await;
    assert_eq!(invalid.status.code(), Some(78));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "nonsense");
    let (value, code) = bus.json("change", &["cleanup"]).await;
    assert_eq!((&value["error"]["code"], code), (&json!("not-allowed"), 4));
}

#[tokio::test(flavor = "multi_thread")]
async fn doctor_reports_without_personal_data() {
    let bus = PrivateBus::start();
    let (_rig, _connection) = bus.daemon(&[("secret.example.com", "office")]).await;
    let (report, _) = bus.json("doctor", &["doctor"]).await;
    let text = report.to_string();
    let home = bus.home.path().to_str().unwrap();
    for private in ["secret", "OFFICE", "203.0.113", "192.0.2", home] {
        assert!(!text.contains(private), "{private} is in {text}");
    }
    let checks = report["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|check| check["name"] == "daemon" && check["ok"] == true),
        "{text}"
    );
    let (schemas, code) = {
        let output = bus.run(&["--json", "schema"]).await;
        (
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            output.status.code(),
        )
    };
    assert_eq!(
        (schemas["schemas"].as_object().unwrap().len(), code),
        (7, Some(0))
    );
}
