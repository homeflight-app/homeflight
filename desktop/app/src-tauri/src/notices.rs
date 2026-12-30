//! The system's notices, made here from the engine's own events, so
//! that they are the same with a window, a hidden one or none.

pub mod link;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod mac;
pub mod system;
#[cfg(windows)]
pub mod toast;

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use hf_core::api::{
    Core, Destination, DestinationKind, Direction, Event, NoteView, PairingStep, Transfer,
};
use hf_delivery::{FailReason, SendState, WaitReason};
use serde_json::Value;

use crate::inbox::Inbox;
use crate::texts::{size, t, tn};

/// One notice for what happens within this time.
const BURST: Duration = Duration::from_secs(2);

/// The endings of photos and videos: the page's rows read the same table.
const KINDS: &str = include_str!("../../src/lib/kinds.json");

/// What a notice is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// Something arrived.
    Arrival,
    /// A person's first send waits for a yes.
    Ask,
    /// A send ended badly.
    Failure,
    /// Anything else.
    Other,
}

/// What the system shows. A locked screen may show the title: who and what kind, nothing more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The first line.
    pub title: String,
    /// The rest; may be empty.
    pub body: String,
    /// What it is about.
    pub about: About,
    /// A person's first send: a click on it asks again about those put off.
    pub first_send: bool,
}

impl Notice {
    /// A notice.
    #[must_use]
    pub fn new(about: About, title: String, body: String) -> Self {
        let first_send = about == About::Ask;
        Notice {
            title,
            body,
            about,
            first_send,
        }
    }

    /// Whether it makes a sound: what the user is waiting for.
    fn sounds(&self) -> bool {
        matches!(self.about, About::Arrival | About::Ask)
    }
}

/// The world outside the rules: the engine's list, the system and the window.
pub trait Outside {
    /// Where files can go; `None` when the engine does not say.
    fn destinations(&self) -> Option<Vec<Destination>>;
    /// Where what arrives lands; `None` for the usual folder.
    fn inbox(&self) -> Option<Inbox> {
        None
    }
    /// The name typed for the invitation by link `id`, which is no longer listed once it is opened.
    fn invited(&self, id: &str) -> Option<String>;
    /// Shows a notice.
    fn show(&self, notice: &Notice);
    /// Keeps that the device `name` joined, for Home.
    fn joined(&self, name: &str);
}

/// Decides what is said of each event, once.
#[derive(Default)]
pub struct Notices(Mutex<Memory>);

#[derive(Default)]
struct Memory {
    /// When the last notice was shown, and the titles of its burst.
    last: Option<Instant>,
    titles: Vec<String>,
    /// What was received and said, by transfer.
    said: HashSet<String>,
    /// The first sends asked about.
    asked: HashSet<String>,
    /// The sends that waited at some moment.
    waited: HashSet<String>,
    /// My devices, by identity.
    mine: HashSet<String>,
    /// The pairings of this computer whose device has not appeared yet.
    pairing: HashSet<String>,
}

impl Notices {
    /// Takes what the engine lists before it starts as already said: only what changes from then on
    /// is told, which includes what arrives or ends because it was off.
    pub fn remember(&self, core: &Core) {
        let mut memory = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        memory.mine = identities(core.destinations()).into_keys().collect();
        for transfer in core.transfers() {
            let known = match (transfer.direction, &transfer.state) {
                (Direction::Received, SendState::Waiting(WaitReason::Accept)) => &mut memory.asked,
                (Direction::Received, _) => &mut memory.said,
                (_, SendState::HeldBy(_) | SendState::Waiting(_)) => &mut memory.waited,
                _ => continue,
            };
            known.insert(transfer.id);
        }
    }

    /// Hears `event` at `now` and shows what there is to say.
    pub fn hear(&self, event: &Event, now: Instant, outside: &impl Outside) {
        let mut memory = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = match event {
            Event::Transfer(t) if t.direction == Direction::Received => memory.received(t, outside),
            Event::Transfer(t) => memory.sent(t, outside),
            Event::Destinations => memory.devices(outside),
            Event::Pairing { id, step } => {
                memory.pairing_step(id, step);
                opened(id, step, outside)
            }
            _ => None,
        };
        let found = found.filter(|notice| memory.passes(notice, now));
        drop(memory);
        if let Some(notice) = found {
            outside.show(&notice);
        }
    }

