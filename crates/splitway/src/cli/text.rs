//! What people read. Writing to a string cannot fail, so those results are ignored.

use std::fmt::Write;

use serde::Serialize;
use splitway_api::{Change, Check, DoctorReport, History, Status, Traffic};

fn name<T: Serialize>(value: T) -> String {
    let value = serde_json::to_value(value).unwrap_or_default();
    value.as_str().unwrap_or_default().replace('-', " ")
}

fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let width = |column: usize| {
        rows.iter()
            .filter_map(|row| row.get(column))
            .map(|cell| cell.chars().count())
            .max()
    };
    let widths: Vec<usize> = (0..columns)
        .map(|column| width(column).unwrap_or(0))
        .collect();
    let line = |row: &Vec<String>| {
        let cells = row
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"));
        cells.collect::<Vec<_>>().join("  ").trim_end().to_owned()
    };
    rows.iter().map(line).collect::<Vec<_>>().join("\n")
}

pub(super) fn rules_text(status: &Status) -> String {
    if status.rules.is_empty() {
        return "No rules yet. Add one with `splitway rule add build.example.com`.".to_owned();
    }
    let rows = status.rules.iter().map(|rule| {
        let vpn = status
            .vpns
            .iter()
            .find(|vpn| Some(&vpn.id) == rule.vpn.as_ref());
        let via = rule.tailscale.as_ref().map(|id| {
            let profiles = status
                .tailscale
                .iter()
                .flat_map(|tailscale| &tailscale.profiles);
            let mut label = profiles
                .filter(|profile| profile.id == *id)
                .map(|profile| &profile.label);
            format!("Tailscale · {}", label.next().unwrap_or(id))
        });
        let addresses = match &rule.addresses[..] {
            [] => String::new(),
            [one] => one.to_string(),
            many => format!("{} addresses", many.len()),
        };
        let state = rule.detail.as_ref().map_or(name(rule.state), |detail| {
            format!("{}: {detail}", name(rule.state))
        });
        let via = via.unwrap_or_else(|| vpn.map_or("missing VPN", |vpn| &vpn.name).to_owned());
        vec![
            rule.id.to_string(),
            rule.target.clone(),
            via,
            addresses,
            state,
        ]
    });
    table(&rows.collect::<Vec<_>>())
}

pub(super) fn vpns_text(status: &Status) -> String {
    if status.vpns.is_empty() {
        return "NetworkManager has no VPN. Add one in GNOME Settings.".to_owned();
    }
    let rows = status.vpns.iter().map(|vpn| {
        let managed = match (vpn.managed, vpn.traffic) {
            (false, _) => "not managed",
            (true, Traffic::Chosen) => "chosen sites",
            (true, Traffic::All) if vpn.carries_all => "all traffic",
            (true, Traffic::All) => "all traffic when connected",
        };
        vec![vpn.name.clone(), name(vpn.health), managed.to_owned()]
    });
    table(&rows.collect::<Vec<_>>())
}

pub(super) fn tailscale_text(status: &Status) -> String {
    let Some(tailscale) = &status.tailscale else {
        return "Not installed.".to_owned();
    };
    let mut text = name(tailscale.state);
    if let Some(node) = &tailscale.exit_node {
        let _ = write!(text, ", all traffic goes through {node}");
    }
    let rows = tailscale.profiles.iter().map(|profile| {
        let mark = if profile.active { "*" } else { " " };
        vec![mark.to_owned(), profile.id.clone(), profile.label.clone()]
    });
    format!("{text}\n{}", table(&rows.collect::<Vec<_>>()))
}

pub(super) fn status_text(status: &Status) -> String {
    let mut text = format!(
        "VPNs\n{}\n\nRules\n{}",
        vpns_text(status),
        rules_text(status)
    );
    if status.tailscale.is_some() {
        let _ = write!(text, "\n\nTailscale\n{}", tailscale_text(status));
    }
    text
}

pub(super) fn check_text(check: &Check) -> String {
    let rows = check.addresses.iter().map(|probe| {
        let interface = probe
            .interface
            .clone()
            .unwrap_or_else(|| "no route".to_owned());
        vec![probe.address.to_string(), interface]
    });
    format!("{}\n{}", check.reason, table(&rows.collect::<Vec<_>>()))
}

pub(super) fn history_text(history: &History) -> String {
    if history.changes.is_empty() {
        return "No changes yet.".to_owned();
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs());
    let rows = history.changes.iter().map(|change| {
        let minutes = now.saturating_sub(change.at) / 60;
        let ago = match minutes {
            0 => "just now".to_owned(),
            1..60 => format!("{minutes} min ago"),
            60..1440 => format!("{} h ago", minutes / 60),
            _ => format!("{} days ago", minutes / 1440),
        };
        vec![
            ago,
            name(change.origin),
            change.action.replace('-', " "),
            change.detail.clone(),
        ]
    });
    table(&rows.collect::<Vec<_>>())
}

pub(super) fn change_text(change: &Change) -> String {
    let mut text = match (change.changed, change.dry_run) {
        (false, _) => "Nothing to change.",
        (true, true) => "It would be done. Nothing was changed.",
        (true, false) => "Done.",
    }
    .to_owned();
    if let (true, Some(risk)) = (change.dry_run, &change.risk) {
        let _ = write!(text, "\nIt needs --yes: {risk}.");
    }
    for warning in &change.warnings {
        let _ = write!(text, "\nWarning: {warning}.");
    }
    text
}

pub(super) fn doctor_text(report: &DoctorReport) -> String {
    let rows = report.checks.iter().map(|check| {
        let mark = if check.ok { "ok" } else { "FAIL" };
        vec![mark.to_owned(), check.name.clone(), check.detail.clone()]
    });
    table(&rows.collect::<Vec<_>>())
}
