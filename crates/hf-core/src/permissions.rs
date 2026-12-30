//! What a paired device may do here (wire.md §3.5 rule 2, §4.6 step 8): [`allow`] is the only place that
//! decides it. An own device may do what its envelope asks; of a person, everything not listed here is
//! dropped.

use std::path::{Path, PathBuf};

use hf_proto::common::{Id16, PublicKey};
use hf_proto::control::Control;
use hf_proto::envelope::manifest::{KIND_CONTROL, KIND_FILES, KIND_NOTE};

use crate::api::Folder;
use crate::partial::{sanitise, visible};
use crate::state::{Device, State};

/// The control types a person may always send: the answers, `card-update`, `revoked`, `guardians` and
/// `token-rotate`.
const ALWAYS: [u64; 11] = [1, 2, 3, 4, 5, 6, 7, 10, 16, 19, 21];

/// Of those, the ones a person who removed this device may still send: the answers, and `revoked` again.
const ONCE_ENDED: [u64; 8] = [1, 2, 3, 4, 5, 6, 10, 16];

/// `wake-tokens` and `wake-notice`: of a person only once accepted.
const ONCE_ACCEPTED: [u64; 2] = [8, 13];

/// What happens with what a paired device sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict<'a> {
    /// It goes on; files are written in this directory.
    Accept(&'a Path),
    /// A person's first send: it waits for the user's answer.
    AskFirst,
    /// Nothing is written, and the sender is told: what they were given is no longer there.
    Refuse,
    /// Nothing happens.
    Drop,
}

/// Where files may land.
pub(crate) struct Places<'a> {
    pub(crate) inbox: &'a Path,
    /// The sender's own directory in the inbox.
    pub(crate) own: &'a Path,
    pub(crate) folders: &'a [Folder],
}

/// A person this device is paired with, as receiving needs it.
pub struct Person {
    pub(crate) identity: PublicKey,
    pub(crate) device: Device,
    /// Their directory in the inbox.
    pub(crate) dir: PathBuf,
    /// Those before it, where something may be half way.
    pub(crate) old: Vec<PathBuf>,
}

/// The paired people.
pub(crate) fn people(state: &State, inbox: &Path) -> Vec<Person> {
    let people = state.devices.iter().filter(|d| !d.is_own());
    people
        .filter_map(|device| {
            Some(Person {
                identity: hex::decode(&device.identity).ok()?.try_into().ok()?,
                dir: inbox.join(inbox_dir(device)),
                old: device
                    .old_inbox_dirs
                    .iter()
                    .map(|d| inbox.join(d))
                    .collect(),
                device: device.clone(),
            })
        })
        .collect()
}

/// The name of a person's directory in the inbox: the one kept, so that a new card moves nothing. 0.1.0 made some
/// with what [`visible`] takes out now.
fn inbox_dir(device: &Device) -> String {
    let kept = Some(device.inbox_dir.as_str());
    let kept = kept.filter(|d| sanitise(d).is_some_and(|safe| safe == visible(d)));
    kept.map_or_else(
        || dir_name(&device.name, &device.identity, &[]),
        str::to_owned,
    )
}

/// Gives each person the user has called something the directory of that name, for what arrives from now on;
/// whether any changed. Nothing on the disk is renamed or moved.
pub(crate) fn follow_labels(state: &mut State) -> bool {
    let mut changed = false;
    for at in 0..state.devices.len() {
        let device = &state.devices[at];
        if device.is_own() || device.label.is_empty() {
            continue;
        }
        let named = |taken: &[&str]| dir_name(&device.label, &device.identity, taken);
        let (alone, before) = (named(&[]), inbox_dir(device));
        // Theirs already, also when another has the name alone.
        if [&alone, &named(&[&alone])].contains(&&visible(&before)) {
            continue;
        }
        let dir = named(&dirs_of_others(state, &device.identity));
        let device = &mut state.devices[at];
        device.old_inbox_dirs.retain(|d| *d != dir && *d != before);
        device.old_inbox_dirs.push(before);
        device.inbox_dir = dir;
        changed = true;
    }
    changed
}

