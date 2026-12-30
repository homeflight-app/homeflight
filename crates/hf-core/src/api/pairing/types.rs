//! How a pairing starts and what it tells the shell.

use std::fmt;

use hf_pairing::Reason;
use hf_proto::pairing::Invite;

use crate::error::Error;

/// How another person gets an invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteBy {
    /// A QR code they scan here.
    Qr,
    /// A link sent to them.
    Link,
    /// A code read to them.
    Code,
}

/// How to pair.
#[derive(Clone)]
pub enum PairStart {
    /// Show this device's QR link for another of the user's own.
    InviteOwnQr,
    /// Show a code for another of the user's own devices.
    InviteOwnCode,
    /// Join with the link the other device shows.
    JoinLink {
        /// The link.
        link: String,
        /// It came from this app's camera.
        scanned: bool,
    },
    /// Join with the code another of the user's own devices shows.
    JoinCode(String),
    /// Join with the code another person gives.
    JoinPersonCode(String),
    /// Invite another person to send to the inbox, or to one folder; not to a folder by code.
    InvitePerson {
        /// How they get it.
        by: InviteBy,
        /// The [`Folder`](crate::api::Folder)'s id.
        folder: Option<String>,
        /// What the inviter calls them, 1 to 64 bytes: the destination gets this name.
        name_hint: String,
    },
}

/// Never a link, a code or a person's name.
impl fmt::Debug for PairStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InviteOwnQr => f.write_str("InviteOwnQr"),
            Self::InviteOwnCode => f.write_str("InviteOwnCode"),
            Self::JoinLink { scanned, .. } => {
                write!(f, "JoinLink {{ scanned: {scanned}, .. }}")
            }
            Self::JoinCode(_) => f.write_str("JoinCode(..)"),
            Self::JoinPersonCode(_) => f.write_str("JoinPersonCode(..)"),
            Self::InvitePerson { by, folder, .. } => {
                write!(f, "InvitePerson {{ by: {by:?}, folder: {folder:?}, .. }}")
            }
        }
    }
}

impl PairStart {
    /// Whether it pairs another person's device.
    pub(super) fn person(&self) -> bool {
        match self {
            Self::InviteOwnQr | Self::InviteOwnCode | Self::JoinCode(_) => false,
            Self::JoinLink { link, .. } => Invite::from_link(link).is_ok_and(|i| i.kind != 1),
            Self::JoinPersonCode(_) | Self::InvitePerson { .. } => true,
        }
    }
}

/// What a pairing tells the shell.
#[derive(Clone, PartialEq, Eq)]
pub enum PairingStep {
    /// The link to show as a QR code.
    ShowLink(String),
    /// The code to show.
    ShowCode(String),
    /// Ask the user to compare, and answer with [`Core::pair_confirm`](crate::api::Core::pair_confirm).
    Emojis {
        /// The same four on both devices.
        emojis: [String; 4],
        /// The other device's name.
        peer_name: String,
        /// Its platform (§3.3 key 4).
        platform: u64,
        /// It is another person's device.
        person: bool,
    },
    /// The pair is stored.
    Paired {
        /// The other device's name.
        name: String,
    },
    /// The pairing ended with nothing stored.
    Failed(PairFailure),
}

/// Never a link or a code.
impl fmt::Debug for PairingStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ShowLink(_) => f.write_str("ShowLink(..)"),
            Self::ShowCode(_) => f.write_str("ShowCode(..)"),
            Self::Emojis {
                emojis,
                peer_name,
                platform,
                person,
            } => f
                .debug_struct("Emojis")
                .field("emojis", emojis)
                .field("peer_name", peer_name)
                .field("platform", platform)
                .field("person", person)
                .finish(),
            Self::Paired { name } => f.debug_struct("Paired").field("name", name).finish(),
            Self::Failed(reason) => f.debug_tuple("Failed").field(reason).finish(),
        }
    }
}

/// Why a pairing failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairFailure {
    /// The invite was already used.
    Used,
    /// The invite expired.
    Expired,
    /// One of the two users said no.
    Refused,
    /// The other device did not answer in time.
    Timeout,
    /// An own-device link that was not scanned (wire §9.2 rule 2).
    NotFromCamera,
    /// It is already there as the other kind: a device of one's own, or a person's.
    Already,
    /// Anything else.
    Other,
}

impl From<&Error> for PairFailure {
    fn from(error: &Error) -> Self {
        match error {
            Error::Pair(Reason::InviteUsed) => Self::Used,
            Error::Pair(Reason::InviteExpired) => Self::Expired,
            Error::Pair(Reason::Declined | Reason::PeerDeclined) => Self::Refused,
            Error::Pair(Reason::Timeout) => Self::Timeout,
            Error::Pair(Reason::ScanFromApp) => Self::NotFromCamera,
            Error::Already => Self::Already,
            _ => Self::Other,
        }
    }
}
