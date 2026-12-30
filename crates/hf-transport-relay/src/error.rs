//! Errors of the relay client. They carry codes and numbers only: never a mailbox id, token or URL.

use core::fmt;

use hf_proto::Error;
use hf_proto::relay::QuotaStatusHeader;

/// Why a relay call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// The relay answered with a §12 error. `quota` is its `HF-Quota-Status`, when it sent one
    /// (`QuotaExceeded` carries it so the caller can show when the day resets).
    Relay {
        /// The code.
        code: Error,
        /// Seconds the relay asked to wait.
        retry_after: Option<u64>,
        /// The `HF-Quota-Status` header of the answer.
        quota: Option<QuotaStatusHeader>,
    },
    /// An HTTP status whose body is not a `relay-error`.
    Status(u16),
    /// The connection or the request failed before an answer.
    Transport,
    /// The relay sent something that is not in the protocol, or its proof-of-work parameters are above the
    /// caps: it counts as unavailable.
    Protocol,
    /// The URL is not `https://` and the config is not `dev`, or the TLS setup failed.
    Insecure,
    /// The client was closed.
    Closed,
    /// The reader or writer given for an object failed, or the object is not `length` bytes long.
    Object,
}

impl ClientError {
    /// The §12 code, when the relay sent one.
    #[must_use]
    pub fn code(&self) -> Option<Error> {
        match self {
            ClientError::Relay { code, .. } => Some(*code),
            _ => None,
        }
    }
}

impl From<Error> for ClientError {
    fn from(code: Error) -> Self {
        ClientError::Relay {
            code,
            retry_after: None,
            quota: None,
        }
    }
}

impl From<reqwest::Error> for ClientError {
    fn from(_: reqwest::Error) -> Self {
        ClientError::Transport
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Relay { code, .. } => write!(f, "relay error {code}"),
            ClientError::Status(s) => write!(f, "relay status {s}"),
            ClientError::Transport => f.write_str("relay unreachable"),
            ClientError::Protocol => f.write_str("relay protocol violation"),
            ClientError::Insecure => f.write_str("relay URL not allowed"),
            ClientError::Closed => f.write_str("relay client closed"),
            ClientError::Object => f.write_str("object stream failed"),
        }
    }
}

impl std::error::Error for ClientError {}
