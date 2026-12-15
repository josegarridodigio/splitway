//! The command line, for people and for agents.

mod text;

use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::{ArgAction, Args, Parser, Subcommand};
use serde::Serialize;
use splitway_api::{
    API, ApiError, Call, Change, Client, ErrorCode, Failure, Options, Origin, Traffic, schemas,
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
        #[arg(action = ArgAction::Set, value_parser = on_off, value_name = "on|off")]
        state: bool,
    },
    /// Export the whole configuration, or replace it in one step.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Show the latest changes and who made them.
    History {
        #[command(subcommand)]
        command: Option<HistoryCommand>,
    },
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
    /// Serve AI agents over standard input and output, with the Model Context Protocol.
    Mcp,
    /// Run the daemon in the foreground. The systemd service does this.
    Daemon,
}

#[derive(Debug, Args)]
struct WhichVpn {
    /// Name or id. It can be left out when Splitway manages only one.
    #[arg(long, default_value = "", hide_default_value = true)]
    vpn: String,
    /// Use Tailscale with this profile instead, given by its id or its name.
    /// Opening the destination turns it on.
    #[arg(long, value_name = "PROFILE", conflicts_with = "vpn")]
    tailscale: Option<String>,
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
    /// Choose what goes through a VPN: the sites with a rule, or everything.
    Traffic {
        vpn: String,
        #[arg(value_parser = traffic, value_name = "chosen|all")]
        traffic: Traffic,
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
    Up {
        /// Use this profile, given by its id or its name.
        profile: Option<String>,
    },
    Down,
    /// Choose whether opening a destination turns Tailscale on.
    OnDemand {
        #[arg(action = ArgAction::Set, value_parser = on_off, value_name = "on|off")]
        state: bool,
    },
    /// Change to another profile, given by its id or its name.
    Switch {
        profile: String,
    },
}

#[derive(Debug, Subcommand)]
enum HistoryCommand {
    /// Forget them. What they changed stays as it is.
    Clear,
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    Export,
    /// Replace the configuration with a file, or with standard input for `-`.
    Apply {
        file: PathBuf,
    },
}

fn traffic(text: &str) -> Result<Traffic, String> {
    match text {
        "chosen" => Ok(Traffic::Chosen),
        "all" => Ok(Traffic::All),
        _ => Err("write chosen or all".to_owned()),
    }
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
    if matches!(cli.command, Command::Mcp) {
        let served = splitway_mcp::serve(|| Box::pin(doctor::examine())).await;
        return served.map_or_else(
            |error| {
                eprintln!("splitway: {error}");
                ExitCode::FAILURE
            },
            |()| ExitCode::SUCCESS,
        );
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
        Command::History {
            command: Some(HistoryCommand::Clear),
        } => {
            let history = client.clear_history().await?;
            return Output::new(&history, "Done.".to_owned());
        }
        Command::History { command: None } => {
            let history = client.history().await?;
            return Output::new(&history, history_text(&history));
        }
        Command::Config(ConfigCommand::Export) => {
            let document = client.export().await?;
            let text = serde_json::to_string_pretty(&document).unwrap_or_default();
            return Output::new(&document, text);
        }
        Command::Config(ConfigCommand::Apply { file }) => Call::ApplyConfig(read_document(&file)?),
        Command::Rule(RuleCommand::Add { target, which }) => match which.tailscale {
            Some(profile) => Call::AddTailscaleRule { target, profile },
            None => Call::AddRule {
                target,
                vpn: which.vpn,
            },
        },
        Command::Rule(RuleCommand::Remove { rule }) => {
            Call::RemoveRule(client.find_rule(&rule).await?)
        }
        Command::Rule(RuleCommand::Enable { rule }) => {
            Call::SetRuleEnabled(client.find_rule(&rule).await?, true)
        }
        Command::Rule(RuleCommand::Disable { rule }) => {
            Call::SetRuleEnabled(client.find_rule(&rule).await?, false)
        }
        Command::Rule(RuleCommand::Undo) => Call::UndoRemove,
        Command::Vpn(VpnCommand::On { vpn }) => Call::SetVpnOn(vpn, true),
        Command::Vpn(VpnCommand::Off { vpn }) => Call::SetVpnOn(vpn, false),
        Command::Vpn(VpnCommand::Traffic { vpn, traffic }) => Call::SetVpnTraffic(vpn, traffic),
        Command::Vpn(VpnCommand::Set {
            vpn,
            managed,
            connect_at_login,
            reconnect,
        }) => {
            client
                .configure_vpn(vpn, managed, connect_at_login, reconnect)
                .await?
        }
        Command::Notifications { state } => Call::SetNotifications(state),
        Command::Tailscale(TailscaleCommand::Up { profile }) => {
            profile.map_or(Call::SetTailscaleOn(true), Call::ConnectTailscale)
        }
        Command::Tailscale(TailscaleCommand::OnDemand { state }) => {
            Call::SetTailscaleOnDemand(state)
        }
        Command::Tailscale(TailscaleCommand::Down) => Call::SetTailscaleOn(false),
        Command::Tailscale(TailscaleCommand::Switch { profile }) => {
            client.switch_to(profile).await?
        }
        Command::Doctor
        | Command::Schema
        | Command::Cleanup { .. }
        | Command::Daemon
        | Command::Mcp => {
            return Err(ApiError::new(
                ErrorCode::Internal,
                "this command needs no daemon",
            ));
        }
    };
    let change = client.change(call, options).await?;
    Output::new(&change, change_text(&change))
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

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cli;

    #[test]
    fn every_command_is_well_formed() {
        Cli::command().debug_assert();
    }
}
