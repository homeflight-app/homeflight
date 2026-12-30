//! `Transfer` and what it holds.

use std::collections::HashMap;
use std::path::PathBuf;

use hf_core::api as core;
use hf_delivery as delivery;

use super::number;

/// A send, or something received.
#[derive(uniffi::Record)]
pub struct Transfer {
    /// The transfer id, hex.
    pub id: String,
    /// Which way it goes.
    pub direction: Direction,
    /// The other side's destination id.
    pub peer: String,
    /// The other side's name.
    pub peer_name: String,
    /// The file names.
    pub names: Vec<String>,
    /// The size of all of them.
    pub bytes: i64,
    /// Where it is.
    pub state: SendState,
    /// The phrase of the state.
    pub phrase: Phrase,
    /// Unix seconds.
    pub updated: i64,
    /// Received: the label of the folder it landed in.
    pub folder: Option<String>,
    /// Received: the directory.
    pub path: Option<String>,
    /// The note, for one.
    pub note: Option<NoteView>,
    /// Received: what the shell may offer.
    pub action: Option<Action>,
    /// Sent: whether it can be retried.
    pub can_retry: bool,
    /// Sent: whether it can be cancelled, also one that failed for want of space and goes on by itself.
    pub can_cancel: bool,
}

impl From<core::Transfer> for Transfer {
    fn from(t: core::Transfer) -> Self {
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        Transfer {
            id: t.id,
            direction: t.direction.into(),
            peer: t.peer,
            peer_name: t.peer_name,
            names: t.names,
            bytes: number(t.bytes),
            state: t.state.into(),
            phrase: t.phrase.into(),
            updated: number(t.updated),
            folder: t.folder,
            path: t.path.map(text),
            note: t.note.map(Into::into),
            action: t.action.map(Into::into),
            can_retry: t.can_retry,
            can_cancel: t.can_cancel,
        }
    }
}

/// Which way a transfer goes.
#[derive(Debug, uniffi::Enum)]
pub enum Direction {
    /// From this device.
    Sent,
    /// To this device.
    Received,
}

impl From<core::Direction> for Direction {
    fn from(direction: core::Direction) -> Self {
        match direction {
            core::Direction::Sent => Direction::Sent,
            core::Direction::Received => Direction::Received,
        }
    }
}

/// A key of `i18n/*.json` and its values.
#[derive(uniffi::Record)]
pub struct Phrase {
    /// The key.
    pub key: String,
    /// Placeholder names and their values.
    pub params: HashMap<String, String>,
}

impl From<core::Phrase> for Phrase {
    fn from(phrase: core::Phrase) -> Self {
        Phrase {
            key: phrase.key,
            params: phrase.params.into_iter().collect(),
        }
    }
}

/// A link or a text that came as a note.
#[derive(uniffi::Record)]
pub struct NoteView {
    /// The host of a link.
    pub link_host: Option<String>,
    /// The text.
    pub text: Option<String>,
}

impl From<core::NoteView> for NoteView {
    fn from(note: core::NoteView) -> Self {
        NoteView {
            link_host: note.link_host,
            text: note.text,
        }
    }
}

/// Where a send is.
#[derive(uniffi::Enum)]
pub enum SendState {
    /// Sealing the files.
    Preparing,
    /// Sending.
    Sending {
        /// Delivered so far.
        percent: i32,
    },
    /// A device is holding it.
    HeldBy {
        /// Its name.
        guardian: String,
    },
    /// Waiting.
    Waiting {
        /// For what.
        reason: WaitReason,
    },
    /// The sender has to tap to deliver.
    NeedsYou,
    /// Some data arrived badly.
    Retrying,
    /// Delivered.
    Delivered {
        /// When.
        at: i64,
    },
    /// Declined by the recipient.
    Declined {
        /// When.
        at: i64,
    },
    /// Failed.
    Failed {
        /// Why.
        reason: FailReason,
        /// When.
        at: i64,
    },
    /// Expired.
    Expired {
        /// When.
        at: i64,
    },
    /// Cancelled by the sender.
    Cancelled {
        /// When.
        at: i64,
    },
}

