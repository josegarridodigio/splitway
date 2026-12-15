---
title: "Plan: the first version, in 14 tasks"
tags: [splitway, plan]
---

> Done on 2026-12-15. Where it and [[splitway/design/spec.md]] differ, the spec wins.
> What followed is in [[splitway/plan/master-plan.md]].

# Splitway Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An always-on, passwordless split-tunnel router for GNOME: listed IPs and domains use a chosen VPN, everything else goes out directly.

**Architecture:** A Rust daemon under `systemd --user` computes the desired routes and applies them through NetworkManager's `Device.Reapply`. A DNS responder on a user-owned `tun` device installs routes before answering. A GJS extension and a CLI talk to the daemon over the session bus.

**Tech Stack:** Rust 2024 (tokio, zbus, rmcp, schemars, hickory-proto, tun-rs, ipnet, idna, serde, toml, clap, tracing, proptest), GJS for GNOME 50, libadwaita, systemd user units.

**Spec:** `kb/splitway/design/spec.md`

## Global Constraints

- No patches or shortcuts taken for speed. Fix causes, not symptoms. If a spec requirement cannot be met, stop and ask; never lower it by a ruling.
- Never ask for an administrator password, at install or at run time. No `sudo`, `pkexec` or Docker workaround.
- Everything in the repository is in English. The only exception is `extension/po/es.po`.
- `unsafe_code = "forbid"`; Clippy `all` and `pedantic` with `-D warnings`; workspace lints, `rust-version` and release profile copied from Sluice.
- Docs, tests and fixtures use only `example.com`, `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` and `2001:db8::/32`. No home paths, user, host, client or VPN names.
- Never read, store or log VPN secrets. Never call `GetSecrets`.
- Never remove a route or restore a profile value that Splitway did not set.
- Commits follow Conventional Commits, with no attribution or co-author trailers of any kind.
- During a task run only that task's tests. The full suite runs once, in Task 14.
- In this repository, gates run through Sluice (`verify`), never by hand.
- Bus name `io.github.josegarridodigio.Splitway1`, object `/io/github/josegarridodigio/Splitway1`. Extension UUID `splitway@josegarridodigio.github.io`.
- Steps marked **LIVE** change the machine's network. Ask the user right before each one. Record first whether each VPN is up, and restore that state afterwards.

## Review Focus

1. Pasted input with a scheme, port, path, spaces, capitals or a trailing dot (`HTTPS://Build.Example.com:8443/x`): stored as `build.example.com`. Pinned in Task 2.
2. A listed domain behind a CNAME to an unlisted name: the final addresses are routed. Pinned in Task 5.
3. The same rule added twice, or differing only in case: one rule and a clear message. Pinned in Task 2.
4. The network changes (dock to Wi-Fi) while the VPN reconnects: physical DNS servers are re-read and no stale one is used. Pinned in Task 8.
5. The daemon is killed with `SIGKILL`: the next start adopts or removes the old `splitway0`, and listed domains work again. Pinned in Task 8.

## File Structure

```
Cargo.toml  rust-toolchain.toml  .sluice.toml  .githooks/  .github/  LICENSE
README.md  CONTRIBUTING.md  CHANGELOG.md  CLAUDE.md
crates/splitway-core/src/   target.rs rule.rs matcher.rs plan.rs learned.rs config.rs
crates/splitway-nm/src/     lib.rs (trait, types) client.rs profile.rs reapply.rs tun.rs
crates/splitway-dns/src/    message.rs forward.rs responder.rs stack.rs
crates/splitway-tailscale/src/ lib.rs cli.rs
crates/splitway-api/src/    types.rs error.rs client.rs (shared by daemon, CLI and MCP)
crates/splitway-mcp/src/    lib.rs tools.rs
crates/splitway/src/        main.rs cli.rs doctor.rs bus.rs
                            daemon/{mod,engine,commands,system,view,vpn,
                                    policy,state,health,reconnect,kernel,power}.rs
plugin/  .claude-plugin/     agent plugin: MCP registration and skill
extension/                  metadata.json extension.js prefs.js stylesheet.css icons/ po/
extension/lib/              client.js menu.js notifier.js format.js
packaging/splitway.service  scripts/{install,uninstall,release,live-test}.sh
docs/                       architecture.md troubleshooting.md agents.md validation.md
```

