//! What a new transfer is declined for before anything of it is written: its names, the free space or a
//! folder where no file can be given its name.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use hf_crypto::envelope::Opener;
use hf_proto::common::Id16;

use crate::control::Reply;
use crate::fsx::{create_private_dir_all, link_no_replace, may_write, private_options};
use crate::partial::{PARTIAL_DIR, sanitise};
use crate::replies::Answer;
use crate::transfers::{Context, Outcome, Transfers};

/// What must stay free beyond the transfer itself.
pub(crate) const MARGIN: u64 = 64 * 1024 * 1024;

/// The `decline` reason "blocked", for a name that cannot be written or a folder taken away.
pub(super) const BLOCKED: u64 = 2;

/// The `decline` reason "no space".
pub(super) const NO_SPACE: u64 = 3;

/// The bytes free for this user on the file system that holds `dir`, or will hold it; no limit when the
/// system does not say.
pub(crate) fn free(dir: &Path) -> u64 {
    crate::fsx::free_space(dir).unwrap_or(u64::MAX)
}

/// Whether something has come since this process began, so that the system has asked the user for the folder.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether looking into the folder for what arrives no longer makes the system ask the user for it: macOS
/// does the first time, and that is when something comes.
#[must_use]
pub fn asked() -> bool {
    ASKED.load(Ordering::SeqCst)
}

/// What the system says of a folder it lets nobody, or not this app, write in.
const CLOSED: [ErrorKind; 2] = [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem];

fn closes<T>(done: &std::io::Result<T>) -> bool {
    matches!(done, Err(e) if CLOSED.contains(&e.kind()))
}

/// Whether the system does not let this app see `dir`, or the folder where it is to be made, or make files
/// there or in the one of what is half here, also as its disk is read-only. Nothing is written to know it.
#[must_use]
pub fn refused(dir: &Path) -> bool {
    let look = |dir: &Path, files| std::fs::read_dir(dir).and_then(|_| may_write(dir, files));
    // A folder above it is only to take a folder: the root of a Windows disk takes no files of a user.
    let mut looks = dir.ancestors().enumerate().map(|(n, at)| look(at, n == 0));
    let there = looks.find(|look| !matches!(look, Err(e) if e.kind() == ErrorKind::NotFound));
    there.is_some_and(|look| closes(&look)) || closes(&look(&dir.join(PARTIAL_DIR), true))
}

/// Whether a file received in `dir` could be given its name there, tried with an empty one: the end of a
/// big transfer is late to find out. Any other error is met again when the transfer begins, also that of a
/// folder the system does not let the app write in or of a disk that is read-only: it may be allowed later,
/// so its sender keeps it.
fn takes_names(dir: &Path, tid: Id16) -> bool {
    ASKED.store(true, Ordering::SeqCst);
    if refused(dir) {
        return true;
    }
    let staging = dir.join(PARTIAL_DIR);
    // Of the transfer by their names, so what a crash leaves goes with it.
    let [from, to] = ["probe", "probed"].map(|n| format!("{}-{n}.partial", hex::encode(tid)));
    let (from, to) = (staging.join(from), staging.join(to));
    let made = create_private_dir_all(&staging)
        .and_then(|()| private_options().write(true).create(true).open(&from));
    let takes = match made.map(drop) {
        Ok(()) => link_no_replace(&from, &to).map_or_else(|e| !nameless(&e), |_| true),
        Err(e) => e.kind() != ErrorKind::Unsupported,
    };
    for path in [from, to] {
        let _ = std::fs::remove_file(path);
    }
    // Only when nothing else is in it.
    let _ = std::fs::remove_dir(&staging);
    takes
}

/// Whether `e`, of naming a file that could be made, is of a file system that cannot. FAT may say so as if it
/// were not permitted; Windows names files on any, so there it is a permission.
fn nameless(e: &std::io::Error) -> bool {
    e.kind() == ErrorKind::Unsupported
        || (e.kind() == ErrorKind::PermissionDenied && !cfg!(windows))
}

