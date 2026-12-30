//! `<home>/held/<transfer>/`: a [`Spool`] with the plain head and the chunks, and beside it the hold
//! instructions, sealed with the vault because they hold the target's send token.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use hf_proto::common::{Id16, PublicKey};
use hf_proto::holder::HoldInstructions;
use zeroize::Zeroizing;

use super::{LONGEST, NO_SPACE, REFUSED};
use crate::api::Core;
use crate::error::Error;
use crate::fsx::{private_options, sync_dir};
use crate::outgoing::{HELD_DIR, Spool};
use crate::state;
use crate::vault;

const INSTRUCTIONS: &str = "instructions.sealed";

/// Marks the hold of a person, also once nothing else says so.
const PERSON: &str = "person";

/// How long a person's hold that is not all there may stay with nothing new.
const IDLE: u64 = 24 * 3600;

/// How long a hold is kept after every object was pushed, to answer a `chunk-retry`.
const AFTER_PUSH: u64 = 24 * 3600;

fn root(core: &Core) -> PathBuf {
    core.inner.options.home.join(HELD_DIR)
}

/// The hold of `transfer`, when it is stored and reads.
pub(super) fn load(core: &Core, transfer: Id16) -> Option<(HoldInstructions, Spool)> {
    let root = root(core);
    let sealed = fs::read(root.join(hex::encode(transfer)).join(INSTRUCTIONS)).ok()?;
    let plain = vault::open(core.inner.options.vault.as_ref(), &sealed).ok()?;
    let instructions = HoldInstructions::decode(&Zeroizing::new(plain)).ok()?;
    let spool = Spool::open_in(&root, transfer).ok()?;
    Some((instructions, spool))
}

/// Whether `dir` may be a hold: only the sure lack of its instructions says it is not.
fn kept(dir: &Path) -> bool {
    let found = fs::metadata(dir.join(INSTRUCTIONS));
    !matches!(found, Err(error) if error.kind() == ErrorKind::NotFound)
}

/// Whether there is a hold of `transfer`, even one that does not open now.
pub(super) fn has(core: &Core, transfer: Id16) -> bool {
    kept(&root(core).join(hex::encode(transfer)))
}

/// The hold of `transfer` when all of it is on disk, to stay after a power cut.
pub(super) fn whole(core: &Core, transfer: Id16) -> Option<(HoldInstructions, Spool)> {
    let (hold, spool) = load(core, transfer)?;
    let root = root(core);
    let whole = spool.len() as u64 + 1 == hold.objects
        && sync_dir(&root.join(hex::encode(transfer))).is_ok()
        && sync_dir(&root).is_ok();
    whole.then_some((hold, spool))
}

/// What became of an object that may belong to a hold.
pub(super) enum Added {
    /// There is no hold of its transfer.
    NoHold,
    /// The hold has it, or has no use for it.
    Kept,
    /// The hold cannot be completed and is deleted: its signer is to be told this `decline` reason.
    Dropped(PublicKey, u64),
}

/// Adds object `n` to the hold of `transfer` when it is new. A hold that cannot take it is dropped, so
/// that its sender does not count on it.
pub(super) fn add(core: &Core, transfer: Id16, n: u64, bytes: &[u8]) -> Added {
    let Some((instructions, mut spool)) = load(core, transfer) else {
        // One that does not open now still takes its objects from the other transfers. Its signer is
        // inside what does not open, so nobody can be told.
        return if has(core, transfer) {
            Added::Kept
        } else {
            Added::NoHold
        };
    };
    if n >= instructions.objects || spool.has(n) {
        return Added::Kept;
    }
    let total = u64::try_from(bytes.len())
        .ok()
        .and_then(|len| spool.bytes().checked_add(len));
    let reason = if total.is_none_or(|total| total > instructions.total_bytes) {
        REFUSED
    } else if spool.add(n, bytes).is_err() {
        NO_SPACE
    } else {
        return Added::Kept;
    };
    // What cannot be removed now goes when its time passes.
    let _ = spool.remove();
    Added::Dropped(instructions.sender, reason)
}

