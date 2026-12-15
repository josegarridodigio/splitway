//! The tun device the DNS responder listens on.

use std::net::Ipv4Addr;

use nix::unistd::{User, getuid};
use zbus::{OwnedVariant, Variant};

use crate::{
    DnsScope,
    bus::{Section, Settings},
};

/// Name of both the device and its connection.
pub const DNS_TUN: &str = "splitway0";

/// Where the responder answers. The range is reserved for benchmarks, so no
/// real destination is ever hidden by it.
pub const RESPONDER_ADDRESS: Ipv4Addr = Ipv4Addr::new(198, 18, 53, 2);

const DEVICE_ADDRESS: Ipv4Addr = Ipv4Addr::new(198, 18, 53, 1);
const PREFIX: u32 = 30;
const MODE_TUN: u32 = 1;
/// Negative, so that the same domains announced by a VPN do not take over.
const DNS_PRIORITY: i32 = -50;

/// The connection profile of the device. It is never written to disk.
pub(crate) fn settings(scope: &DnsScope) -> Result<Settings, zbus::Error> {
    let uid = getuid();
    let user = User::from_uid(uid).ok().flatten().map(|user| user.name);
    let permissions: Vec<String> = user.iter().map(|name| format!("user:{name}:")).collect();
    let address = section([
        ("address", DEVICE_ADDRESS.to_string().into()),
        ("prefix", PREFIX.into()),
    ])?;
    Ok(Settings::from([
        (
            "connection".to_owned(),
            section([
                ("id", DNS_TUN.into()),
                ("uuid", uuid::Uuid::new_v4().to_string().into()),
                ("type", "tun".into()),
                ("interface-name", DNS_TUN.into()),
                ("autoconnect", false.into()),
                ("permissions", permissions.into()),
            ])?,
        ),
        (
            "tun".to_owned(),
            section([("mode", MODE_TUN.into()), ("owner", uid.to_string().into())])?,
        ),
        (
            "ipv4".to_owned(),
            section([
                ("method", "manual".into()),
                ("address-data", vec![address].into()),
                ("dns-data", vec![RESPONDER_ADDRESS.to_string()].into()),
                ("dns-search", search(scope).into()),
                ("dns-priority", DNS_PRIORITY.into()),
                ("never-default", true.into()),
                // Nobody else is on this link, so there is nobody to ask whether the
                // address is taken. The question alone can keep it from being ready.
                ("dad-timeout", 0i32.into()),
            ])?,
        ),
        ("ipv6".to_owned(), section([("method", "disabled".into())])?),
    ]))
}

/// Routing-only domains: they direct queries but never complete short names.
pub(crate) fn search(scope: &DnsScope) -> Vec<String> {
    match scope {
        DnsScope::Domains(domains) => domains.iter().map(|domain| format!("~{domain}")).collect(),
        DnsScope::Everything => vec!["~.".to_owned()],
    }
}

fn section<const N: usize>(values: [(&str, Variant<'_>); N]) -> Result<Section, zbus::Error> {
    let owned = values.into_iter().map(|(key, value)| {
        let value: OwnedVariant = value.try_into_owned()?;
        Ok((key.to_owned(), value))
    });
    owned.collect()
}