    /// Shows a notice that comes from no event, under the same rule of one for each burst.
    pub fn say(&self, notice: &Notice, now: Instant, outside: &impl Outside) {
        let mut memory = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let passes = memory.passes(notice, now);
        drop(memory);
        if passes {
            outside.show(notice);
        }
    }
}

impl Memory {
    /// Whether `notice` is shown: the first of a burst is, and later ones only when the user must
    /// know and the same was not said in it.
    fn passes(&mut self, notice: &Notice, now: Instant) -> bool {
        let burst = |last| now.saturating_duration_since(last) < BURST;
        if self.last.is_some_and(burst) {
            let must = matches!(notice.about, About::Ask | About::Failure);
            if !must || self.titles.contains(&notice.title) {
                return false;
            }
        } else {
            self.titles.clear();
        }
        self.last = Some(now);
        self.titles.push(notice.title.clone());
        true
    }

    fn received(&mut self, transfer: &Transfer, outside: &impl Outside) -> Option<Notice> {
        match transfer.state {
            // Said once; what arrives after "Accept" is said again, as anything received.
            SendState::Waiting(WaitReason::Accept) => {
                let first = self.asked.insert(transfer.id.clone());
                let title = || asks(&named(transfer, outside));
                return first.then(|| Notice::new(About::Ask, title(), String::new()));
            }
            // It will never arrive.
            SendState::Declined(_) | SendState::Expired(_) | SendState::Cancelled(_) => {
                return None;
            }
            _ => {}
        }
        let first = self.said.insert(transfer.id.clone());
        first.then(|| arrived(&named(transfer, outside), outside.inbox().as_ref()))
    }

    fn sent(&mut self, transfer: &Transfer, outside: &impl Outside) -> Option<Notice> {
        let key = match transfer.state {
            SendState::HeldBy(_) | SendState::Waiting(_) => {
                self.waited.insert(transfer.id.clone());
                return None;
            }
            SendState::Delivered(_) => {
                let title = || {
                    let peer = named(transfer, outside).peer_name;
                    t("received.delivered", &[("name", &peer)])
                };
                let waited = self.waited.remove(&transfer.id);
                return waited.then(|| Notice::new(About::Other, title(), String::new()));
            }
            SendState::Expired(_) => "fail.expired",
            SendState::Declined(_) => "fail.declined",
            SendState::Failed(FailReason::NoSpace, _) => "fail.space",
            SendState::Failed(FailReason::Damaged, _) => "fail.damaged",
            SendState::Failed(FailReason::Other, _) => "fail.other",
            _ => return None,
        };
        let peer = named(transfer, outside).peer_name;
        let name = [("name", peer.as_str())];
        Some(Notice::new(About::Failure, t(key, &name), String::new()))
    }

    /// A device of mine that is new and was not paired from here.
    fn devices(&mut self, outside: &impl Outside) -> Option<Notice> {
        let found = identities(outside.destinations()?);
        let mut notice = None;
        for (identity, name) in &found {
            if self.mine.contains(identity) {
                continue;
            }
            if let Some(id) = self.pairing.iter().next().cloned() {
                self.pairing.remove(&id);
                continue;
            }
            outside.joined(name);
            let title = t("notice.new_device", &[("name", name)]);
            let body = t("notice.new_device_text", &[]);
            notice.get_or_insert(Notice::new(About::Other, title, body));
        }
        self.mine = found.into_keys().collect();
        notice
    }

    fn pairing_step(&mut self, id: &str, step: &PairingStep) {
        match step {
            // A person is no device of mine: it would hide the next one that joins.
            PairingStep::Emojis { person: false, .. } => {
                self.pairing.insert(id.to_owned());
            }
            // The list was told before: one still here was of a device I had already.
            PairingStep::Paired { .. } | PairingStep::Failed(_) => {
                self.pairing.remove(id);
            }
            _ => {}
        }
    }
}