/// Stores a new hold; nothing is left of one that cannot be written.
pub(super) fn keep(
    core: &Core,
    instructions: &HoldInstructions,
    head: Vec<u8>,
    person: bool,
    now: u64,
) -> Result<(), Error> {
    let dir = root(core).join(hex::encode(instructions.transfer_id));
    // What a cut left half made.
    let _ = fs::remove_dir_all(&dir);
    let written = write(core, instructions, head, person, now);
    if written.is_err() {
        let _ = fs::remove_dir_all(&dir);
    }
    written
}

fn write(
    core: &Core,
    instructions: &HoldInstructions,
    head: Vec<u8>,
    person: bool,
    now: u64,
) -> Result<(), Error> {
    let root = root(core);
    let target = hex::encode(instructions.target.unverified().identity);
    let mut spool = Spool::create_in(
        &root,
        instructions.transfer_id,
        "",
        instructions.total_bytes,
        &target,
        now,
        instructions.hold_until,
    )?;
    let plain = Zeroizing::new(instructions.encode());
    let sealed = vault::seal(core.inner.options.vault.as_ref(), &plain)?;
    let dir = root.join(hex::encode(instructions.transfer_id));
    let mut file = private_options()
        .write(true)
        .create_new(true)
        .open(dir.join(INSTRUCTIONS))?;
    file.write_all(&sealed)?;
    file.sync_all()?;
    if person {
        private_options()
            .write(true)
            .create_new(true)
            .open(dir.join(PERSON))?;
    }
    spool.set_head(head)
}

/// The names under `held/` and the transfer each is named after.
pub(super) fn entries(core: &Core) -> Vec<(PathBuf, Option<Id16>)> {
    let Ok(dir) = fs::read_dir(root(core)) else {
        return Vec::new();
    };
    dir.flatten()
        .map(|entry| {
            let id = hex::decode(entry.file_name().as_encoded_bytes()).ok();
            (entry.path(), id.and_then(|id| id.try_into().ok()))
        })
        .collect()
}

/// The bytes all holds promised, and how many of them are not on disk yet.
pub(super) fn reserved(core: &Core) -> (u64, u64) {
    let holds = entries(core)
        .into_iter()
        .filter_map(|(_, id)| load(core, id?));
    holds.fold((0, 0), |(held, pending): (u64, u64), (hold, spool)| {
        let missing = hold.total_bytes.saturating_sub(spool.bytes());
        (
            held.saturating_add(hold.total_bytes),
            pending.saturating_add(missing),
        )
    })
}

/// Whether the hold in `dir` is a person's.
pub(super) fn for_person(dir: &Path) -> bool {
    dir.join(PERSON).exists()
}

/// Each hold of a person: its signer and what it promised.
pub(super) fn of_people(core: &Core) -> Vec<(PublicKey, u64)> {
    let holds = entries(core).into_iter();
    let theirs = holds.filter(|(path, _)| for_person(path));
    theirs
        .filter_map(|(_, id)| load(core, id?))
        .map(|(hold, _)| (hold.sender, hold.total_bytes))
        .collect()
}

/// The bytes the holds of the own devices under the home `dir` promised, read without opening their instructions.
pub(super) fn promised(dir: &Path) -> u64 {
    let root = dir.join(HELD_DIR);
    let Ok(holds) = fs::read_dir(&root) else {
        return 0;
    };
    holds
        .flatten()
        .filter(|entry| !for_person(&entry.path()))
        .filter_map(|entry| {
            let id = hex::decode(entry.file_name().as_encoded_bytes()).ok()?;
            Spool::open_in(&root, id.try_into().ok()?).ok()
        })
        .fold(0, |sum, spool| sum.saturating_add(spool.size()))
}

/// Whether the time of a hold passed: its `hold_until`, or a day since all of it was pushed.
pub(super) fn due(hold: &HoldInstructions, spool: &Spool, now: u64) -> bool {
    let pushed = spool.pushed_at();
    hold.hold_until <= now || pushed.is_some_and(|at| now >= at.saturating_add(AFTER_PUSH))
}

