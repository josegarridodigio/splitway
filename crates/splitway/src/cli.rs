//! The command line, for people and for agents.

mod text;

use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use splitway_api::{
    API, ApiError, Call, Change, Client, ErrorCode, Failure, Options, Origin, schemas,
};
use splitway_nm::NetworkManager;
use zbus::Connection;

use self::text::{
    change_text, check_text, doctor_text, history_text, rules_text, status_text, tailscale_text,
    vpns_text,
};
use crate::{
    daemon::{Paths, cleanup, remove_dns},
    doctor, service,
};

/// Sends listed destinations through a VPN and everything else directly.
///
/// Exit status: 0 done, 1 failed, 2 wrong usage, 3 the daemon is not running,
/// 4 refused by a check, 5 the user has to confirm it.
#[derive(Debug, Parser)]
#[command(name = "splitway", version)]
pub struct Cli {
    /// Print one JSON object. `splitway schema` describes it.
    #[arg(long, global = true)]
    json: bool,
    /// Say what would happen and change nothing.
    #[arg(long, global = true)]
    dry_run: bool,
    /// Confirm an action that can cut connectivity.
    #[arg(long, global = true)]
    yes: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show rules, VPNs and Tailscale.
    Status,
    /// Say where a destination goes, and why.
    Check { destination: String },
    /// Choose what goes through a VPN.
    #[command(subcommand)]
    Rule(RuleCommand),
    /// Turn VPNs on and off, and choose which Splitway manages.
    #[command(subcommand)]
    Vpn(VpnCommand),
    /// Control Tailscale.
    #[command(subcommand)]
    Tailscale(TailscaleCommand),
    /// Turn notifications on or off.
    Notifications {
        #[arg(value_parser = on_off, value_name = "on|off")]
        state: bool,
    },
    /// Export the whole configuration, or replace it in one step.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Show the latest changes and who made them.
    History,
    /// Check the installation. The report holds no personal data.
    Doctor,
    /// Print the JSON Schemas of everything `--json` prints and `config apply` reads.
    Schema,
    /// Undo what Splitway did to the system. The service must be stopped.
    Cleanup {
        /// Only remove the DNS device.
        #[arg(long)]
        dns_only: bool,
    },
    /// Run the daemon in the foreground. The systemd service does this.
    Daemon,
}

#[derive(Debug, Args)]
struct WhichVpn {
    /// Name or id. It can be left out when Splitway manages only one.
    #[arg(long, default_value = "", hide_default_value = true)]
    vpn: String,
}

#[derive(Debug, Subcommand)]
enum RuleCommand {
    List,
    /// Add an address, a range, a domain or a wildcard like '*.example.com'.
    Add {
        target: String,
        #[command(flatten)]
        which: WhichVpn,
    },
    /// Remove a rule, given by its target or its id.
    Remove {
        rule: String,
    },
    Enable {
        rule: String,
    },
    Disable {
        rule: String,
    },
    /// Bring back the last removed rule.
    Undo,
}

#[derive(Debug, Subcommand)]
enum VpnCommand {
    List,
    On {
        vpn: String,
    },
    Off {
        vpn: String,
    },
    /// Change how Splitway treats a VPN. What is left out stays as it is.
    Set {
        vpn: String,
        /// Whether Splitway decides what goes through it.
        #[arg(long, value_parser = on_off, value_name = "on|off")]
        managed: Option<bool>,
        #[arg(long, value_parser = on_off, value_name = "on|off")]
        connect_at_login: Option<bool>,
        #[arg(long, value_parser = on_off, value_name = "on|off")]
        reconnect: Option<bool>,
    },
}