---

### Task 1: Validate the untested assumptions (LIVE)

**Files:** Create `docs/validation.md`. Probe scripts are throwaway and stay outside the repository.

**Produces:** a yes or no, with evidence, for each question. Any "no" stops the plan until the user agrees on the change to the spec.

- [ ] **Step 1:** Initialise the repository on `main` and commit the spec and this plan: `docs: add the approved design and plan`.
- [ ] **Step 2 (LIVE):** Record the VPN profile's `ipv4.never-default` and `ipv6.never-default`, set both to `yes` and reconnect. Expected: no default route on the VPN device, the VPN's DNS server still listed for it, and no password prompt.
- [ ] **Step 3 (LIVE):** Reapply a route to `192.0.2.1/32` with `gateway` absent and `address-data` empty. Expected: the route exists and the local address is not duplicated. If emptying the addresses drops the original one, keep them and document the duplicate.
- [ ] **Step 4 (LIVE):** With two temporary `tun` connections claiming `~example.com` and `~sub.example.com`, set `ipv4.dns-priority=-50` on the first. Expected: `resolvectl` sends both names to the first one, and unrelated names still resolve. If not, use the spec's fallback, a warning.
- [ ] **Step 5 (LIVE):** Repeat the Step 3 route change from a transient unit (`systemd-run --user --wait`). Expected: it succeeds without a prompt, including with the screen locked.
- [ ] **Step 6 (LIVE):** Suspend and resume. Record what happens to the VPN device, its routes and a user-owned `tun`.
- [ ] **Step 7:** Restore the profile and delete every temporary connection. Expected: profile values equal those recorded in Step 2. Write anonymised results to `docs/validation.md` and commit.

### Task 2: Workspace and rules

**Files:** Create the root files listed above except README, the four crate manifests, and `splitway-core/src/{lib,target,rule}.rs`. Tests are inline.

**Produces:**

```rust
pub enum Target { Net(IpNet), Domain(DomainName), Wildcard(DomainName) } // FromStr, Display
pub struct DomainName(String);              // lowercase punycode, no trailing dot
pub struct VpnId(pub String);               // NetworkManager UUID
pub struct RuleId(pub u64);
pub struct Rule { pub id: RuleId, pub target: Target, pub vpn: VpnId, pub enabled: bool }
pub struct LocalNet { pub gateways: Vec<IpAddr>, pub vpn_servers: Vec<IpAddr>, pub subnets: Vec<IpNet> }
pub enum Warning { OverlapsLocalSubnet(IpNet) }
pub struct RuleSet;  // ordered
impl RuleSet {
  pub fn add(&mut self, t: Target, vpn: VpnId, net: &LocalNet) -> Result<(RuleId, Vec<Warning>), RuleError>;
  pub fn remove(&mut self, id: RuleId) -> Option<(usize, Rule)>;
  pub fn restore(&mut self, index: usize, rule: Rule);   // undo
  pub fn set_enabled(&mut self, id: RuleId, on: bool) -> bool;
  pub fn iter(&self) -> impl Iterator<Item = &Rule>;
}
pub enum RuleError { Invalid(String), Forbidden(&'static str), Duplicate(RuleId) }
```

- [ ] **Step 1:** Scaffold the workspace from Sluice's conventions. Gates are `fmt`, `clippy` and `test`; Task 10 adds `eslint`.
- [ ] **Step 2:** Write failing tests:
  - `parses_pasted_input`: `" HTTPS://Build.Example.com:8443/x "` and `build.example.com.` give `build.example.com`; `*.Example.com` gives a wildcard; `203.0.113.7` gives a `/32`; `203.0.113.7/24` gives `203.0.113.0/24`; `bücher.example` gives `xn--bcher-kva.example`.
  - `rejects_bad_targets`: empty, `*`, `*.`, `a.*.example.com`, `exa mple.com`, `localhost`.
  - `forbids_dangerous_ranges`: `0.0.0.0/0`, `::/0`, `127.0.0.1`, `224.0.0.1`, and any range containing a gateway or VPN server are `Forbidden`.
  - `warns_on_lan_overlap`; `duplicate_is_reported_once`; `restore_keeps_order`.
  - Property test: `t.to_string().parse() == Ok(t)`.
