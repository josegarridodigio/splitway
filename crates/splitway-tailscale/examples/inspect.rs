//! Summarises what the client sees in the running Tailscale. Changes nothing
//! and prints no account, device or network name.

use splitway_tailscale::{Tailscale, TailscaleCli};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let status = TailscaleCli::default().status().await?;
    println!("state: {:?}", status.state);
    println!("profiles: {}", status.profiles.len());
    println!(
        "active: {}",
        status.profiles.iter().filter(|p| p.active).count()
    );
    let labels: std::collections::BTreeSet<_> = status.profiles.iter().map(|p| &p.label).collect();
    println!("distinct labels: {}", labels.len());
    println!(
        "can control: {}, can switch: {}",
        status.can_control, status.can_switch
    );
    println!("exit node: {}", status.exit_node.is_some());
    println!(
        "routes: {}, DNS suffixes: {}",
        status.routes.len(),
        status.dns_suffixes.len()
    );
    Ok(())
}