/// The directories that are or were of people other than `identity`.
pub(crate) fn dirs_of_others<'a>(state: &'a State, identity: &str) -> Vec<&'a str> {
    let others = state.devices.iter().filter(|d| d.identity != identity);
    others
        .flat_map(|d| std::iter::once(&d.inbox_dir).chain(&d.old_inbox_dirs))
        .map(String::as_str)
        .collect()
}

/// The directory for a person called `name` that none of `taken` has.
pub(crate) fn dir_name(name: &str, identity: &str, taken: &[&str]) -> String {
    let tag = identity.get(..8).unwrap_or(identity);
    let name = sanitise(name).unwrap_or_else(|| format!("person-{tag}"));
    if taken
        .iter()
        .any(|t| t.to_lowercase() == name.to_lowercase())
    {
        return sanitise(&format!("{tag} {name}")).unwrap_or_else(|| format!("person-{tag}"));
    }
    name
}

/// The type number of a control (§7.2).
pub(crate) fn type_of(control: &Control) -> u64 {
    match control {
        Control::Ack(_) => 1,
        Control::Decline(_) => 2,
        Control::ResendRequest(_) => 3,
        Control::ChunkRetry(_) => 4,
        Control::Cancel(_) => 5,
        Control::Unsupported(_) => 6,
        Control::CardUpdate(_) => 7,
        Control::WakeTokens(_) => 8,
        Control::Revoked(_) => 10,
        Control::WakeNotice(_) => 13,
        Control::PushRegistration(_) => 14,
        Control::RelationSync(_) => 15,
        Control::Error(_) => 16,
        Control::Guardians(_) => 19,
        Control::TokenRotate(_) => 21,
        Control::ReceivePrefs(_) => 23,
        Control::Folders(_) => 24,
        Control::Unknown { ty, .. } => *ty,
    }
}

/// What `sender` may do with an envelope of `kind`: `folder_id` is the one its manifest names and
/// `control` the type of a kind-2 envelope.
pub(crate) fn allow<'a>(
    sender: &Device,
    kind: u64,
    folder_id: Option<Id16>,
    control: Option<u64>,
    places: &Places<'a>,
) -> Verdict<'a> {
    let folder = |id: Id16| {
        let id = hex::encode(id);
        let found = places.folders.iter().find(|f| f.id == id);
        found.map(|f| f.path.as_path()).filter(|path| path.is_dir())
    };
    let listed = |id: Id16| places.folders.iter().any(|f| f.id == hex::encode(id));
    if sender.is_own() {
        // It removed this device.
        if sender.ended_by_peer {
            return Verdict::Drop;
        }
        return Verdict::Accept(folder_id.and_then(folder).unwrap_or(places.inbox));
    }
    // One who paired again, but whose new pair is not in its place yet, is not gone.
    if sender.ended_by_peer && sender.next.is_none() {
        let answer = kind == KIND_CONTROL && control.is_some_and(|ty| ONCE_ENDED.contains(&ty));
        return if answer {
            Verdict::Accept(places.inbox)
        } else {
            Verdict::Drop
        };
    }
    let dir = match (kind, control) {
        (KIND_CONTROL, Some(ty)) => {
            let may = ALWAYS.contains(&ty) || (sender.accepted && ONCE_ACCEPTED.contains(&ty));
            return if may {
                Verdict::Accept(places.inbox)
            } else {
                Verdict::Drop
            };
        }
        // What the manifest asks for does not count: the grant does.
        (KIND_FILES, None) => match sender.grant.as_ref().and_then(|g| g.folder) {
            // One whose directory is away gives way to their own, as the inbox does; one the user took
            // away does not.
            Some(granted) if !listed(granted) => return Verdict::Refuse,
            Some(granted) => folder(granted).or(Some(places.own)),
            None => Some(places.own),
        },
        (KIND_NOTE, None) => Some(places.inbox),
        _ => None,
    };
    match dir {
        None => Verdict::Drop,
        Some(_) if !sender.accepted => Verdict::AskFirst,
        Some(dir) => Verdict::Accept(dir),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