- [ ] **Step 3:** Run `cargo test -p splitway-core`; expect failures. Implement; expect a pass.
- [ ] **Step 4:** Commit `feat(core): add rules and target parsing`.

### Task 3: Matching, learned addresses, route plan and configuration

**Files:** Create `splitway-core/src/{matcher,learned,plan,config}.rs`.

**Produces:**

```rust
pub fn match_name<'a>(rules: &'a RuleSet, name: &DomainName) -> Option<&'a Rule>;
pub fn routing_domains(rules: &RuleSet) -> BTreeSet<DomainName>;
pub struct Learned; // serde
impl Learned {
  pub fn observe(&mut self, rule: RuleId, name: &DomainName, ip: IpAddr, ttl: Duration, now: SystemTime);
  pub fn expire(&mut self, now: SystemTime, in_use: &HashSet<IpAddr>);
  pub fn addresses(&self, rule: RuleId) -> BTreeSet<IpAddr>;
  pub fn forget(&mut self, rule: RuleId);
}
pub struct RoutePlan { pub routes: BTreeMap<VpnId, BTreeSet<IpNet>>, pub issues: BTreeMap<RuleId, Issue> }
pub fn effective(plan: &RoutePlan, healthy: &BTreeSet<VpnId>) -> BTreeMap<VpnId, BTreeSet<IpNet>>;
pub enum Issue { Conflict { winner: RuleId }, LimitReached, UnsafeAddress(IpAddr) }
pub fn plan(rules: &RuleSet, learned: &Learned, net: &LocalNet) -> RoutePlan;
pub struct Config { pub version: u32, pub rules: RuleSet, pub vpns: BTreeMap<VpnId, VpnConfig>, pub notifications: bool }
pub struct VpnConfig { pub managed: bool, pub connect_at_login: bool, pub reconnect: bool }
impl Config { pub fn load(p: &Path) -> Result<Config, ConfigError>; pub fn save(&self, p: &Path) -> io::Result<()>; }
```

`plan` ignores VPN state: it says what each VPN should carry. `effective` turns that into what to apply now. For each healthy VPN it removes the prefixes owned by unhealthy VPNs from any wider range, splitting the range, so a destination goes out directly instead of through another VPN.

- [ ] **Step 1:** Write failing tests:
  - `exact_beats_wildcard_and_longer_wildcard_wins`; `wildcard_matches_any_depth_not_apex`; `disabled_rules_never_match`.
  - `routing_domains_cover_exact_and_wildcard`: both `example.com` and `*.example.com` give `example.com`.
  - `address_lives_24h_or_ttl`: with a 60 s TTL it is kept at 23 h 59 min and gone at 24 h 1 min; with a 48 h TTL it is kept at 47 h; in use, it is kept at 72 h.
  - `host_route_beats_range_across_vpns`: no conflict. `equal_prefix_conflict_goes_to_earlier_rule`.
  - `limit_is_1000_per_vpn`: the 1001st address is refused with `LimitReached`.
  - `domain_resolving_to_gateway_is_not_routed`: `UnsafeAddress`.
  - `invalid_config_is_untouched`: `load` fails and the file's bytes are unchanged. `save_is_atomic_and_0600`.
  - Property test: no prefix appears under two VPNs.
- [ ] **Step 2:** Run, implement, run again. Save by writing a temporary file in the same directory, `fsync`, then rename.
- [ ] **Step 3:** Commit `feat(core): compute the route plan`.
- [ ] **Step 4:** Write failing tests for `effective`: `down_vpn_leaves_a_hole_in_wider_ranges` (`203.0.113.10/32` on a down VPN and `203.0.113.0/24` on a healthy one give 8 prefixes covering the other 255 addresses); `nothing_changes_when_all_are_healthy`; `unhealthy_vpns_get_no_routes`; IPv6 as well. Property test: every address of a healthy range is covered exactly once unless an unhealthy VPN owns it. Implement and commit `feat(core): keep destinations of a down VPN direct`.

