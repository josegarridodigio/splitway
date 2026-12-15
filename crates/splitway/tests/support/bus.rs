//! A private session bus with a daemon on fakes, and the real program as its client.
#![allow(dead_code)] // Each test binary uses a part of this module.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Output, Stdio},
};

use serde_json::Value;
use splitway::bus;
use zbus::connection::Builder;

use crate::support::{Fake, Rig, config};

pub struct PrivateBus {
    process: Child,
    pub address: String,
    pub home: tempfile::TempDir,
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl PrivateBus {
    pub fn start() -> Self {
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

    pub fn command(&self, arguments: &[&str]) -> Command {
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

    pub async fn run(&self, arguments: &[&str]) -> Output {
        let mut command = self.command(arguments);
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    /// Runs with `--json`, checks the output against the schema and returns it with the exit status.
    pub async fn json(&self, schema: &str, arguments: &[&str]) -> (Value, i32) {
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

    pub async fn daemon(&self, rules: &[(&str, &str)]) -> (Rig, zbus::Connection) {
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
