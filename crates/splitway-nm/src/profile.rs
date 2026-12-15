//! Splitting a saved VPN profile, and undoing it.

use zbus::OwnedVariant;

use crate::{
    SavedProfile,
    bus::{Settings, read},
};

const KEY: &str = "never-default";

/// Changes only `never-default`, and returns what it was. NetworkManager leaves
/// the default value out, so a missing key means `false`.
pub(crate) fn set_never_default(settings: &mut Settings, to: SavedProfile) -> SavedProfile {
    let mut swap = |family: &str, to: bool| {
        let section = settings.entry(family.to_owned()).or_default();
        let was = read(section, KEY).unwrap_or(false);
        section.insert(KEY.to_owned(), OwnedVariant::from(to));
        was
    };
    SavedProfile {
        never_default4: swap("ipv4", to.never_default4),
        never_default6: swap("ipv6", to.never_default6),
    }
}
