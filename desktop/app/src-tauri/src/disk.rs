//! What is asked of a disk that may never answer: a folder on a network, or one that hangs. Nothing
//! here is for the main thread but through [`ask`], which has a limit.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, LazyLock, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) use hf_core::fsx::{is_mounted, mount_of};

/// How long a disk has to answer. One that does not counts as gone.
pub const ANSWER: Duration = Duration::from_secs(3);
/// How long after a look that misses a disk it is looked for again.
const AGAIN: Duration = Duration::from_secs(1);
/// The engine's folder for what is half here.
const PARTIAL: &str = ".homeflight-partial";
/// How long after its last piece something counts as arriving: the engine too sets it aside then.
const STOPPED: Duration = Duration::from_mins(2);

/// Since when each folder is being asked something, and the end of a question.
static ASKED: LazyLock<Mutex<HashMap<PathBuf, Instant>>> = LazyLock::new(Mutex::default);
static ANSWERED: Condvar = Condvar::new();

/// The question about a folder that is under way, until it is dropped.
struct Asking(PathBuf);

impl Asking {
    /// `None` when the question before does not end in its time.
    fn begin(dir: &Path) -> Option<Self> {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        while let Some(since) = asked.get(dir) {
            let left = ANSWER.checked_sub(since.elapsed())?;
            let waited = ANSWERED.wait_timeout(asked, left);
            asked = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        asked.insert(dir.to_owned(), Instant::now());
        Some(Asking(dir.to_owned()))
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        asked.remove(&self.0);
        ANSWERED.notify_all();
    }
}

/// What `question` answers about `dir`; `None` when it takes longer than [`ANSWER`]. A folder that
/// hangs holds one thread: until it answers nothing more is asked of it.
pub fn ask<T: Send + 'static>(
    dir: &Path,
    question: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let asking = Asking::begin(dir)?;
    let (tell, told) = mpsc::channel();
    let asked = thread::Builder::new().spawn(move || {
        let answer = question();
        drop(asking);
        // Nobody hears one that came too late.
        let _ = tell.send(answer);
    });
    asked.ok()?;
    told.recv_timeout(ANSWER).ok()
}

/// [`ask`], for a task.
pub async fn asked<T: Send + 'static>(
    dir: &Path,
    question: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let dir = dir.to_owned();
    let answer = tokio::task::spawn_blocking(move || ask(&dir, question));
    answer.await.ok().flatten()
}

/// Whether a file can be made in `dir`.
pub(crate) fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".homeflight-probe-{}", std::process::id()));
    let made = OpenOptions::new().write(true).create_new(true).open(&probe);
    // Closed first: Windows does not remove an open file at once.
    made.map(drop).is_ok() && fs::remove_file(probe).is_ok()
}

/// Whether the disk mounted at `dir` is still there: a network folder that connects again answers
/// nothing for a moment, so only two looks in a row that miss it say that it went.
pub(crate) fn still(dir: &Path) -> bool {
    is_mounted(dir) || {
        thread::sleep(AGAIN);
        is_mounted(dir)
    }
}

/// The files of what is half received in `dirs`.
fn left_in(dirs: impl Iterator<Item = PathBuf>) -> impl Iterator<Item = PathBuf> {
    let left = dirs.filter_map(|dir| fs::read_dir(dir.join(PARTIAL)).ok());
    let left = left.flatten().flatten().map(|entry| entry.path());
    left.filter(|file| {
        let name = file.file_name();
        name.is_some_and(|n| of_transfer(&n.to_string_lossy()))
    })
}

/// Whether `name` is one the engine gives: the transfer's id, and its head, its count or a file.
fn of_transfer(name: &str) -> bool {
    let Some((id, rest)) = name.split_at_checked(32) else {
        return false;
    };
    let own = [".head", ".next", ".head.tmp", ".next.tmp"];
    id.bytes().all(|b| b.is_ascii_hexdigit())
        && (own.contains(&rest) || rest.starts_with('-') && rest.ends_with(".partial"))
}

/// Whether a piece was written in `file` a moment ago.
fn fresh(file: &Path) -> bool {
    let written = fs::metadata(file).and_then(|m| m.modified());
    // A time to come is now, on a disk whose clock is ahead.
    written.is_ok_and(|at| at.elapsed().unwrap_or_default() < STOPPED)
}

/// Whether something is arriving in the inbox `dir`, or in any directory of it.
#[must_use]
pub fn arriving(dir: &Path) -> bool {
    let inside = fs::read_dir(dir).into_iter().flatten().flatten();
    let all = std::iter::once(dir.to_owned()).chain(inside.map(|entry| entry.path()));
    left_in(all).any(|file| fresh(&file))
}

/// Deletes what stopped halfway in the inbox `old` and in the directories of `people` in it, and
/// nothing else: another computer may use the same folder. Nothing at all when `new`, the inbox from
/// now on, is inside.
pub fn clear(old: &Path, new: &Path, people: &[String]) {
    let real = |dir: &Path| fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
    if real(new).starts_with(real(old)) {
        return;
    }
    let people = people.iter().map(|name| old.join(name));
    // Not what is fresh: `old` may be in use again when a slow disk comes to this.
    for file in left_in(std::iter::once(old.to_owned()).chain(people)).filter(|f| !fresh(f)) {
        // What cannot be deleted now is deleted by the engine if the folder is chosen again.
        let _ = fs::remove_file(&file);
        // Only an empty one goes.
        let _ = file.parent().map(fs::remove_dir);
    }
}