### Task 4: NetworkManager client

**Files:** Create `splitway-nm/src/*`. Test: `splitway-nm/tests/fake_nm.rs`, a fake NetworkManager on a private `dbus-daemon`.

**Produces:**

```rust
pub struct VpnProfile { pub id: VpnId, pub name: String }
pub enum VpnState { Down, Connecting, NeedsAuth, Up(Tunnel), Failed(FailReason) }
pub enum FailReason { Credentials, Other(u32) }
pub struct Tunnel { pub device: String, pub interface: String, 
                    pub dns: Vec<IpAddr>, pub has_ipv6: bool, pub pushed: Vec<IpNet> }
pub struct Physical { pub interface: String, pub dns: Vec<IpAddr>, pub local: LocalNet }
pub struct SavedProfile { pub never_default4: bool, pub never_default6: bool }
#[async_trait] pub trait Network: Send + Sync {
  async fn profiles(&self) -> Result<Vec<VpnProfile>, NmError>;
  async fn state(&self, vpn: &VpnId) -> Result<VpnState, NmError>;
  async fn physical(&self) -> Result<Option<Physical>, NmError>;
  async fn connect(&self, vpn: &VpnId) -> Result<(), NmError>;
  async fn disconnect(&self, vpn: &VpnId) -> Result<(), NmError>;
  async fn manage(&self, vpn: &VpnId) -> Result<SavedProfile, NmError>;
  async fn restore(&self, vpn: &VpnId, saved: &SavedProfile) -> Result<(), NmError>;
  async fn apply_routes(&self, t: &Tunnel, add: &BTreeSet<IpNet>, remove: &BTreeSet<IpNet>) -> Result<(), NmError>;
  async fn ensure_dns_tun(&self, domains: &BTreeSet<DomainName>) -> Result<(), NmError>;
  async fn remove_dns_tun(&self) -> Result<(), NmError>;
  fn events(&self) -> BoxStream<'static, NmEvent>; // VpnChanged(VpnId), NetworkChanged, Restarted
}
```

- [ ] **Step 1:** Write failing tests against the fake:
  - `reapply_keeps_foreign_routes`: routes already applied survive both an add and a remove.
  - `reapply_clears_gateway_and_sets_never_default`.
  - `version_mismatch_is_retried`: one `VersionIdMismatch`, then success, with two `GetAppliedConnection` calls.
  - `manage_preserves_other_settings`: `Update` receives every original setting and only `never-default` differs. `restore_is_exact`.
  - `secrets_are_never_requested`: the fake panics on `GetSecrets`.
  - `dns_tun_is_owned_by_the_user`: type `tun`, `owner` is the uid, not autoconnected, in memory only, address `198.18.53.1/30`, DNS `198.18.53.2`, domains prefixed with `~`, `dns-priority` -50 if Task 1 confirmed it.
  - `credential_failure_is_distinguished`; `restart_of_nm_emits_restarted`.
- [ ] **Step 2:** Run, implement, run again. Take `Tunnel::dns` from `NameserverData` of the active connection's `Ip4Config` (see `docs/validation.md`), and add routes without a next hop. Retry a version mismatch at most three times. Use `198.18.53.0/30` (benchmarking range) because it cannot be a real destination.
- [ ] **Step 3:** Commit `feat(nm): drive NetworkManager without privileges`.

### Task 5: DNS responder

**Files:** Create `splitway-dns/src/{message,forward,responder,stack}.rs`. Tests: `splitway-dns/tests/{responder,stack}.rs`.

**Produces:**