#[derive(Debug, Subcommand)]
enum TailscaleCommand {
    Status,
    Up,
    Down,
    /// Change to another profile, given by its id or its name.
    Switch {
        profile: String,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    Export,
    /// Replace the configuration with a file, or with standard input for `-`.
    Apply {
        file: PathBuf,
    },
}

fn on_off(text: &str) -> Result<bool, String> {
    match text {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("write on or off".to_owned()),
    }
}

/// What a command prints: the JSON form and the one for people.
struct Output {
    json: serde_json::Value,
    text: String,
}

impl Output {
    fn new(value: &impl Serialize, text: String) -> Result<Self, ApiError> {
        let json = serde_json::to_value(value)
            .map_err(|error| ApiError::new(ErrorCode::Internal, error.to_string()))?;
        Ok(Self { json, text })
    }
}

/// Runs a command and prints its result.
pub async fn run(cli: Cli) -> ExitCode {
    if matches!(cli.command, Command::Daemon) {
        return service::run().await;
    }
    let json = cli.json;
    let (output, code) = match execute(cli).await {
        Ok((output, code)) => (output, code),
        Err(error) => {
            let code = error.code.exit_status();
            if !json {
                eprintln!("splitway: {}\n{}", error.message, error.hint);
                return ExitCode::from(code);
            }
            let failure = Failure { api: API, error };
            let json = serde_json::to_value(failure).unwrap_or_default();
            (
                Output {
                    json,
                    text: String::new(),
                },
                code,
            )
        }
    };
    let text = if json {
        output.json.to_string()
    } else {
        output.text
    };
    // A closed pipe, as with `| head`, is not a failure.
    let _ = writeln!(io::stdout(), "{}", text.trim_end());
    ExitCode::from(code)
}

async fn execute(cli: Cli) -> Result<(Output, u8), ApiError> {
    let options = Options {
        origin: Origin::Cli,
        dry_run: cli.dry_run,
        confirmed: cli.yes,
    };
    let output = match cli.command {
        Command::Doctor => {
            let report = doctor::examine().await;
            let code = u8::from(!report.healthy);
            return Ok((Output::new(&report, doctor_text(&report))?, code));
        }
        Command::Schema => {
            let schemas = serde_json::json!({ "api": API, "schemas": schemas() });
            Output {
                text: format!("{schemas:#}"),
                json: schemas,
            }
        }
        Command::Cleanup { dns_only } => clean(dns_only, options).await?,
        command => {
            let client = Client::connect().await?;
            talk(&client, command, options).await?
        }
    };
    Ok((output, 0))
}

async fn talk(client: &Client, command: Command, options: Options) -> Result<Output, ApiError> {
    let call = match command {
        Command::Status => {
            let status = client.status().await?;
            return Output::new(&status, status_text(&status));
        }
        Command::Rule(RuleCommand::List) => {
            let status = client.status().await?;
            let json = serde_json::json!({ "api": API, "rules": status.rules });
            return Output::new(&json, rules_text(&status));
        }
        Command::Vpn(VpnCommand::List) => {
            let status = client.status().await?;
            let json = serde_json::json!({ "api": API, "vpns": status.vpns });
            return Output::new(&json, vpns_text(&status));
        }
        Command::Tailscale(TailscaleCommand::Status) => {
            let status = client.status().await?;
            let json = serde_json::json!({ "api": API, "tailscale": status.tailscale });
            return Output::new(&json, tailscale_text(&status));
        }
        Command::Check { destination } => {
            let check = client.check(&destination).await?;
            return Output::new(&check, check_text(&check));
        }
        Command::History => {
            let history = client.history().await?;
            return Output::new(&history, history_text(&history));
        }
        Command::Config(ConfigCommand::Export) => {
            let document = client.export().await?;
            let text = serde_json::to_string_pretty(&document).unwrap_or_default();
            return Output::new(&document, text);
        }
        Command::Config(ConfigCommand::Apply { file }) => Call::ApplyConfig(read_document(&file)?),
        Command::Rule(RuleCommand::Add { target, which }) => Call::AddRule {
            target,
            vpn: which.vpn,
        },
        Command::Rule(RuleCommand::Remove { rule }) => Call::RemoveRule(find(client, &rule).await?),
        Command::Rule(RuleCommand::Enable { rule }) => {
            Call::SetRuleEnabled(find(client, &rule).await?, true)
        }
        Command::Rule(RuleCommand::Disable { rule }) => {
            Call::SetRuleEnabled(find(client, &rule).await?, false)
        }
        Command::Rule(RuleCommand::Undo) => Call::UndoRemove,
        Command::Vpn(VpnCommand::On { vpn }) => Call::SetVpnOn(vpn, true),
        Command::Vpn(VpnCommand::Off { vpn }) => Call::SetVpnOn(vpn, false),
        Command::Vpn(VpnCommand::Set {
            vpn,
            managed,
            connect_at_login,
            reconnect,
        }) => {
            let status = client.status().await?;
            let now = status
                .vpns
                .iter()
                .find(|v| v.id == vpn || v.name.eq_ignore_ascii_case(&vpn));
            let missing =
                || ApiError::new(ErrorCode::UnknownVpn, format!("there is no VPN {vpn:?}"));
            let now = now.ok_or_else(missing)?;
            Call::SetVpnConfig {
                managed: managed.unwrap_or(now.managed),
                connect_at_login: connect_at_login.unwrap_or(now.connect_at_login),
                reconnect: reconnect.unwrap_or(now.reconnect),
                vpn,
            }
        }
        Command::Notifications { state } => Call::SetNotifications(state),
        Command::Tailscale(TailscaleCommand::Up) => Call::SetTailscaleOn(true),
        Command::Tailscale(TailscaleCommand::Down) => Call::SetTailscaleOn(false),
        Command::Tailscale(TailscaleCommand::Switch { profile }) => {
            let status = client.status().await?;
            let profiles = status.tailscale.map_or_default(|t| t.profiles);
            let found = profiles
                .into_iter()
                .find(|p| p.id == profile || p.label == profile);
            Call::SwitchTailscale(found.map_or(profile, |found| found.id))
        }
        Command::Doctor | Command::Schema | Command::Cleanup { .. } | Command::Daemon => {
            return Err(ApiError::new(
                ErrorCode::Internal,
                "this command needs no daemon",
            ));
        }
    };
    let change = client.change(call, options).await?;
    Output::new(&change, change_text(&change))
}

/// Finds a rule by its target, however it is written, or by its id.
async fn find(client: &Client, text: &str) -> Result<u64, ApiError> {
    let status = client.status().await?;
    let written = text
        .parse::<splitway_core::Target>()
        .map(|target| target.to_string())
        .ok();
    let found = status
        .rules
        .iter()
        .find(|rule| Some(&rule.target) == written.as_ref() || rule.id.to_string() == text);
    let missing = || ApiError::new(ErrorCode::UnknownRule, format!("there is no rule {text:?}"));
    found.map(|rule| rule.id).ok_or_else(missing)
}

fn read_document(file: &PathBuf) -> Result<splitway_api::ConfigDocument, ApiError> {
    let invalid = |error: String| {
        ApiError::new(
            ErrorCode::Invalid,
            format!("the configuration cannot be used: {error}"),
        )
    };
    let mut text = String::new();
    if file.as_os_str() == "-" {
        io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| invalid(e.to_string()))?;
    } else {
        text = fs::read_to_string(file).map_err(|e| invalid(e.to_string()))?;
    }
    serde_json::from_str(&text).map_err(|e| invalid(e.to_string()))
}

