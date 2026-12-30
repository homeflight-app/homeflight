//! What the engine's calls take and give.

use hf_core::api as core;

use super::{Phrase, number};

/// How to pair.
#[derive(uniffi::Enum)]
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
    /// Join with the code the other device shows.
    JoinCode {
        /// The code.
        code: String,
    },
    /// Join with the code another person gives.
    JoinPersonCode {
        /// The code.
        code: String,
    },
    /// Invite another person.
    InvitePerson {
        /// How they get it.
        by: InviteBy,
        /// The folder's id; `None` for the inbox.
        folder: Option<String>,
        /// What the user calls them, 1 to 64 bytes.
        name_hint: String,
    },
}

/// How another person gets an invitation.
#[derive(uniffi::Enum)]
pub enum InviteBy {
    /// A QR code they scan here.
    Qr,
    /// A link sent to them.
    Link,
    /// A code read to them.
    Code,
}

/// An invitation by link that still waits for its person.
#[derive(uniffi::Record)]
pub struct Invitation {
    /// `pair_cancel` takes it, and its pairing steps come under it.
    pub id: String,
    /// What the user typed.
    pub name_hint: String,
    /// The link.
    pub link: String,
    /// When the link stops working, Unix seconds.
    pub expires: i64,
}

impl From<core::Invitation> for Invitation {
    fn from(i: core::Invitation) -> Self {
        Invitation {
            id: i.id,
            name_hint: i.name_hint,
            link: i.link,
            expires: number(i.expires),
        }
    }
}

impl From<PairStart> for core::PairStart {
    fn from(start: PairStart) -> Self {
        match start {
            PairStart::InviteOwnQr => core::PairStart::InviteOwnQr,
            PairStart::InviteOwnCode => core::PairStart::InviteOwnCode,
            PairStart::JoinLink { link, scanned } => core::PairStart::JoinLink { link, scanned },
            PairStart::JoinCode { code } => core::PairStart::JoinCode(code),
            PairStart::JoinPersonCode { code } => core::PairStart::JoinPersonCode(code),
            PairStart::InvitePerson {
                by,
                folder,
                name_hint,
            } => core::PairStart::InvitePerson {
                by: match by {
                    InviteBy::Qr => core::InviteBy::Qr,
                    InviteBy::Link => core::InviteBy::Link,
                    InviteBy::Code => core::InviteBy::Code,
                },
                folder,
                name_hint,
            },
        }
    }
}

/// What a destination is.
#[derive(uniffi::Enum)]
pub enum DestinationKind {
    /// A folder of one of the user's own devices.
    OwnFolder,
    /// One of the user's own devices, which names no folder.
    OwnDevice,
    /// Another person.
    Person,
}

/// Something files can be sent to.
#[derive(uniffi::Record)]
pub struct Destination {
    /// "identity" or "identity/folder id", hex.
    pub id: String,
    /// What it is.
    pub kind: DestinationKind,
    /// The user's label, else the device's name.
    pub name: String,
    /// The folder's label, for a folder.
    pub folder: Option<String>,
    /// The device's platform (§3.3 key 4).
    pub platform: i64,
    /// When something was last sent to the device, Unix seconds.
    pub last_used: i64,
    /// The person ended the relation: nothing can be sent, and it can only be removed.
    pub ended: bool,
}

impl From<core::Destination> for Destination {
    fn from(d: core::Destination) -> Self {
        use core::DestinationKind as K;
        Destination {
            id: d.id,
            kind: match d.kind {
                K::OwnFolder => DestinationKind::OwnFolder,
                K::OwnDevice => DestinationKind::OwnDevice,
                K::Person => DestinationKind::Person,
            },
            name: d.name,
            folder: d.folder,
            platform: number(d.platform),
            last_used: number(d.last_used),
            ended: d.ended,
        }
    }
}

/// What will happen with a send.
#[derive(uniffi::Record)]
pub struct Forecast {
    /// It cannot go ahead now; the first phrase says why.
    pub blocked: bool,
    /// The main phrase first.
    pub phrases: Vec<Phrase>,
}

impl From<core::Forecast> for Forecast {
    fn from(f: core::Forecast) -> Self {
        Forecast {
            blocked: f.blocked,
            phrases: f.phrases.into_iter().map(Into::into).collect(),
        }
    }
}

/// What a note carries.
#[derive(uniffi::Enum)]
pub enum NoteInput {
    /// An http or https URL.
    Link {
        /// The URL.
        url: String,
    },
    /// A text.
    Text {
        /// The text.
        text: String,
    },
}

impl From<NoteInput> for core::NoteInput {
    fn from(note: NoteInput) -> Self {
        match note {
            NoteInput::Link { url } => core::NoteInput::Link(url),
            NoteInput::Text { text } => core::NoteInput::Text(text),
        }
    }
}

/// The push service of a phone's platform.
#[derive(Debug, uniffi::Enum)]
pub enum PushService {
    /// Apple's.
    Apns,
    /// Google's.
    Fcm,
}

impl From<PushService> for core::PushService {
    fn from(service: PushService) -> Self {
        match service {
            PushService::Apns => core::PushService::Apns,
            PushService::Fcm => core::PushService::Fcm,
        }
    }
}

/// What a push shows, and what the shell does next (wire §11.4).
#[derive(uniffi::Enum)]
pub enum PushShown {
    /// Nothing in the payload may be shown. The shell shows the app's fixed text and starts
    /// `receive_now` for a while; it notifies only if nothing arrives.
    Fixed,
    /// A transfer is announced. The shell builds the notification from these fields and never from the
    /// payload: with `fetch` it starts `receive_now` at once, with `tap` it waits for the user, and
    /// with `mine` and no `tap` the shell runs the send queue.
    Notice {
        /// The sender, by the name this device lists it with.
        from: String,
        /// How many files.
        count: i64,
        /// Their total size.
        bytes: i64,
        /// Fetch it now from the relay.
        fetch: bool,
        /// Two taps are needed.
        tap: bool,
        /// `from` is reachable now and one of this device's own sends to it waits: nothing comes.
        mine: bool,
        /// All the files are images. Not told of an own send.
        photos: bool,
    },
    /// The link of an invitation was opened. The notification is `invite.opened` with `name`, what
    /// the inviter typed; tapping it opens the app, which goes on with the pairing by `start`.
    Invitation {
        /// Replaces `{name}` in the text.
        name: String,
    },
}

impl From<core::PushShown> for PushShown {
    fn from(shown: core::PushShown) -> Self {
        match shown {
            core::PushShown::Fixed => PushShown::Fixed,
            core::PushShown::Notice {
                from,
                count,
                bytes,
                fetch,
                tap,
                mine,
                photos,
            } => PushShown::Notice {
                from,
                count: number(count),
                bytes: number(bytes),
                fetch,
                tap,
                mine,
                photos,
            },
            core::PushShown::Invitation { name } => PushShown::Invitation { name },
        }
    }
}