```rust
pub struct Upstream { pub servers: Vec<SocketAddr>, pub interface: String }
pub enum Route { Vpn { rule: RuleId, upstream: Option<Upstream>, has_ipv6: bool }, Plain }
#[async_trait] pub trait Policy: Send + Sync + 'static {
  fn classify(&self, name: &DomainName) -> Route;
  fn physical(&self) -> Option<Upstream>;
  async fn learned(&self, rule: RuleId, addresses: &[(IpAddr, Duration)]); // returns once routed
}
pub enum Transport { Udp, Tcp }
pub struct Responder<P>;
impl<P: Policy> Responder<P> { pub fn new(policy: P) -> Self; pub async fn answer(&self, query: &[u8], via: Transport) -> Option<Vec<u8>>; }
#[async_trait] pub trait PacketIo: Send + Sync { async fn recv(&self, buf: &mut [u8]) -> io::Result<usize>; async fn send(&self, packet: &[u8]) -> io::Result<()>; }
pub fn open_tun(name: &str) -> io::Result<impl PacketIo>;
pub async fn serve<P: Policy>(io: impl PacketIo, address: Ipv4Addr, responder: Arc<Responder<P>>) -> io::Result<()>;
```

- [ ] **Step 1:** Write failing tests, with loopback servers as upstreams:
  - `route_is_installed_before_the_answer`; `answers_after_500_ms_if_routing_stalls`.
  - `cname_chain_routes_final_addresses`, attributed to the queried name's rule.
  - `aaaa_is_empty_without_vpn_ipv6`; `https_and_svcb_are_empty_for_matches`.
  - `unlisted_names_use_physical_servers`; `vpn_server_timeout_falls_back` (2 s per attempt); `refusing_server_is_skipped`.
  - `truncated_upstream_answer_is_fetched_over_tcp`; `large_answer_is_truncated_for_udp_and_whole_for_tcp`.
  - `no_upstream_gives_servfail`; `malformed_query_is_dropped`; `mismatched_reply_is_ignored`.
  - Stack, against a `smoltcp` client: `serves_udp`; `serves_tcp_with_several_queries_on_one_connection`; `serves_more_clients_than_tcp_slots_over_time`; `garbage_packets_are_ignored`.
- [ ] **Step 2:** Run, implement, run again. Bind upstream sockets to `Upstream::interface`, use a random ID and source port per query, cap 256 queries in flight, and close TCP connections idle for 10 s.
- [ ] **Step 3:** Commit `feat(dns): answer listed domains from a user tun`.

### Task 6: Daemon core

**Files:** Create `splitway/src/daemon/{mod,state,health,reconnect,kernel}.rs`, with a trait-based `FakeNetwork` in `splitway/tests/support/mod.rs`.

**Consumes:** `Network`, `Policy`, `plan`, `Learned`, `Config`.

**Produces:**

```rust
pub enum Command { AddRule { target: String, vpn: VpnId }, RemoveRule(RuleId), UndoRemove, SetRuleEnabled(RuleId, bool),
                   SetVpnOn(VpnId, bool), SetVpnConfig(VpnId, VpnConfig), SetNotifications(bool) }
pub enum RuleState { ViaVpn, Direct, Pending, Conflict, Error(String) }
pub enum VpnHealth { Off, Connecting, Healthy, Unresponsive, AuthFailed }
pub struct Snapshot { pub vpns: Vec<VpnView>, pub rules: Vec<RuleView> }
pub enum Notice { VpnLost(String), VpnBack(String), AuthFailed(String) }
pub struct Daemon; // Daemon::spawn(Config, Arc<dyn Network>, Arc<dyn Kernel>, Paths) -> Handle
impl Handle { pub async fn send(&self, c: Command) -> Result<Vec<Warning>, CommandError>;
              pub fn snapshot(&self) -> watch::Receiver<Snapshot>; pub fn notices(&self) -> broadcast::Receiver<Notice>;
              pub async fn shutdown(self); }
pub trait Kernel: Send + Sync { fn route_interface(&self, ip: IpAddr) -> io::Result<String>; fn tcp_peers(&self) -> HashSet<IpAddr>; }
```

One task owns all state and receives commands and events, so there are no locks around reconciliation. Both use netlink from Rust (`RTM_GETROUTE` and `sock_diag`), not subprocesses or text parsing.

