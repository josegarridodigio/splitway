//! Errors a caller can act on.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::INTERFACE;

/// Stable names for what can go wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    Invalid,
    Forbidden,
    /// Only Tailscale reaches the destination, and it needs no rule.
    OnlyTailscale,
    Duplicate,
    UnknownVpn,
    UnknownRule,
    UnknownProfile,
    NothingToUndo,
    NotManaged,
    /// The VPN runs over PPP, whose routes cannot be changed.
    Unsupported,
    NotAllowed,
    /// The action can cut connectivity and was not confirmed.
    NeedsConfirmation,
    NotRunning,
    Storage,
    Network,
    Tailscale,
    Internal,
}

/// Every code with its name on D-Bus.
const NAMES: [(ErrorCode, &str); 17] = [
    (ErrorCode::Invalid, "Invalid"),
    (ErrorCode::Forbidden, "Forbidden"),
    (ErrorCode::OnlyTailscale, "OnlyTailscale"),
    (ErrorCode::Duplicate, "Duplicate"),
    (ErrorCode::UnknownVpn, "UnknownVpn"),
    (ErrorCode::UnknownRule, "UnknownRule"),
    (ErrorCode::UnknownProfile, "UnknownProfile"),
    (ErrorCode::NothingToUndo, "NothingToUndo"),
    (ErrorCode::NotManaged, "NotManaged"),
    (ErrorCode::Unsupported, "Unsupported"),
    (ErrorCode::NotAllowed, "NotAllowed"),
    (ErrorCode::NeedsConfirmation, "NeedsConfirmation"),
    (ErrorCode::NotRunning, "NotRunning"),
    (ErrorCode::Storage, "Storage"),
    (ErrorCode::Network, "Network"),
    (ErrorCode::Tailscale, "Tailscale"),
    (ErrorCode::Internal, "Internal"),
];

impl ErrorCode {
    /// The error's full name on D-Bus.
    pub fn dbus_name(self) -> String {
        let name = NAMES
            .iter()
            .find(|(code, _)| *code == self)
            .map_or("Internal", |(_, n)| n);
        format!("{INTERFACE}.Error.{name}")
    }

    pub fn from_dbus_name(name: &str) -> Option<Self> {
        let name = name.strip_prefix(INTERFACE)?.strip_prefix(".Error.")?;
        NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(code, _)| *code)
    }

    /// What to do about it.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Invalid => {
                "Use an IP address, a range like 203.0.113.0/24, a domain like build.example.com \
                 or a wildcard like *.example.com."
            }
            Self::Forbidden => "Choose a narrower destination that leaves out the local network.",
            Self::OnlyTailscale => {
                "It needs no rule: it works while Tailscale is on with the account that has it. See \
                 `splitway tailscale status`."
            }
            Self::Duplicate => "Remove the existing rule first, or keep it as it is.",
            Self::UnknownVpn => "List the VPNs with `splitway vpn list`.",
            Self::UnknownRule => "List the rules with `splitway rule list`.",
            Self::UnknownProfile => "List the profiles with `splitway tailscale status`.",
            Self::NothingToUndo => "Only the last removed rule can be brought back.",
            Self::NotManaged => "Manage it first with `splitway vpn set NAME --managed on`.",
            Self::Unsupported => {
                "Use an OpenVPN or OpenConnect profile for the same server, if it offers one."
            }
            Self::NotAllowed => {
                "An administrator can allow it once with `sudo tailscale set --operator=$USER`."
            }
            Self::NeedsConfirmation => {
                "Ask the user. If they agree, repeat the request confirming it: `--yes` on the \
                 command line, `confirm` in MCP."
            }
            Self::NotRunning => "Start it with `systemctl --user start splitway`.",
            Self::Storage => "Check the free space and permissions of ~/.config/splitway.",
            Self::Network | Self::Internal => "Run `splitway doctor` to find the cause.",
            Self::Tailscale => "Run `tailscale status` to see what it says.",
        }
    }

    /// The exit status of the command line.
    pub fn exit_status(self) -> u8 {
        match self {
            Self::NotRunning => 3,
            Self::NeedsConfirmation => 5,
            Self::Storage | Self::Network | Self::Tailscale | Self::Internal => 1,
            _ => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, thiserror::Error)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    pub hint: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: code.hint().to_owned(),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<zbus::Error> for ApiError {
    fn from(error: zbus::Error) -> Self {
        use zbus::fdo::Error::{NameHasNoOwner, NoReply, ServiceUnknown};
        match &error {
            zbus::Error::MethodError(name, detail, _) => {
                let code = ErrorCode::from_dbus_name(name.as_str()).unwrap_or(ErrorCode::Internal);
                Self::new(code, detail.clone().unwrap_or_else(|| name.to_string()))
            }
            zbus::Error::FDO(standard)
                if matches!(
                    **standard,
                    NameHasNoOwner(_) | NoReply(_) | ServiceUnknown(_)
                ) =>
            {
                Self::new(ErrorCode::NotRunning, "the Splitway daemon is not running")
            }
            _ => Self::new(ErrorCode::Internal, error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_survives_the_bus() {
        for (code, _) in NAMES {
            assert_eq!(ErrorCode::from_dbus_name(&code.dbus_name()), Some(code));
            assert_ne!(code.hint(), "");
        }
        assert_eq!(ErrorCode::from_dbus_name("org.example.Error.Invalid"), None);
    }
}
