//! Prints what the client sees in the running NetworkManager. Changes nothing.
//!
//! The output holds real names and addresses: do not paste it in public.

use splitway_nm::{Network, NetworkManager};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let nm = NetworkManager::new(zbus::Connection::system().await?);
    for profile in nm.profiles().await? {
        println!("{profile:?}: {:#?}", nm.state(&profile.id).await?);
    }
    println!("{:#?}", nm.physical().await?);
    Ok(())
}
