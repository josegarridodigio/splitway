//! The client against a stand-in for the `tailscale` command.

use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    time::{Duration, Instant},
};

use splitway_core::DomainName;
use splitway_tailscale::{Tailscale, TailscaleCli, TsError, TsProfileId, TsState};
use tempfile::TempDir;

struct Stub(TempDir);

impl Stub {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        symlink(fixtures.join("tailscale"), dir.path().join("tailscale")).unwrap();
        for name in ["status", "get", "dns", "profiles"] {
            let file = format!("{name}.json");
            fs::copy(fixtures.join(&file), dir.path().join(&file)).unwrap();
        }
        let stub = Self(dir);
        let user = nix::unistd::User::from_uid(nix::unistd::getuid())
            .unwrap()
            .unwrap()
            .name;
        stub.edit("get", "@USER@", &user);
        stub
    }

    fn edit(&self, name: &str, from: &str, to: &str) {
        let path = self.0.path().join(format!("{name}.json"));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{name} has no {from:?}");
        fs::write(path, text.replace(from, to)).unwrap();
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.path().join(name), text).unwrap();
    }

    fn client(&self) -> TailscaleCli {
        TailscaleCli::with_program(self.0.path().join("tailscale"))
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.0.path().join("calls")).unwrap_or_default()
    }
}

#[tokio::test]
async fn lists_profiles_with_one_active_and_distinct_labels() {
    let status = Stub::new().client().status().await.unwrap();
    let profiles: Vec<_> = status
        .profiles
        .iter()
        .map(|p| (p.id.0.as_str(), p.label.as_str(), p.active))
        .collect();
    assert_eq!(
        profiles,
        [
            ("aaaa", "example.com (ana@example.com)", false),
            ("bbbb", "example.com (bot@example.com)", true),
            ("cccc", "Home", false),
            ("dddd", "example.org", false),
        ]
    );
    assert!(status.can_control && status.can_switch);
}

#[tokio::test]
async fn reads_what_tailscale_takes_for_itself() {
    let stub = Stub::new();
    let status = stub.client().status().await.unwrap();
    assert_eq!(status.state, TsState::Running);
    assert_eq!(status.routes, ["203.0.113.0/24".parse().unwrap()]);
    let dns: Vec<&str> = status.dns_suffixes.iter().map(DomainName::as_str).collect();
    assert_eq!(dns, ["corp.example.com", "tail0000.ts.net", "ts.net"]);
    assert_eq!(status.exit_node, None);

    stub.edit(
        "get",
        "\"accept-routes\": true, \"exit-node\": \"\"",
        "\"accept-routes\": false, \"exit-node\": \"100.64.0.3\"",
    );
    stub.edit("get", "\"accept-dns\": true", "\"accept-dns\": false");
    stub.edit(
        "status",
        "\"PublicKey\": \"nodekey:SECRET-b\", \"ExitNode\": false",
        "\"ExitNode\": true",
    );
    let status = stub.client().status().await.unwrap();
    assert_eq!((status.routes.len(), status.dns_suffixes.len()), (0, 0));
    assert_eq!(status.exit_node.as_deref(), Some("server"));
}

#[tokio::test]
async fn a_stopped_tailscale_takes_nothing() {
    let stub = Stub::new();
    stub.edit(
        "get",
        "\"exit-node\": \"\"",
        "\"exit-node\": \"100.64.0.3\"",
    );
    for (backend, state) in [
        ("Stopped", TsState::Stopped),
        ("NeedsLogin", TsState::NeedsLogin),
        ("NeedsMachineAuth", TsState::NeedsLogin),
        ("NoState", TsState::Starting),
    ] {
        let path = stub.0.path().join("status.json");
        let original = fs::read_to_string(&path).unwrap();
        stub.edit(
            "status",
            "\"BackendState\": \"Running\"",
            &format!("\"BackendState\": \"{backend}\""),
        );
        let status = stub.client().status().await.unwrap();
        fs::write(path, original).unwrap();
        assert_eq!(status.state, state);
        assert_eq!(
            (
                status.routes.len(),
                status.dns_suffixes.len(),
                status.exit_node
            ),
            (0, 0, None)
        );
        assert_eq!(status.profiles.len(), 4);
    }
}

#[tokio::test]
async fn missing_binary_is_not_installed() {
    let client = TailscaleCli::with_program("/nonexistent/tailscale");
    assert_eq!(client.status().await, Err(TsError::NotInstalled));
}