impl Transfers<'_> {
    /// Whether the transfer `tid` cannot be written in `dir`; its `decline` is then queued.
    pub(super) fn declined(
        &mut self,
        ctx: &Context<'_>,
        dir: &Path,
        tid: Id16,
        opener: &Opener<'_>,
        pipe: bool,
    ) -> bool {
        let manifest = opener.manifest();
        let needed = manifest.padded_size.unwrap_or(0).saturating_add(MARGIN);
        let reason = if !manifest
            .files
            .iter()
            .flatten()
            .all(|f| sanitise(&f.name).is_some())
        {
            BLOCKED
        } else if needed > (ctx.free)(dir) {
            NO_SPACE
        } else if !takes_names(dir, tid) {
            BLOCKED
        } else {
            return false;
        };
        self.refuse(tid, opener, pipe, reason);
        true
    }

    /// Queues the `decline` of the transfer `tid`, of which nothing is kept.
    pub(super) fn refuse(
        &mut self,
        tid: Id16,
        opener: &Opener<'_>,
        pipe: bool,
        reason: u64,
    ) -> Outcome {
        self.answers.push(Answer {
            to: opener.manifest().sender,
            pipe,
            reply: Reply::Decline {
                transfer: tid,
                reason,
            },
        });
        Outcome::Idle
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::time::Instant;

    use crate::control::Reply;
    use crate::partial::PARTIAL_DIR;
    use crate::partial::fixture::{Fixture, object};
    use crate::transfers::{Context, Outcome, Transfers};

    #[test]
    fn a_name_that_cannot_be_written_declines_and_keeps_nothing() {
        let f = Fixture::new();
        for name in ["a/b.txt", "a\\b.txt", "bad\nname.txt"] {
            let (tid, head, _) = f.sealed(name, b"x");
            let mut t = Transfers::default();
            let outcome = t.serve(&object(tid, 0, &head), &f.ctx(), Instant::now());
            assert!(matches!(outcome, Ok(Outcome::Idle)), "{name:?}");
            assert!(!t.is_active(&tid));
            assert!(!f.dir.join(PARTIAL_DIR).exists());
            let declined = Reply::Decline {
                transfer: tid,
                reason: 2,
            };
            let answers = t.take_answers();
            assert_eq!(answers.len(), 1, "{name:?}");
            assert_eq!(answers[0].reply, declined);
        }
    }

    /// As on a memory stick with FAT, on a Mac.
    #[cfg(unix)]
    #[test]
    fn a_folder_without_links_or_safe_moves_takes_a_whole_file() {
        crate::fsx::NO_HARD_LINKS.set(true);
        crate::fsx::NO_MOVES.set(true);
        let f = Fixture::new();
        std::fs::write(f.dir.join("a.bin"), b"mine").unwrap();
        let (tid, head, chunks) = f.sealed("a.bin", b"theirs");
        let mut t = Transfers::default();
        t.serve(&object(tid, 0, &head), &f.ctx(), Instant::now())
            .unwrap();
        let (n, bytes) = &chunks[0];
        let outcome = t.serve(&object(tid, *n, bytes), &f.ctx(), Instant::now());
        assert!(matches!(outcome, Ok(Outcome::Done(names, _)) if names == ["a (2).bin"]));
        assert_eq!(std::fs::read(f.dir.join("a.bin")).unwrap(), b"mine");
        assert_eq!(std::fs::read(f.dir.join("a (2).bin")).unwrap(), b"theirs");
        assert!(!f.dir.join(PARTIAL_DIR).exists());
        crate::fsx::NO_HARD_LINKS.set(false);
        crate::fsx::NO_MOVES.set(false);
    }

    /// What is answered to a transfer into `f`, and whether its folder is told as refused.
    fn answered(f: &Fixture) -> (Vec<Reply>, bool) {
        let (tid, head, _) = f.sealed("a.bin", b"x");
        let mut t = Transfers::default();
        let _ = t.serve(&object(tid, 0, &head), &f.ctx(), Instant::now());
        let answers = t.take_answers().into_iter().map(|a| a.reply);
        (answers.collect(), super::refused(&f.dir))
    }

    /// No permission will change it.
    #[cfg(unix)]
    #[test]
    fn a_disk_that_names_no_file_declines_at_the_start() {
        crate::fsx::NO_NAMES.set(true);
        let (answers, refused) = answered(&Fixture::new());
        crate::fsx::NO_NAMES.set(false);
        assert!(matches!(answers[..], [Reply::Decline { reason: 2, .. }]));
        assert!(!refused);
    }

    /// The folder itself takes files, and the one of what is half here does not: it is told too.
    #[cfg(unix)]
    #[test]
    fn a_closed_folder_of_partials_leaves_it_to_its_sender() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let staging = f.dir.join(PARTIAL_DIR);
        std::fs::create_dir(&staging).unwrap();
        std::fs::write(staging.join("other"), b"").unwrap();
        let mode = |mode| std::fs::set_permissions(&staging, PermissionsExt::from_mode(mode));
        mode(0o500).unwrap();
        let said = answered(&f);
        mode(0o700).unwrap();
        assert_eq!(said, (Vec::new(), true));
    }

    /// The system lets it look at everything, and then not make the file.
    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_be_made_leaves_it_to_its_sender() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let staging = f.dir.join(PARTIAL_DIR);
        std::fs::create_dir(&staging).unwrap();
        let probe = staging.join(format!("{}-probe.partial", hex::encode([1; 16])));
        std::fs::write(&probe, b"").unwrap();
        std::fs::set_permissions(&probe, PermissionsExt::from_mode(0o400)).unwrap();
        assert!(!super::refused(&f.dir));
        assert!(super::takes_names(&f.dir, [1; 16]));
    }

    /// Each right may be denied alone, in the folder or in the one of what is half here. A session with the
    /// right to restore files, as an administrator's over SSH, is refused nothing: run it without that.
    #[cfg(windows)]
    #[test]
    fn a_folder_closed_by_windows_leaves_it_to_its_sender() {
        let icacls = |dir: &std::path::Path, args: [&str; 2]| {
            let mut run = std::process::Command::new("icacls");
            let done = run.arg(dir).args(args).output().unwrap();
            assert!(done.status.success(), "{args:?}");
        };
        for (partials, right) in [(false, "WD"), (false, "AD"), (true, "WD")] {
            let f = Fixture::new();
            let mut dir = f.dir.clone();
            if partials {
                dir.push(PARTIAL_DIR);
                std::fs::create_dir(&dir).unwrap();
                std::fs::write(dir.join("other"), b"").unwrap();
            }
            assert!(!super::refused(&f.dir));
            icacls(&dir, ["/deny", &format!("*S-1-1-0:({right})")]);
            let said = answered(&f);
            icacls(&dir, ["/remove:d", "*S-1-1-0"]);
            assert_eq!(said, (Vec::new(), true), "{right} {partials}");
            // Once it is allowed, it arrives.
            let (tid, head, chunks) = f.sealed("a.bin", b"x");
            let (mut t, now) = (Transfers::default(), Instant::now());
            t.serve(&object(tid, 0, &head), &f.ctx(), now).unwrap();
            let (n, bytes) = &chunks[0];
            let done = t.serve(&object(tid, *n, bytes), &f.ctx(), now);
            assert!(matches!(done, Ok(Outcome::Done(..))));
        }
        // Where a user makes folders and no files, as at the root of the disk.
        let f = Fixture::new();
        icacls(&f.dir, ["/deny", "*S-1-1-0:(WD)"]);
        let refused = super::refused(&f.dir.join("Homeflight"));
        icacls(&f.dir, ["/remove:d", "*S-1-1-0"]);
        assert!(!refused);
    }

    /// As a memory stick with its lock on: who sends is not told that this device does not want it.
    #[cfg(unix)]
    #[test]
    fn a_read_only_disk_leaves_it_to_its_sender() {
        crate::fsx::READ_ONLY.set(true);
        let f = Fixture::new();
        let (tid, head, _) = f.sealed("a.bin", b"x");
        let mut t = Transfers::default();
        assert!(super::refused(&f.dir));
        let _ = t.serve(&object(tid, 0, &head), &f.ctx(), Instant::now());
        crate::fsx::READ_ONLY.set(false);
        assert!(t.take_answers().is_empty());
    }

    /// As macOS does with Downloads: it is seen that there is no folder in it, and nothing more.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_may_not_be_made_yet_leaves_it_to_its_sender() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let mode =
            |mode| std::fs::set_permissions(&f.dir, PermissionsExt::from_mode(mode)).unwrap();
        let dir = f.dir.join("Homeflight");
        assert!(!super::refused(&dir));
        // Not to be seen, or only to be seen.
        for closed in [0o100, 0o500] {
            mode(closed);
            let refused = super::refused(&dir);
            let takes = super::takes_names(&dir, [1; 16]);
            mode(0o700);
            assert!(refused && takes, "{closed:o}");
            assert!(!dir.exists());
        }
    }

    #[test]
    fn no_space_declines_and_keeps_nothing() {
        let f = Fixture::new();
        let (tid, head, _) = f.sealed("a.bin", &[1; 100]);
        let ctx = Context {
            free: &|_| 0,
            guardians: &[],
            ..f.ctx()
        };
        let mut t = Transfers::default();
        let outcome = t.serve(&object(tid, 0, &head), &ctx, Instant::now());
        assert!(matches!(outcome, Ok(Outcome::Idle)));
        assert!(!t.is_active(&tid));
        assert!(!f.dir.join(PARTIAL_DIR).exists());
        let declined = Reply::Decline {
            transfer: tid,
            reason: 3,
        };
        let answers = t.take_answers();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].reply, declined);
    }
}