- [ ] **Step 1:** Write failing tests with a paused clock:
  - `adding_a_rule_applies_without_reconnect`; `removing_then_undo_restores_the_route`.
  - `via_vpn_needs_kernel_confirmation`: when the fake kernel names another interface, the state is `Error`.
  - `three_failed_checks_withdraw_routes`: checks at 15 s intervals; after the third, routes are gone, the state is `Direct` and health is `Unresponsive`. `two_successes_restore_them`.
  - `health_check_waits_for_a_first_answer`: a DNS server that never answered causes no withdrawal.
  - `backoff_is_5_10_20_up_to_300_seconds`; `auth_failure_stops_retries`; `manual_off_stops_reconnect`.
  - `short_drop_is_silent`: back within 5 s, no notice. `one_notice_per_drop_and_recovery`; `manual_off_is_silent`.
  - `learned_addresses_are_restored_after_restart`; `exact_domains_refresh_every_5_minutes`.
  - `unmanaging_restores_the_profile`.
- [ ] **Step 2:** Run, implement, run again.
- [ ] **Step 3:** Commit `feat(daemon): reconcile rules, VPNs and routes`.

### Task 7: Tailscale

**Files:** Create `crates/splitway-tailscale/src/{lib,cli}.rs`; modify `splitway-core/src/{rule,plan}.rs` and the daemon. Fixtures: anonymised JSON in `crates/splitway-tailscale/tests/fixtures/`.

**Produces:**

```rust
pub struct TsProfileId(pub String);
pub struct TsProfile { pub id: TsProfileId, pub label: String, pub active: bool }
pub enum TsState { NotInstalled, Stopped, NeedsLogin, Starting, Running }
pub struct TsStatus { pub state: TsState, pub profiles: Vec<TsProfile>, pub can_control: bool, pub exit_node: Option<String>,
                      pub routes: Vec<IpNet>, pub dns_suffixes: Vec<DomainName> }
#[async_trait] pub trait Tailscale: Send + Sync {
  async fn status(&self) -> Result<TsStatus, TsError>;
  async fn set_up(&self, on: bool) -> Result<(), TsError>;
  async fn switch(&self, id: &TsProfileId) -> Result<(), TsError>;
}
// splitway-core: LocalNet gains `tailscale: Vec<IpNet>` and `tailscale_dns: Vec<DomainName>`; Issue gains `ShadowedByTailscale`.
// daemon: Command gains SetTailscaleOn(bool), SwitchTailscale(TsProfileId); Snapshot gains `tailscale: Option<TsStatus>`.
```