#[tokio::test]
async fn unknown_switch_output_disables_switching_only() {
    for text in ["not json", "[{\"name\": \"x\"}]", "{}"] {
        let stub = Stub::new();
        stub.write("profiles.json", text);
        let status = stub.client().status().await.unwrap();
        assert_eq!(
            (status.can_switch, status.profiles.len()),
            (false, 0),
            "{text}"
        );
        assert_eq!(status.state, TsState::Running);
    }
    let stub = Stub::new();
    stub.write("status.json", "not json");
    assert_eq!(stub.client().status().await, Err(TsError::Format));
}

#[tokio::test]
async fn without_operator_it_is_read_only() {
    let stub = Stub::new();
    stub.write("get.json", "{ \"operator\": \"\" }");
    assert!(!stub.client().status().await.unwrap().can_control);
    stub.write("get.json", "{ \"operator\": \"somebody-else\" }");
    assert!(!stub.client().status().await.unwrap().can_control);
}

#[tokio::test]
async fn actions_pass_the_id_and_report_refusals() {
    let stub = Stub::new();
    let client = stub.client();
    client.switch(&TsProfileId("cccc".into())).await.unwrap();
    client.set_up(true).await.unwrap();
    client.set_up(false).await.unwrap();
    assert_eq!(
        stub.calls(),
        "switch cccc\nup\ndown --accept-risk=lose-ssh\n"
    );
    stub.write(
        "refusal",
        "Access denied: profiles access denied\n\nUse 'sudo tailscale switch'.\n",
    );
    let refused = client.set_up(true).await;
    assert_eq!(
        refused,
        Err(TsError::Failed(
            "Access denied: profiles access denied".into()
        ))
    );
    // An option in disguise never reaches the command.
    let calls = stub.calls();
    assert_eq!(
        client.switch(&TsProfileId("--list".into())).await,
        Err(TsError::Failed("invalid profile".into()))
    );
    assert_eq!(stub.calls(), calls);
}

#[tokio::test]
async fn a_hung_command_times_out() {
    let stub = Stub::new();
    stub.write("hang", "");
    let start = Instant::now();
    assert_eq!(stub.client().status().await, Err(TsError::Timeout));
    assert!(start.elapsed() < Duration::from_secs(8));
}

#[tokio::test]
async fn keys_are_never_kept() {
    let status = Stub::new().client().status().await.unwrap();
    assert!(!format!("{status:?}").contains("SECRET"));
}

#[tokio::test]
async fn labels_are_always_distinct() {
    let stub = Stub::new();
    let login = |id: &str, nickname: &str, account: &str| {
        format!(
            r#"{{ "id": "{id}", "nickname": "{nickname}", "tailnet": "example.com", "account": "{account}", "selected": false }}"#
        )
    };
    let logins = [
        login("aaaa", "Work", "ana@example.com"),
        login("bbbb", "Work", "bot@example.com"),
        login("cccc", "", "eva@example.com"),
        login("dddd", "", "eva@example.com"),
        login("eeee", "Lab", "eva@example.com"),
    ];
    stub.write("profiles.json", &format!("[{}]", logins.join(",")));
    let status = stub.client().status().await.unwrap();
    let labels: Vec<&str> = status.profiles.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Work (ana@example.com)",
            "Work (bot@example.com)",
            "example.com (eva@example.com, cccc)",
            "example.com (eva@example.com, dddd)",
            "Lab",
        ]
    );
}

#[tokio::test]
async fn changing_to_a_profile_that_is_off_is_not_a_failure() {
    let stub = Stub::new();
    stub.write("off", "");
    let home = TsProfileId("cccc".into());
    stub.client().switch(&home).await.unwrap();
    let status = stub.client().status().await.unwrap();
    assert_eq!(status.active().unwrap().id, home);
}

#[tokio::test]
async fn a_profile_that_leads_to_another_one_is_a_failure() {
    let stub = Stub::new();
    let active = stub
        .client()
        .status()
        .await
        .unwrap()
        .active()
        .unwrap()
        .id
        .clone();
    stub.write("leads-to", &active.0);
    let result = stub.client().switch(&TsProfileId("cccc".into())).await;
    assert_eq!(result, Err(TsError::Replaced));
}

#[tokio::test]
async fn a_network_with_its_own_server_can_be_turned_on() {
    let stub = Stub::new();
    stub.write("own-server", "");
    stub.client().set_up(true).await.unwrap();
}