impl From<delivery::SendState> for SendState {
    fn from(state: delivery::SendState) -> Self {
        use delivery::SendState as S;
        match state {
            S::Preparing => SendState::Preparing,
            S::Sending(percent) => SendState::Sending {
                percent: percent.into(),
            },
            S::HeldBy(guardian) => SendState::HeldBy { guardian },
            S::Waiting(reason) => SendState::Waiting {
                reason: reason.into(),
            },
            S::NeedsYou => SendState::NeedsYou,
            S::Retrying => SendState::Retrying,
            S::Delivered(at) => SendState::Delivered { at: number(at) },
            S::Declined(at) => SendState::Declined { at: number(at) },
            S::Failed(reason, at) => SendState::Failed {
                reason: reason.into(),
                at: number(at),
            },
            S::Expired(at) => SendState::Expired { at: number(at) },
            S::Cancelled(at) => SendState::Cancelled { at: number(at) },
        }
    }
}

/// Why a send is waiting.
#[derive(Debug, uniffi::Enum)]
pub enum WaitReason {
    /// The recipient has to tap the notification.
    Tap,
    /// The recipient's device has to turn on.
    DeviceOn,
    /// The recipient has to accept the first send.
    Accept,
    /// The recipient has to open the app.
    OpensApp,
    /// Today's quota is used up.
    QuotaToday {
        /// When it resets.
        resets: i64,
    },
    /// The acknowledgement has not come.
    Confirmation,
}

impl From<delivery::WaitReason> for WaitReason {
    fn from(reason: delivery::WaitReason) -> Self {
        use delivery::WaitReason as W;
        match reason {
            W::Tap => WaitReason::Tap,
            W::DeviceOn => WaitReason::DeviceOn,
            W::Accept => WaitReason::Accept,
            W::OpensApp => WaitReason::OpensApp,
            W::QuotaToday(resets) => WaitReason::QuotaToday {
                resets: number(resets),
            },
            W::Confirmation => WaitReason::Confirmation,
        }
    }
}

/// Why a send failed.
#[derive(Debug, uniffi::Enum)]
pub enum FailReason {
    /// Some data arrived damaged.
    Damaged,
    /// The recipient has no space.
    NoSpace,
    /// Any other reason.
    Other,
}

impl From<delivery::FailReason> for FailReason {
    fn from(reason: delivery::FailReason) -> Self {
        match reason {
            delivery::FailReason::Damaged => FailReason::Damaged,
            delivery::FailReason::NoSpace => FailReason::NoSpace,
            delivery::FailReason::Other => FailReason::Other,
        }
    }
}

/// What the receiver does with what arrived.
#[derive(Debug, uniffi::Enum)]
pub enum Action {
    /// Done without asking.
    Auto {
        /// What.
        act: Act,
    },
    /// Offered with one button.
    Button {
        /// What.
        act: Act,
    },
    /// Only shown.
    Show,
}

impl From<delivery::Action> for Action {
    fn from(action: delivery::Action) -> Self {
        match action {
            delivery::Action::Auto(act) => Action::Auto { act: act.into() },
            delivery::Action::Button(act) => Action::Button { act: act.into() },
            delivery::Action::Show => Action::Show,
        }
    }
}

/// One thing to do with what arrived.
#[derive(Debug, uniffi::Enum)]
pub enum Act {
    /// Open a link.
    OpenLink,
    /// Copy the text.
    Copy,
    /// Copy a one-time code.
    CopyCode,
    /// Open a file.
    OpenFile,
}

impl From<delivery::Act> for Act {
    fn from(act: delivery::Act) -> Self {
        match act {
            delivery::Act::OpenLink => Act::OpenLink,
            delivery::Act::Copy => Act::Copy,
            delivery::Act::CopyCode => Act::CopyCode,
            delivery::Act::OpenFile => Act::OpenFile,
        }
    }
}
