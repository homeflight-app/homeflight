//! What happens with something that just arrived: gathers what [`hf_delivery::decide`] needs. The core
//! performs nothing; a shell does what the answer says.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::time::{Duration, Instant};

use hf_delivery::{Action, Content, Input, Origin, Surface, classify, decide};
use hf_note::check_link;
use hf_proto::control::ReceivePrefs;

use crate::api::Core;
use crate::history::Record;
use crate::state::{self, Device, State};

/// How much of a file is read to say what it is.
const HEAD: u64 = 512;

/// The window in which automatic actions are counted.
const MINUTE: Duration = Duration::from_mins(1);

/// When each sender's automatic actions of the last minute happened.
#[derive(Default)]
pub(crate) struct Automatic(HashMap<String, Vec<Instant>>);

/// What the shell may do with the received `record`, counting it when it acts by itself.
pub(crate) fn decide_for(core: &Core, state: &State, record: &Record) -> Action {
    let Some(device) = state.devices.iter().find(|d| d.identity == record.peer) else {
        return Action::Show;
    };
    let Some(content) = content(record) else {
        return Action::Show;
    };
    let origin = if device.is_own() {
        Origin::OwnDevice {
            age: age(device),
            recognised: false,
        }
    } else {
        Origin::Person
    };
    let settings = core.settings();
    let surface = &core.inner.options.surface;
    let (phone, focused, locked) = (surface.phone(), surface.focused(), surface.locked());
    let automatic = core.inner.automatic.lock();
    let mut automatic = automatic.unwrap_or_else(std::sync::PoisonError::into_inner);
    let recent = automatic.0.entry(record.peer.clone()).or_default();
    recent.retain(|at| at.elapsed() < MINUTE);
    let action = decide(&Input {
        origin,
        prefs: ReceivePrefs {
            open_links: settings.open_links,
            copy_texts: settings.copy_texts,
            open_files: settings.open_files,
            ..ReceivePrefs::default()
        },
        content,
        actions_last_minute: u8::try_from(recent.len()).unwrap_or(u8::MAX),
        locked,
        clipboard_without_focus: !phone || focused,
        surface: if phone {
            Surface::Mobile { in_front: focused }
        } else {
            Surface::Desktop
        },
    });
    if matches!(action, Action::Auto(_)) {
        recent.push(Instant::now());
    }
    action
}

/// What the shell may offer to do with the received `record`, and never does by itself.
pub(crate) fn offered(record: &Record) -> Action {
    content(record).map_or(Action::Show, |content| {
        decide(&Input {
            origin: Origin::Person,
            prefs: ReceivePrefs::default(),
            content,
            actions_last_minute: 0,
            locked: true,
            clipboard_without_focus: false,
            surface: Surface::Mobile { in_front: false },
        })
    })
}

/// How long the device has been paired; a pairing with no date is new, never old.
fn age(device: &Device) -> Duration {
    if device.paired == 0 {
        return Duration::ZERO;
    }
    Duration::from_secs(state::now().saturating_sub(device.paired))
}

/// The note, or the one file by its name and first bytes; `None` for anything else.
fn content(record: &Record) -> Option<Content> {
    if let Some(note) = &record.note {
        if let Some(url) = &note.link {
            return Some(Content::Link(check_link(url)));
        }
        let text = note.text.clone().filter(|t| !t.is_empty())?;
        return Some(Content::Text(text));
    }
    let [name] = record.names.as_slice() else {
        return None;
    };
    let file = File::open(record.path.as_ref()?.join(name)).ok()?;
    let mut head = Vec::new();
    file.take(HEAD).read_to_end(&mut head).ok()?;
    Some(Content::File(classify(name, &head)))
}
