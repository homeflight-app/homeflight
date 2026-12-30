//! The errors of the tool, and the English line each one prints.

use core::fmt;

use hf_delivery::Block;
use hf_pairing::Reason;
use hf_proto::Error as ProtoError;
use hf_proto::common::Id16;

/// Why a command failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The home directory or a file of it.
    Io(std::io::Error),
    /// A state file that is not what this version writes.
    Json(serde_json::Error),
    /// The state or the list of transfers is of a newer version than this one: nothing of it was touched.
    Newer,
    /// A key, card, list or message of the protocol.
    Proto(ProtoError),
    /// The pairing failed for this reason (§9).
    Pair(Reason),
    /// The device just paired is already here as the other kind: one's own, or a person's.
    Already,
    /// The relay client of a `relay set`.
    Relay(hf_transport_relay::ClientError),
    /// The relay closed the rendezvous channel with this code.
    Closed(ProtoError),
    /// The relay's daily limit is spent; `resets` is when it resets, Unix seconds.
    QuotaToday {
        /// When the relay's day resets, Unix seconds.
        resets: u64,
        /// The transfer to resume after the reset.
        tid: Id16,
    },
    /// The command line or the state does not allow what was asked.
    Usage(String),
    /// The TLS setup or the pinned certificate.
    Tls(String),
    /// The rendezvous WebSocket.
    Ws(String),
    /// The iroh endpoint or the object it moved.
    Iroh(String),
    /// A send refused before it was sealed.
    Blocked(Block),
    /// The receiver's `decline`, with its reason (§7.2).
    Declined(u64),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "file: {e}"),
            Error::Json(e) => write!(f, "unreadable state: {e}"),
            Error::Newer => f.write_str("this device has data of a newer version: update the app"),
            Error::Proto(e) => write!(f, "protocol: {e}"),
            Error::Pair(r) => write!(f, "pairing: {}", reason(*r)),
            Error::Relay(e) => write!(f, "relay: {e}"),
            Error::Already => f.write_str("that device is already paired"),
            Error::Closed(code) => write!(f, "the relay closed the channel: {code}"),
            Error::QuotaToday { resets, tid } => write!(
                f,
                "the relay's limit for today is reached; it resets at {}. The transfer is kept: run `send --resume {}` then, or connect both computers directly",
                at_utc(*resets),
                hex::encode(tid),
            ),
            Error::Usage(text) | Error::Tls(text) | Error::Ws(text) => f.write_str(text),
            Error::Iroh(text) => write!(f, "transfer: {text}"),
            Error::Blocked(block) => f.write_str(match block {
                Block::Revoked => "the other device ended the pairing",
                Block::UpdateNeeded => "the other device has to update the app",
                Block::TooBig => "too big to send",
                Block::QuotaToday(_) => "the relay's limit for today is reached",
            }),
            Error::Declined(reason) => {
                write!(f, "the other device declined it: {}", declined(*reason))
            }
        }
    }
}

/// The hour of `secs`, Unix seconds.
pub(crate) fn at_utc(secs: u64) -> String {
    let (hour, minute) = (secs % 86_400 / 3_600, secs % 3_600 / 60);
    format!("{hour:02}:{minute:02} UTC")
}

impl std::error::Error for Error {}

impl Error {
    /// Whether the relay could not be reached at all: there is no network, or it is down.
    #[must_use]
    pub fn offline(&self) -> bool {
        matches!(
            self,
            Error::Relay(hf_transport_relay::ClientError::Transport)
        )
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}

impl From<ProtoError> for Error {
    fn from(e: ProtoError) -> Self {
        Error::Proto(e)
    }
}

impl From<hf_transport_relay::ClientError> for Error {
    fn from(e: hf_transport_relay::ClientError) -> Self {
        Error::Relay(e)
    }
}

impl From<hex::FromHexError> for Error {
    fn from(e: hex::FromHexError) -> Self {
        Error::Usage(format!("invalid hex: {e}"))
    }
}

/// The `decline` reason of §7.2 in words.
fn declined(reason: u64) -> &'static str {
    match reason {
        1 => "someone there refused it",
        2 => "it blocks this device",
        3 => "it has no space",
        4 => "it reached its limit",
        5 => "it is too big for it",
        _ => "other reason",
    }
}

/// The reason of §9 in words a user can act on.
fn reason(reason: Reason) -> &'static str {
    match reason {
        Reason::InviteUsed => "the invitation was already used",
        Reason::InviteExpired => "the invitation expired",
        Reason::ScanFromApp => "it is your own device's QR: scan it from the app",
        Reason::BadInput => "the link or code cannot be read",
        Reason::Handshake => {
            "the code is not the same on both computers, or someone is in the middle"
        }
        Reason::Timeout => "the other computer did not answer in time",
        Reason::Peer => "the other computer sent something invalid",
        Reason::RelationMismatch => "the two computers chose different pairings",
        Reason::Declined => "pairing declined",
        Reason::PeerDeclined => "the other computer declined it",
        Reason::Internal => "a generator or the invitation store failed",
    }
}
