//! Copies of the engine's types that cross the border: the device, its settings and the events.
//!
//! What can hold a file name, a path, a pairing link or a code has no `Debug`, so it reaches no log.

#![deny(unsafe_code)]

mod calls;
mod pairing;
mod transfer;

use hf_core::api as core;

pub use calls::{
    Destination, DestinationKind, Forecast, Invitation, InviteBy, NoteInput, PairStart,
    PushService, PushShown,
};
pub use pairing::{PairFailure, PairingStep};
pub use transfer::{
    Act, Action, Direction, FailReason, NoteView, Phrase, SendState, Transfer, WaitReason,
};

/// Why a call failed. `code` is stable; `detail` is a fixed English line for logs, never a secret, a name
/// or a path. (Not `message`: Kotlin's exceptions have one already.)
#[derive(Debug, uniffi::Error)]
pub enum FfiError {
    /// The only shape an error has.
    Failed {
        /// What kind of failure.
        code: String,
        /// The line.
        detail: String,
    },
}

impl std::fmt::Display for FfiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let FfiError::Failed { code, detail } = self;
        write!(f, "{code}: {detail}")
    }
}

impl std::error::Error for FfiError {}

impl FfiError {
    fn new(code: &str, detail: impl Into<String>) -> Self {
        FfiError::Failed {
            code: code.into(),
            detail: detail.into(),
        }
    }

    pub(crate) fn callback() -> Self {
        FfiError::new("callback", "the app failed to answer")
    }

    pub(crate) fn size() -> Self {
        FfiError::new("usage", "a size cannot be negative")
    }
}

/// Whatever the app threw is dropped.
impl From<uniffi::UnexpectedUniFFICallbackError> for FfiError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        FfiError::callback()
    }
}

/// The engine's own texts may hold paths, so only the fixed ones are passed on.
impl From<hf_core::Error> for FfiError {
    fn from(error: hf_core::Error) -> Self {
        use hf_core::Error as E;
        let (code, detail) = match &error {
            E::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => {
                ("no_space", "this device has no room")
            }
            E::Io(_) => ("io", "a file could not be read or written"),
            E::Json(_) => ("state", "unreadable state"),
            E::Newer => ("newer", "the data is of a newer version"),
            E::Proto(_) => ("protocol", "invalid protocol data"),
            E::Relay(_) => ("relay", "the relay connection failed"),
            E::Closed(_) => ("closed", "the relay closed the channel"),
            E::QuotaToday { .. } => ("quota_today", "the relay's limit for today is reached"),
            E::Usage(_) => ("usage", "not allowed in this state"),
            E::Tls(_) => ("tls", "the TLS setup failed"),
            E::Ws(_) => ("network", "the connection failed"),
            E::Iroh(_) => ("transfer", "the transfer failed"),
            E::Pair(_) => return FfiError::new("pairing", error.to_string()),
            E::Blocked(_) => return FfiError::new("blocked", error.to_string()),
            E::Declined(_) => return FfiError::new("declined", error.to_string()),
            _ => ("other", "the engine failed"),
        };
        FfiError::new(code, detail)
    }
}