/// Whether a person's hold that last changed at `changed` has waited too long for the rest of it.
fn abandoned(complete: bool, changed: u64, now: u64) -> bool {
    !complete && now >= changed.saturating_add(IDLE)
}

/// [`abandoned`], of the hold in `dir`.
fn idle(dir: &Path, hold: &HoldInstructions, spool: &Spool, now: u64) -> bool {
    let changed = fs::metadata(dir.join("record.json")).and_then(|meta| meta.modified());
    let changed = changed
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let complete = spool.len() as u64 + 1 == hold.objects;
    for_person(dir) && changed.is_some_and(|at| abandoned(complete, at.as_secs(), now))
}

/// Whether the hold in `dir`, which does not open, has not changed for longer than any hold lasts.
fn stale(dir: &Path, now: u64) -> bool {
    let changed = fs::metadata(dir).and_then(|meta| meta.modified());
    let changed = changed
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    changed.is_some_and(|at| now > at.saturating_add(Duration::from_secs(LONGEST)).as_secs())
}

/// Deletes every hold whose time passed and what is surely not a hold. One that does not open, for a
/// vault or a disk that does not answer, stays until it is stale.
pub(crate) fn expire(core: &Core) {
    let now = state::now();
    for (path, id) in entries(core) {
        let gone = match id.filter(|_| kept(&path)) {
            None => true,
            Some(id) => match load(core, id) {
                Some((hold, spool)) => due(&hold, &spool, now) || idle(&path, &hold, &spool, now),
                None => stale(&path, now),
            },
        };
        if gone {
            let _ = fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs::File;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::api::{Event, EventSink, Options, Platform};
    use crate::vault::{FileVault, KeyVault};

    /// A vault that can stop answering.
    struct Switch(FileVault, AtomicBool);

    impl KeyVault for Switch {
        fn master_key(&self) -> Result<[u8; 32], Error> {
            if self.1.load(Ordering::SeqCst) {
                return Err(Error::Usage("the keyring is locked".into()));
            }
            self.0.master_key()
        }
    }

    struct Quiet;

    impl EventSink for Quiet {
        fn on_event(&self, _: Event) {}
    }

    #[test]
    fn an_incomplete_person_hold_expires() {
        assert!(!abandoned(false, 100, 99 + IDLE));
        assert!(abandoned(false, 100, 100 + IDLE));
        assert!(!abandoned(true, 100, 100 + 7 * IDLE));
    }

    #[test]
    fn a_vault_that_does_not_answer_deletes_no_hold() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = FileVault::new(tmp.path().join("master.key"));
        let vault = Arc::new(Switch(file, AtomicBool::new(false)));
        let core = Core::open(Options {
            home: tmp.path().to_owned(),
            platform: Platform::Linux,
            vault: vault.clone(),
            events: Arc::new(Quiet),
            inbox: tmp.path().join("inbox"),
            surface: Arc::new(crate::api::NoSurface),
        })
        .unwrap();
        let dir = |name: &str| root(&core).join(name);
        let held = dir(&hex::encode([1; 16]));
        let empty = dir(&hex::encode([2; 16]));
        for made in [&held, &empty, &dir("junk")] {
            fs::create_dir_all(made).unwrap();
        }
        let sealed = vault::seal(vault.as_ref(), b"instructions").unwrap();
        fs::write(held.join(INSTRUCTIONS), sealed).unwrap();
        vault.1.store(true, Ordering::SeqCst);
        expire(&core);
        assert!(held.exists(), "deleted while the vault did not answer");
        // What has no instructions is not a hold, whatever the vault says.
        assert!(!empty.exists() && !dir("junk").exists());
        assert!(has(&core, [1; 16]) && matches!(add(&core, [1; 16], 1, b"chunk"), Added::Kept));
        // Nor is it kept for ever.
        let old = SystemTime::now() - Duration::from_hours(8 * 24);
        let mut folder = File::options();
        folder.read(true);
        // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and changes its time with write access.
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(folder.write(true), 0x0200_0000);
        folder.open(&held).unwrap().set_modified(old).unwrap();
        expire(&core);
        assert!(!held.exists());
    }
}
