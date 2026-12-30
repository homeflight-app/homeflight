//! What happens when a note or a file arrives: one pure function, no clock, no I/O.

use std::time::Duration;

use hf_note::{Link, Scheme};
use hf_proto::control::ReceivePrefs;

use crate::kind::FileKind;

/// A one-time code is cleared from the clipboard after this long.
pub const CODE_CLEAR_AFTER: Duration = Duration::from_mins(1);

/// An own device must have been in the list this long before it can act alone, unless recognised.
pub const TRUST_AGE: Duration = Duration::from_hours(24);

/// Automatic actions allowed per minute and origin device; the next one needs a tap.
pub const MAX_AUTO_PER_MINUTE: u8 = 3;

/// What an action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Open a link in the browser.
    OpenLink,
    /// Copy the text to the clipboard.
    Copy,
    /// Copy a one-time code, cleared after [`CODE_CLEAR_AFTER`].
    CopyCode,
    /// Open a file with the system's default app or viewer.
    OpenFile,
}

/// What the receiver does with what arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Done without asking.
    Auto(Act),
    /// Shown as a notification with one button.
    Button(Act),
    /// Only shown, with no button.
    Show,
}

/// Who sent it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// One of my own devices in the signed list.
    OwnDevice {
        /// How long it has been in the list.
        age: Duration,
        /// Whether the user tapped "I recognise it".
        recognised: bool,
    },
    /// Another person.
    Person,
}

/// Where the app is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Desktop.
    Desktop,
    /// Mobile app.
    Mobile {
        /// Whether the app is in front.
        in_front: bool,
    },
}

/// What arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// A link note, already checked by `hf-note`.
    Link(Link),
    /// A text note.
    Text(String),
    /// A file.
    File(FileKind),
}

/// Everything [`decide`] needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// Who sent it.
    pub origin: Origin,
    /// The receiver's switches.
    pub prefs: ReceivePrefs,
    /// What arrived.
    pub content: Content,
    /// Automatic actions done from that origin in the last minute.
    pub actions_last_minute: u8,
    /// Whether the session is locked.
    pub locked: bool,
    /// Whether the clipboard can be written without focus.
    pub clipboard_without_focus: bool,
    /// Where the receiver is running.
    pub surface: Surface,
}

struct Choice {
    act: Act,
    auto_eligible: bool,
}

/// Decides whether what arrived acts alone, gets a button, or is only shown.
#[must_use]
pub fn decide(input: &Input) -> Action {
    let Some(choice) = choose(input) else {
        return Action::Show;
    };
    if choice.auto_eligible && auto_allowed(input) && switch_and_focus_ok(input, choice.act) {
        Action::Auto(choice.act)
    } else {
        Action::Button(choice.act)
    }
}

fn choose(input: &Input) -> Option<Choice> {
    match &input.content {
        Content::Link(link) => link_choice(link),
        Content::Text(text) => {
            let act = if is_code(text) {
                Act::CopyCode
            } else {
                Act::Copy
            };
            Some(Choice {
                act,
                auto_eligible: true,
            })
        }
        Content::File(kind) => file_choice(*kind, &input.prefs, input.surface),
    }
}

fn link_choice(link: &Link) -> Option<Choice> {
    match link.scheme {
        Scheme::Other => None,
        Scheme::Https if link.may_auto_open => Some(Choice {
            act: Act::OpenLink,
            auto_eligible: true,
        }),
        Scheme::Https | Scheme::Http => Some(Choice {
            act: Act::OpenLink,
            auto_eligible: false,
        }),
    }
}

fn file_choice(kind: FileKind, prefs: &ReceivePrefs, surface: Surface) -> Option<Choice> {
    match kind {
        FileKind::Dangerous | FileKind::Other => None,
        FileKind::Video
        | FileKind::Audio
        | FileKind::Pdf
        | FileKind::Calendar
        | FileKind::Contact => Some(Choice {
            act: Act::OpenFile,
            auto_eligible: false,
        }),
        FileKind::Image => Some(Choice {
            act: image_act(prefs, surface),
            auto_eligible: matches!(surface, Surface::Desktop),
        }),
    }
}

fn image_act(prefs: &ReceivePrefs, surface: Surface) -> Act {
    if prefs.open_files {
        Act::OpenFile
    } else if prefs.copy_texts && matches!(surface, Surface::Desktop) {
        Act::Copy
    } else {
        Act::OpenFile
    }
}

fn auto_allowed(input: &Input) -> bool {
    if input.locked || input.actions_last_minute >= MAX_AUTO_PER_MINUTE {
        return false;
    }
    if matches!(input.surface, Surface::Mobile { in_front: false }) {
        return false;
    }
    match input.origin {
        Origin::Person => false,
        Origin::OwnDevice { age, recognised } => recognised || age >= TRUST_AGE,
    }
}

fn switch_and_focus_ok(input: &Input, act: Act) -> bool {
    let enabled = match act {
        Act::OpenLink => input.prefs.open_links,
        Act::Copy | Act::CopyCode => input.prefs.copy_texts,
        Act::OpenFile => input.prefs.open_files,
    };
    let needs_clipboard = matches!(act, Act::Copy | Act::CopyCode);
    enabled && (!needs_clipboard || input.clipboard_without_focus)
}

fn is_code(text: &str) -> bool {
    (4..=8).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}
