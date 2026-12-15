//! Changing the routes of a live device.

use std::{
    collections::{BTreeSet, HashMap},
    net::IpAddr,
};

use ipnet::IpNet;
use zbus::{OwnedVariant, Variant};

use crate::bus::{Section, Settings, read};

/// Edits the routes in a device's applied settings.
///
/// The gateway goes away because NetworkManager would turn it into a second
/// default route. The deprecated lists go away because they repeat the ones
/// that are edited here.
pub(crate) fn edit_routes(
    settings: &mut Settings,
    add: &BTreeSet<IpNet>,
    remove: &BTreeSet<IpNet>,
) -> Result<(), zbus::Error> {
    for (family, is_v4) in [("ipv4", true), ("ipv6", false)] {
        let of_family = |nets: &BTreeSet<IpNet>| -> BTreeSet<IpNet> {
            nets.iter()
                .filter(|n| n.addr().is_ipv4() == is_v4)
                .copied()
                .collect()
        };
        let (add, remove) = (of_family(add), of_family(remove));
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        let section = settings.entry(family.to_owned()).or_default();
        let mut routes: Vec<Section> = read(section, "route-data").unwrap_or_default();
        routes.retain(|r| entry_net(r, "dest").is_none_or(|net| !remove.contains(&net)));
        let present: BTreeSet<IpNet> = routes.iter().filter_map(|r| entry_net(r, "dest")).collect();
        for net in add.difference(&present) {
            routes.push(HashMap::from([
                (
                    "dest".to_owned(),
                    Variant::from(net.addr().to_string()).try_into_owned()?,
                ),
                (
                    "prefix".to_owned(),
                    OwnedVariant::from(u32::from(net.prefix_len())),
                ),
            ]));
        }
        for key in ["gateway", "routes", "addresses"] {
            section.remove(key);
        }
        section.insert("never-default".to_owned(), OwnedVariant::from(true));
        section.insert(
            "route-data".to_owned(),
            Variant::from(routes).try_into_owned()?,
        );
    }
    Ok(())
}

/// The range of a route or address entry, whose address is under `key`.
pub(crate) fn entry_net(entry: &Section, key: &str) -> Option<IpNet> {
    let ip: IpAddr = read::<String>(entry, key)?.parse().ok()?;
    let prefix = u8::try_from(read::<u32>(entry, "prefix")?).ok()?;
    IpNet::new(ip, prefix).ok().map(|net| net.trunc())
}
