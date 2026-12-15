//! The few D-Bus primitives the client is built on.

use std::{collections::HashMap, time::Duration};

use serde::{Serialize, de::DeserializeOwned};
use tokio::time::timeout;
use zbus::{Connection, DynamicType, Error, OwnedVariant, Type, fdo};

use crate::NmError;

pub(crate) const NM: &str = "org.freedesktop.NetworkManager";
pub(crate) const ROOT: &str = "/org/freedesktop/NetworkManager";
/// How NetworkManager writes "no object".
pub(crate) const NOTHING: &str = "/";

const CALL_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) type Section = HashMap<String, OwnedVariant>;
/// A connection profile, as NetworkManager describes it.
pub(crate) type Settings = HashMap<String, Section>;

#[derive(Debug, Clone)]
pub(crate) struct Bus(pub(crate) Connection);

impl Bus {
    pub(crate) async fn call<B, R>(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<R, NmError>
    where
        B: Serialize + DynamicType + Sync,
        R: DeserializeOwned + Type,
    {
        let call = self
            .0
            .call_method(Some(NM), path, Some(interface), method, body);
        let reply = timeout(CALL_TIMEOUT, call)
            .await
            .map_err(|_| NmError::Timeout)??;
        Ok(reply.body().deserialize()?)
    }

    /// Reads a property. `None` means the object no longer exists, which is
    /// normal: NetworkManager deletes them while we look.
    pub(crate) async fn get<T>(
        &self,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Result<Option<T>, NmError>
    where
        T: TryFrom<OwnedVariant>,
        T::Error: Into<Error>,
    {
        let properties = "org.freedesktop.DBus.Properties";
        let value = self
            .call::<_, OwnedVariant>(path, properties, "Get", &(interface, name))
            .await;
        match value {
            Ok(value) => T::try_from(value)
                .map(Some)
                .map_err(|e| NmError::from(e.into())),
            Err(NmError::Bus(Error::FDO(error))) if is_gone(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn is_gone(error: &fdo::Error) -> bool {
    use fdo::Error::{UnknownInterface, UnknownMethod, UnknownObject, UnknownProperty};
    matches!(
        error,
        UnknownObject(_) | UnknownMethod(_) | UnknownInterface(_) | UnknownProperty(_)
    )
}

impl From<Error> for NmError {
    fn from(error: Error) -> Self {
        use fdo::Error::{AccessDenied, NameHasNoOwner, NoReply, ServiceUnknown};
        match &error {
            Error::FDO(standard) => match &**standard {
                ServiceUnknown(_) | NameHasNoOwner(_) | NoReply(_) => Self::Unavailable,
                AccessDenied(detail) => Self::Denied(detail.clone()),
                _ => Self::Bus(error),
            },
            Error::MethodError(name, detail, _) if name.as_str().ends_with(".PermissionDenied") => {
                Self::Denied(detail.clone().unwrap_or_default())
            }
            _ => Self::Bus(error),
        }
    }
}

/// Reads a key of a settings section or of an entry in a list.
pub(crate) fn read<T: TryFrom<OwnedVariant>>(section: &Section, key: &str) -> Option<T> {
    section
        .get(key)
        .cloned()
        .and_then(|value| value.try_into().ok())
}