- [ ] **Step 1:** Write failing tests with a stub `tailscale` executable first in `PATH`:
  - `lists_three_profiles_with_one_active`; `same_tailnet_labels_include_the_account`; `missing_binary_is_not_installed`; `unknown_switch_output_disables_switching_only`.
  - `switch_passes_the_id_not_the_label`; `without_operator_it_is_read_only`; `key_fields_are_never_kept` (the parsed value's debug output has no key from the fixture).
  - Core: `refuses_tailscale_ranges` (`100.64.0.0/10`, `100.100.100.100`, `fd7a:115c:a1e0::1`, `host.tail0000.ts.net`); `rule_inside_active_routes_is_shadowed`.
  - Daemon: `switching_profile_recomputes_shadowed_rules`: shadowed under profile A, routed under B. `exit_node_marks_every_rule_shadowed`. `a_hung_tailscale_never_blocks_rules` (5 s timeout).
- [ ] **Step 2:** Run, implement, run again. Commit `feat(tailscale): coexist and control profiles`.

### Task 8: Service, D-Bus API and CLI

**Files:** Create `splitway/src/{main,cli,bus,doctor}.rs`, `splitway/src/daemon/power.rs`, `packaging/splitway.service`. Test: `splitway/tests/{bus,cli,lifecycle}.rs`.

**Produces:** the D-Bus interface `io.github.josegarridodigio.Splitway1`:

```
GetState() -> s            JSON Snapshot with "api": 1
AddRule(s target, s vpn) -> (t id, as warnings)     RemoveRule(t)   UndoRemove()
SetRuleEnabled(t, b)       SetVpnOn(s, b)           SetNotifications(b)
SetVpnConfig(s vpn, b managed, b connect_at_login, b reconnect)
SetTailscaleOn(b)          SwitchTailscale(s id)    Check(s destination) -> s
ApplyConfig(s json, b dry_run) -> s                 ExportConfig() -> s
every mutating call also takes `a{sv} options` with `origin` (s) and `dry-run` (b)
signal StateChanged(s)     signal Notice(s kind, s vpn)
errors .Error.{Invalid,Forbidden,Duplicate,Unavailable}
```

- [ ] **Step 1:** Write failing tests:
  - `state_json_is_stable` (golden file); `errors_map_to_names`; `second_daemon_exits_with_a_clear_message`.
  - `every_command_has_json_and_schema`: each output validates against `splitway schema`. `adding_twice_is_unchanged`; `dry_run_changes_nothing`; `risky_commands_exit_5_without_yes`; `apply_is_all_or_nothing`; `exit_codes_match_the_spec`; `check_explains` a VPN, direct, shadowed and exit-node destination; `changes_record_their_origin`, keeping 50.
  - `cli_rule_add_list_remove` with `--json`; `cli_without_daemon_exits_3_and_says_how_to_start_it`.
  - `stale_dns_tun_is_replaced_at_start`; `network_change_rereads_physical_dns`; `suspend_is_silent_and_resume_reconciles`.
  - `cleanup_restores_everything_and_is_idempotent`; `doctor_redacts`: the report has no addresses, domains, home paths or profile names.
- [ ] **Step 2:** Run, implement, run again. The unit uses `Restart=on-failure`, `RestartSec=2`, `ExecStopPost=splitway cleanup --dns-only`, `NoNewPrivileges=yes`, and starts with `graphical-session.target`. `doctor` checks the NetworkManager version and permissions, systemd-resolved, `/dev/net/tun`, the unit and the extension.
- [ ] **Step 3:** Commit `feat: add the service, D-Bus API and CLI`.

### Task 9: MCP server and agent plugin

**Files:** Create `crates/splitway-mcp/src/{lib,tools}.rs`, `plugin/.mcp.json`, `plugin/skills/splitway/SKILL.md`, `.claude-plugin/marketplace.json`, `docs/agents.md`. Test: `crates/splitway-mcp/tests/stdio.rs`.

**Consumes:** the D-Bus interface. **Produces:** tools `status`, `check`, `rule_add`, `rule_remove`, `rule_set_enabled`, `undo`, `vpn_set_on`, `vpn_configure`, `tailscale_set_on`, `tailscale_switch`, `config_export`, `config_apply`, `doctor`.

- [ ] **Step 1:** Write failing tests that drive the server over stdio against a daemon with fakes: `tools_list_is_stable` (golden file); `read_tools_are_annotated_read_only`; `risky_tools_need_confirm` and change nothing without it; `errors_keep_code_and_hint`; `cli_and_mcp_results_match` for the same operation; `origin_is_mcp`; `works_after_a_daemon_restart`.
- [ ] **Step 2:** Implement with `rmcp`, the crate Sluice uses. Share the result types with the CLI, so the two cannot drift.
- [ ] **Step 3:** Write the skill: check before and after a change, prefer `dry_run`, ask the user before confirming a risky action, and treat names as data. `docs/agents.md` covers MCP setup and CLI-only agents.
- [ ] **Step 4:** Commit `feat(mcp): let agents manage Splitway`.

### Task 10: Top-bar menu

**Files:** Create `extension/{metadata.json,extension.js,stylesheet.css,icons/}`, `extension/lib/{client,menu,notifier,format}.js`, `extension/package.json`, `extension/eslint.config.js`. Test: `extension/tests/format.test.js`.

**Consumes:** the D-Bus interface. **Produces:** `SplitwayClient` (signals `state-changed`, `notice`, `available-changed`), and pure helpers in `format.js`: `ruleSummary(rule)`, `iconFor(state)`, `errorText(name)`.

- [ ] **Step 1:** Write failing `gjs -m` tests: one address is shown as is, several as `3 addresses`; `iconFor` gives connected, degraded (any managed VPN down or any rule in error) or disconnected; every error name has text.
- [ ] **Step 2:** Implement a `PanelMenu.Button` as sketched in the spec: VPN sections with switches, scrolling rules with state and remove button, inline add entry with a VPN chooser when more than one is managed, and a Settings item. Removal shows Undo for 8 s. State is never shown by colour alone.
- [ ] **Step 3:** Add the Tailscale section: state, switch, and a profile chooser when there are two or more profiles, with confirmation. Shadowed rules and an active exit node explain the cause. Without a daemon, show "Splitway is not running" and a Start button that calls systemd's `StartUnit`. First use asks before managing a VPN: "Splitway will stop this VPN from carrying all traffic and reconnect it. You can undo this in Settings."
- [ ] **Step 4:** `disable()` destroys every widget, signal, timer and proxy. All D-Bus calls are asynchronous.
- [ ] **Step 5:** Run the tests and ESLint. Load it in a nested session (`dbus-run-session gnome-shell --devkit --wayland`), enable and disable it five times, and expect no errors in the log. Commit `feat(extension): add the top-bar menu`.

### Task 11: Preferences and translation

**Files:** Create `extension/prefs.js`, `extension/po/{splitway.pot,es.po,LINGUAS}`.

- [ ] **Step 1:** Build libadwaita pages: VPNs (managed, connect at login, reconnect, pushed routes read-only, open GNOME Settings), Rules (add, enable, remove, issue text), General (notifications, start the service at login), Activity (the last 50 changes and their origin), Diagnostics (copy the `doctor` report).
- [ ] **Step 2:** Mark every visible string for translation and complete `es.po`. `msgfmt --check --statistics` reports no untranslated or fuzzy strings.
- [ ] **Step 3:** Check every page by keyboard alone and in light, dark and high-contrast styles, with screenshots. Commit `feat(extension): add preferences and Spanish`.

### Task 12: Installation, CI and documentation

**Files:** Create `scripts/{install,uninstall,release}.sh`, `.github/workflows/{ci,release}.yml`, issue templates, `README.md`, `docs/{architecture,troubleshooting}.md`. Test: `scripts/tests/install.sh`.

- [ ] **Step 1:** Write a failing test that installs into a temporary `HOME` with stub `systemctl` and `gnome-extensions`. Files land in `.local/bin`, `.config/systemd/user` and `.local/share/gnome-shell/extensions`; a second run succeeds; uninstalling runs `cleanup` first, removes those files and keeps the configuration unless `--purge`; `sudo` is never called.
- [ ] **Step 2:** Implement. The installer verifies release checksums, or builds with `--from-source`, and ends by saying that one log out and in is needed.
- [ ] **Step 3:** CI runs fmt, clippy, tests, `cargo deny`, ESLint, gjs tests, ShellCheck and `msgfmt --check`. Releases build musl binaries for x86_64 and aarch64, the extension zip and `SHA256SUMS`.
- [ ] **Step 4:** Write the docs, including every known limit in the spec. Commit `feat: add installer, CI and documentation`.

### Task 13: Live acceptance (LIVE)

**Files:** Create `scripts/live-test.sh`; modify `docs/validation.md`.

- [ ] **Step 1:** Install on the reference machine, log out and in, manage the VPN and add the user's rules.
- [ ] **Step 2:** Check and record: a listed domain uses the VPN and an unlisted one does not; a new wildcard subdomain is routed on its first connection; adding and removing take under one second; direct download speed is close to the line's speed without a VPN.
- [ ] **Step 3:** Check Tailscale: switch between the user's profiles and back, with the VPN's rules still working under each. Have an agent add, check and remove a rule through MCP only.
- [ ] **Step 4:** Check failure paths: cutting the VPN's traffic without disconnecting it sends destinations direct with one notice and then recovers; turning it off from GNOME's menu is respected; `kill -9` on the daemon recovers; suspend and resume recovers; stopping the service leaves normal DNS working.
- [ ] **Step 5:** Uninstall. Profile values equal the originals and no `splitway0` remains. Reinstall if the user wants to keep it. Commit `docs: record live validation`.

### Task 14: Final verification

- [ ] **Step 1:** Run every gate once through Sluice `verify`. Fix and re-run only what fails.
- [ ] **Step 2:** Check the spec section by section against the code, and search the repository for private data.
- [ ] **Step 3:** Hand over the branch. Do not push, publish or create a remote without the user's approval.