async fn clean(dns_only: bool, options: Options) -> Result<Output, ApiError> {
    let failed = |error: String| ApiError::new(ErrorCode::Network, error);
    let running = match Client::connect().await {
        Ok(client) => client.status().await.is_ok(),
        Err(_) => false,
    };
    if running && !dns_only {
        let message = "the service is running and would undo the cleanup";
        let mut error = ApiError::new(ErrorCode::NotAllowed, message);
        "Stop it first with `systemctl --user stop splitway`.".clone_into(&mut error.hint);
        return Err(error);
    }
    let mut change = Change {
        api: API,
        changed: true,
        dry_run: options.dry_run,
        risk: None,
        rule: None,
        warnings: vec![],
    };
    if options.dry_run {
        return Output::new(&change, change_text(&change));
    }
    let system = Connection::system().await?;
    let network = NetworkManager::new(system);
    if dns_only {
        remove_dns(&network)
            .await
            .map_err(|e| failed(e.to_string()))?;
    } else {
        let paths = Paths::of_user().map_err(|e| failed(e.to_string()))?;
        let connected = cleanup(&network, &paths)
            .await
            .map_err(|e| failed(e.to_string()))?;
        if connected > 0 {
            let note = "reconnect the VPN for its original settings to take effect";
            change.warnings.push(note.to_owned());
        }
    }
    Output::new(&change, change_text(&change))
}