/// An invitation by link whose pictures are up was opened: the one who sent it may be elsewhere.
fn opened(id: &str, step: &PairingStep, outside: &impl Outside) -> Option<Notice> {
    let PairingStep::Emojis { person: true, .. } = step else {
        return None;
    };
    let name = outside.invited(id)?;
    let title = t("invite.opened_desktop", &[("name", &name)]);
    let mut notice = Notice::new(About::Ask, title, String::new());
    // Its pictures are up: nothing that was put off comes back with it.
    notice.first_send = false;
    Some(notice)
}

/// My devices: the name of each by its identity.
fn identities(all: Vec<Destination>) -> BTreeMap<String, String> {
    let mine = all
        .into_iter()
        .filter(|d| d.kind != DestinationKind::Person);
    mine.map(|d| {
        (
            d.id.split('/').next().unwrap_or_default().to_owned(),
            d.name,
        )
    })
    .collect()
}

/// The transfer with the name the user knows its other side by: theirs, when they changed it.
fn named(transfer: &Transfer, outside: &impl Outside) -> Transfer {
    let mut named = transfer.clone();
    let all = outside.destinations().unwrap_or_default();
    if let Some(peer) = all.into_iter().find(|d| d.id == transfer.peer) {
        named.peer_name = peer.name;
    }
    named
}

fn asks(transfer: &Transfer) -> String {
    let name = ("name", transfer.peer_name.as_str());
    // A waiting note says neither its kind nor a name.
    if transfer.names.is_empty() {
        return t("first.ask_note", &[name]);
    }
    let size = size(transfer.bytes);
    counted("first.ask_", &transfer.names, &[name, ("size", &size)])
}

fn arrived(transfer: &Transfer, inbox: Option<&Inbox>) -> Notice {
    let name = [("name", transfer.peer_name.as_str())];
    let (title, body) = match &transfer.note {
        Some(NoteView { text: Some(_), .. }) => (t("received.text", &name), String::new()),
        Some(note) => {
            let host = note.link_host.clone().unwrap_or_default();
            (t("push.sent_link", &name), host)
        }
        None => {
            let place = match &transfer.folder {
                Some(folder) => t("row.in", &[("folder", folder)]),
                None => match inbox {
                    Some(inbox) => inbox.place(transfer.path.as_deref()),
                    None => downloads(transfer.path.as_deref()),
                },
            };
            let body = match transfer.names.as_slice() {
                [only] => format!("{only}\n{place}"),
                _ => place,
            };
            (counted("push.sent_", &transfer.names, &name), body)
        }
    };
    Notice::new(About::Arrival, title, body)
}

/// Where something lands that has no folder, as the page's `rows.ts` says it: what a person sends
/// goes to their own directory of the inbox.
fn downloads(path: Option<&Path>) -> String {
    let inbox = t("row.in_downloads", &[]);
    let in_inbox = |p: &&Path| {
        p.parent()
            .and_then(Path::file_name)
            .is_some_and(|d| d == "Homeflight")
    };
    match path.filter(in_inbox).and_then(Path::file_name) {
        Some(own) => format!("{inbox} › {}", own.to_string_lossy()),
        None => inbox,
    }
}

/// What the names are, as `kindOf` of the page's `rows.ts`: `media` is photos and videos together.
#[must_use]
pub fn kind_of(names: &[String]) -> &'static str {
    let table: Value = serde_json::from_str(KINDS).unwrap_or_default();
    let is = |name: &String, kind: &str| {
        let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let known = table[kind].as_array().into_iter().flatten();
        ending.is_some_and(|e| known.into_iter().any(|k| k == e.as_str()))
    };
    let photos = names.iter().filter(|n| is(n, "photos")).count();
    let videos = names.iter().filter(|n| is(n, "videos")).count();
    if names.is_empty() || photos + videos < names.len() {
        "files"
    } else if videos == 0 {
        "photos"
    } else if photos == 0 {
        "videos"
    } else {
        "media"
    }
}

/// The text of `key` followed by the kind of `names`, with their count; `media` are always several.
fn counted(key: &str, names: &[String], params: &[(&str, &str)]) -> String {
    let kind = kind_of(names);
    let key = format!("{key}{kind}");
    if kind != "media" {
        return tn(&key, names.len(), params);
    }
    let count = names.len().to_string();
    let mut all = vec![("count", count.as_str())];
    all.extend_from_slice(params);
    t(&key, &all)
}