/// Kotlin and Swift read the engine's numbers as signed; none comes near the limit.
pub(crate) fn number(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub(crate) fn platform(number: i64) -> Result<hf_core::api::Platform, FfiError> {
    use hf_core::api::Platform as P;
    [
        P::Linux,
        P::Windows,
        P::MacOs,
        P::Ios,
        P::IpadOs,
        P::Android,
        P::AndroidTablet,
    ]
    .into_iter()
    .find(|p| *p as i64 == number)
    .ok_or_else(|| FfiError::new("usage", "unknown platform"))
}

/// This device.
#[derive(uniffi::Record)]
pub struct DeviceInfo {
    /// The name other devices see.
    pub name: String,
    /// The first 16 hex digits of the identity key.
    pub identity: String,
    /// The platform (wire §3.3 key 4).
    pub platform: i64,
    /// The relay origin, if there is one.
    pub relay_url: Option<String>,
}

impl From<core::DeviceInfo> for DeviceInfo {
    fn from(d: core::DeviceInfo) -> Self {
        DeviceInfo {
            name: d.name,
            identity: d.identity,
            platform: number(d.platform),
            relay_url: d.relay_url,
        }
    }
}

/// What the app registers in Bonjour.
#[derive(uniffi::Record)]
pub struct LanAnnouncement {
    /// The service type.
    pub service: String,
    /// The instance name.
    pub instance: String,
    /// The port.
    pub port: i32,
    /// The TXT record, `key=value` each.
    pub txt: Vec<String>,
}

impl From<core::LanAnnouncement> for LanAnnouncement {
    fn from(a: core::LanAnnouncement) -> Self {
        LanAnnouncement {
            service: a.service,
            instance: a.instance,
            port: a.port.into(),
            txt: a.txt,
        }
    }
}

/// The relay to register with.
#[derive(uniffi::Record)]
pub struct RelayConfig {
    /// Relay base URL.
    pub url: String,
    /// Allows `http://`: tests only.
    pub dev: bool,
    /// A DER certificate to trust instead of the web roots.
    pub pin_cert: Option<Vec<u8>>,
    /// The user's own `iroh-relay`.
    pub iroh_relay: Option<String>,
    /// A DER certificate to trust for the iroh relay.
    pub iroh_pin_cert: Option<Vec<u8>>,
}

impl From<RelayConfig> for core::RelayConfig {
    fn from(r: RelayConfig) -> Self {
        core::RelayConfig {
            url: r.url,
            dev: r.dev,
            pin_cert: r.pin_cert,
            iroh_relay: r.iroh_relay,
            iroh_pin_cert: r.iroh_pin_cert,
        }
    }
}

/// The user's choices.
#[derive(Debug, uniffi::Record)]
#[allow(clippy::struct_excessive_bools)] // independent on/off switches
pub struct Settings {
    /// Whether finished transfers stay in the list.
    pub keep_history: bool,
    /// Whether the guardian runs.
    pub guardian: bool,
    /// Whether received links open by themselves.
    pub open_links: bool,
    /// Whether received texts are copied by themselves.
    pub copy_texts: bool,
    /// Whether received files open by themselves.
    pub open_files: bool,
}

impl From<core::Settings> for Settings {
    fn from(s: core::Settings) -> Self {
        Settings {
            keep_history: s.keep_history,
            guardian: s.guardian,
            open_links: s.open_links,
            copy_texts: s.copy_texts,
            open_files: s.open_files,
        }
    }
}

impl From<Settings> for core::Settings {
    fn from(s: Settings) -> Self {
        core::Settings {
            keep_history: s.keep_history,
            guardian: s.guardian,
            open_links: s.open_links,
            copy_texts: s.copy_texts,
            open_files: s.open_files,
        }
    }
}

/// Counters since the engine was opened.
#[derive(Debug, uniffi::Record)]
pub struct Diagnostics {
    /// Bytes on a direct path.
    pub direct_bytes: i64,
    /// Bytes through a relay.
    pub relay_bytes: i64,
    /// Whether the service is connected to its relay.
    pub relay_connected: bool,
    /// The version of the engine.
    pub version: String,
}

impl From<core::Diagnostics> for Diagnostics {
    fn from(d: core::Diagnostics) -> Self {
        Diagnostics {
            direct_bytes: number(d.direct_bytes),
            relay_bytes: number(d.relay_bytes),
            relay_connected: d.relay_connected,
            version: d.version,
        }
    }
}

/// What the shell is told.
#[allow(clippy::large_enum_variant)] // converted and handed to the app at once; never stored
#[derive(uniffi::Enum)]
pub enum FfiEvent {
    /// The name or the relay changed.
    Device,
    /// The destinations changed: ask again.
    Destinations,
    /// Something happened in a pairing.
    Pairing {
        /// The pairing.
        id: String,
        /// What happened.
        step: PairingStep,
    },
    /// A send or something received changed.
    Transfer {
        /// As it is now.
        transfer: Transfer,
    },
    /// A person's first send waits for the user.
    FirstSend {
        /// The transfer id.
        id: String,
        /// The person's destination id.
        from: String,
        /// How many things.
        count: u32,
        /// The size of all of them.
        bytes: u64,
    },
    /// The shell may act on something received.
    Act {
        /// The transfer id.
        id: String,
        /// What to do or offer.
        action: Action,
    },
    /// Transfers left the list: ask again.
    History,
}

impl From<core::Event> for FfiEvent {
    fn from(event: core::Event) -> Self {
        match event {
            core::Event::Device => FfiEvent::Device,
            core::Event::Destinations => FfiEvent::Destinations,
            core::Event::Pairing { id, step } => FfiEvent::Pairing {
                id,
                step: step.into(),
            },
            core::Event::Transfer(transfer) => FfiEvent::Transfer {
                transfer: transfer.into(),
            },
            core::Event::FirstSend {
                id,
                from,
                count,
                bytes,
            } => FfiEvent::FirstSend {
                id,
                from,
                count,
                bytes,
            },
            core::Event::Act { id, action } => FfiEvent::Act {
                id,
                action: action.into(),
            },
            core::Event::History => FfiEvent::History,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::FfiError;

    #[test]
    fn a_full_disk_has_its_own_code() {
        let code = |kind: io::ErrorKind| {
            let FfiError::Failed { code, .. } = hf_core::Error::Io(kind.into()).into();
            code
        };
        assert_eq!(code(io::ErrorKind::StorageFull), "no_space");
        assert_eq!(code(io::ErrorKind::NotFound), "io");
    }
}
