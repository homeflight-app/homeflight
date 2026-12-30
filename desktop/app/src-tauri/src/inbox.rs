//! Where what arrives is saved: the folder the user chose, or `Homeflight` in Downloads. The engine
//! takes its inbox when it is opened, so another folder means another engine. What is only half here
//! lies in the folder in use: a change waits while something is arriving, a send is being made or a
//! pairing is under way. What stopped halfway does not hold it: its sender still has it, and it comes
//! whole to the new folder.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use hf_core::api::{Core, DestinationKind, Direction};
use hf_core::transfers::space;
use hf_delivery::SendState;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter, State};

use crate::commands::CommandError;
use crate::disk::{self, writable};
use crate::state::AppState;
use crate::texts::t;

/// The file that keeps the choice, in the app's directory.
const KEPT: &str = "inbox";
/// The folder made at the root of a drive, as in Downloads.
const OWN: &str = "Homeflight";
/// Whether the root of a drive is known by its path, and gets that folder.
const DRIVES: bool = cfg!(any(windows, target_os = "macos"));
/// How long a change waits for the engine to stop: one that writes in a disk that hangs does not.
const STOPS: Duration = Duration::from_secs(5);

/// The folders of this computer for what arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inbox {
    /// The usual one.
    pub standard: PathBuf,
    /// The one the user chose, whether it is there or not.
    pub chosen: Option<PathBuf>,
    /// Where the disk of the chosen one is mounted, when it is not the system's.
    pub mount: Option<PathBuf>,
    /// Whether the chosen one could be used when it was last looked at.
    pub there: bool,
    /// The one the engine writes in.
    pub used: PathBuf,
}

/// What is kept of an [`Inbox`]. `used` says where something may have been left half here.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    chosen: Option<PathBuf>,
    mount: Option<PathBuf>,
    used: Option<PathBuf>,
}

/// An [`Inbox`] as the page reads it.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxView {
    /// Where what arrives is saved, or will be as soon as nothing is under way.
    pub path: String,
    /// The usual folder.
    pub standard: String,
}

impl Inbox {
    /// What was kept in `home`: `used` is the folder of the engine before, and the chosen one has not
    /// been looked at.
    #[must_use]
    pub fn recall(home: &Path, standard: PathBuf) -> Self {
        let kept = fs::read(home.join(KEPT)).ok();
        let kept: Kept = kept
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Inbox {
            used: kept.used.unwrap_or_else(|| standard.clone()),
            standard,
            chosen: kept.chosen,
            mount: kept.mount,
            there: false,
        }
    }

    /// Keeps it in `home`.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn keep(&self, home: &Path) -> std::io::Result<()> {
        let file = home.join(KEPT);
        if self.chosen.is_none() && self.used == self.standard {
            return match fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let kept = json!({ "chosen": self.chosen, "mount": self.mount, "used": self.used });
        // Renamed over the one before once it is on the disk, so that a cut leaves one of the two.
        let new = home.join("inbox.new");
        let mut written = fs::File::create(&new)?;
        written.write_all(kept.to_string().as_bytes())?;
        written.sync_all()?;
        fs::rename(new, file)
    }

    /// Looks whether the chosen folder can be used. An empty mount point is not the folder: what is
    /// saved there is hidden when the disk is back.
    pub(crate) fn look(&self) -> bool {
        self.chosen.as_ref().is_some_and(|dir| {
            let known = self.there || *dir == self.used;
            // One that was there is not gone at the first look that misses it.
            let there = if self.there {
                disk::still
            } else {
                disk::is_mounted
            };
            self.mount.as_deref().is_none_or(there)
                // Not only there: macOS shows a folder the user has refused, and opens none of it.
                && fs::read_dir(dir).is_ok()
                && !space::refused(dir)
                && (known || writable(dir))
        })
    }

    /// The folder to use: the chosen one while it is there, else the usual one.
    #[must_use]
    pub fn wanted(&self) -> PathBuf {
        let chosen = self.chosen.as_ref().filter(|_| self.there);
        chosen.unwrap_or(&self.standard).clone()
    }

    /// Whether `path` is in the chosen folder while that one cannot be used.
    pub(crate) fn away(&self, path: &Path) -> bool {
        !self.there
            && self
                .chosen
                .as_ref()
                .is_some_and(|dir| path.starts_with(dir))
    }

    /// Whether another folder is to take the place of the one in use.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.wanted() != self.used
    }

    /// Where something that landed in `path` is, in the user's words: in the usual folder a person's
    /// things are in a directory of their own; of any other its name is enough. The page's `rows.ts`
    /// says the same.
    #[must_use]
    pub fn place(&self, path: Option<&Path>) -> String {
        let path = path.unwrap_or(&self.used);
        let usual = t("row.in_downloads", &[]);
        if path == self.standard {
            usual
        } else if path.parent() == Some(&self.standard) {
            format!("{usual} › {}", name_of(path))
        } else {
            name_of(path)
        }
    }

    /// As the page reads it.
    #[must_use]
    pub fn view(&self) -> InboxView {
        InboxView {
            path: self.wanted().to_string_lossy().into_owned(),
            standard: self.standard.to_string_lossy().into_owned(),
        }
    }
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// `dir`, or our own folder in it when it is the root of a drive, as an external disk is chosen.
#[must_use]
pub fn beneath(dir: PathBuf, drives: bool) -> PathBuf {
    if drives && is_root(&dir) {
        dir.join(OWN)
    } else {
        dir
    }
}

/// Whether `dir` is the root of a drive; macOS has each external one in `/Volumes`.
fn is_root(dir: &Path) -> bool {
    let above = dir.parent();
    dir.is_absolute() && above.is_none_or(|above| above == Path::new("/Volumes"))
}

/// Whether a send is being made: one that only waits goes on after a change by itself.
fn sending(core: &Core) -> bool {
    core.transfers().iter().any(|t| {
        t.direction == Direction::Sent
            && matches!(
                t.state,
                SendState::Preparing | SendState::Sending(_) | SendState::Retrying
            )
    })
}

/// The directories in the inbox `dir` that are of people `core` knows, as far as it says: where they
/// sent something, and those with their names.
pub(crate) fn people(core: &Core, dir: &Path) -> Vec<String> {
    let received = core.transfers().into_iter().filter_map(|t| t.path);
    let sent = received
        .filter(|path| path.parent() == Some(dir))
        .map(|path| name_of(&path));
    let known = core.destinations().into_iter();
    let known = known.filter(|d| d.kind == DestinationKind::Person);
    sent.chain(known.map(|d| d.name)).collect()
}

impl AppState {
    /// Saves what arrives in `dir` from now on, or in the usual folder; what is arriving is
    /// finished where it is first.
    ///
    /// # Errors
    /// `inbox` for a folder that cannot take it: a root, the app's own, a destination folder, or one
    /// that is not there, does not answer or cannot be written.
    pub async fn choose_inbox(&self, dir: Option<PathBuf>) -> Result<InboxView, CommandError> {
        let before = self.inbox();
        let dir = dir.filter(|dir| *dir != before.standard);
        let dir = dir.map(|dir| beneath(dir, DRIVES));
        let mount = match &dir {
            Some(dir) => self.accepts(dir).await?,
            None => None,
        };
        let changed = self.change_inbox(|inbox| {
            inbox.there = dir.is_some();
            (inbox.chosen, inbox.mount) = (dir, mount);
        });
        if let Err(error) = changed {
            // What the next start would not know is not done now either.
            let _ = self.change_inbox(|inbox| {
                (inbox.chosen, inbox.mount) = (before.chosen, before.mount);
                inbox.there = before.there;
            });
            return Err(refused(&error.to_string()));
        }
        self.settle().await;
        Ok(self.inbox().view())
    }

    /// Where the disk of `dir` is mounted, when it can be the inbox.
    async fn accepts(&self, dir: &Path) -> Result<Option<PathBuf>, CommandError> {
        let taken = self.core()?.folders().into_iter().map(|f| f.path);
        let (taken, home) = (taken.collect::<Vec<_>>(), self.home());
        let folder = dir.to_owned();
        let looked = disk::asked(dir, move || {
            can_be(&folder, &home, &taken).map(|()| disk::mount_of(&folder))
        });
        looked
            .await
            .unwrap_or_else(|| Err(refused("the disk does not answer")))
    }

    /// Looks at the chosen folder, and keeps what it says for whoever asks.
    async fn look(&self) {
        let inbox = self.inbox();
        let Some(dir) = inbox.chosen.clone() else {
            return;
        };
        let there = disk::asked(&dir, move || inbox.look()).await;
        self.found(&dir, there.unwrap_or(false));
    }

    /// Whether something is arriving in the folder in use; `None` when its disk does not say. What
    /// comes to the empty mount point of a disk that went does not count: it is better cut and sent
    /// again than whole where the disk hides it.
    async fn arriving(&self) -> Option<bool> {
        let Inbox {
            used,
            chosen,
            mount,
            ..
        } = self.inbox();
        let mount = mount.filter(|_| chosen.as_ref() == Some(&used));
        disk::asked(&used.clone(), move || {
            mount.as_deref().is_none_or(disk::is_mounted) && disk::arriving(&used)
        })
        .await
    }

    /// Opens the engine again when what arrives must go to another folder and nothing would be cut;
    /// whether it did. Otherwise it is to be tried again.
    pub async fn settle(&self) -> bool {
        // Before anything is held: a disk may take its time.
        self.look().await;
        let answered = if self.inbox().waits() {
            self.arriving().await
        } else {
            None
        };
        let mut stopping = self.changing.lock().await;
        let idle = !self.inbox().waits() || answered == Some(true);
        if self.closed.load(Ordering::SeqCst) || (idle && stopping.is_none()) {
            return false;
        }
        // An engine that writes in a disk that hangs: nobody is made to wait for it again and again.
        if stopping.as_ref().is_some_and(|stop| !stop.is_finished()) {
            return false;
        }
        // Not while a command works with the engine: it would keep it open.
        let Ok(alone) = self.gate.try_write() else {
            return false;
        };
        let Ok(core) = self.core() else {
            return false;
        };
        if stopping.is_none() && (sending(&core) || self.pairings.any(&core)) {
            return false;
        }
        let stop = stopping.get_or_insert_with(|| {
            let core = core.clone();
            // Apart, so that nobody cuts it halfway: it ends when the disk answers.
            tokio::spawn(async move { core.stop().await })
        });
        if tokio::time::timeout(STOPS, stop).await.is_err() {
            return false;
        }
        *stopping = None;
        // Something may have begun until the stop: it goes on where it is.
        let Inbox { used: before, .. } = self.inbox();
        let begun = answered.is_some() && self.arriving().await == Some(true);
        if begun || !self.inbox().waits() {
            self.start(&core).await;
            return false;
        }
        let people = people(&core, &before);
        drop(core);
        // Not kept, the next start only looks in the folder before for what is left.
        let _ = self.change_inbox(|inbox| inbox.used = inbox.wanted());
        self.reopen().await;
        if let Ok(core) = self.core() {
            self.start(&core).await;
        }
        drop((alone, stopping));
        let (old, new) = (before.clone(), self.inbox().used);
        // On a disk that does not answer it stays, until the folder is chosen again.
        let _ = disk::asked(&before, move || disk::clear(&old, &new, &people)).await;
        true
    }
}

/// Why `dir` cannot be the inbox of the app in `home`, whose destination folders are `taken`.
fn can_be(dir: &Path, home: &Path, taken: &[PathBuf]) -> Result<(), CommandError> {
    if DRIVES && dir.parent().is_some_and(is_root) {
        // What is wrong with it is said below.
        let _ = fs::create_dir(dir);
    }
    let real = fs::canonicalize(dir).map_err(|e| refused(&e.to_string()))?;
    let is = |other: &PathBuf| fs::canonicalize(other).is_ok_and(|other| other == real);
    let home = fs::canonicalize(home).map_err(|e| refused(&e.to_string()))?;
    if !dir.is_absolute() || real.parent().is_none() || real.starts_with(home) {
        return Err(refused("a root or a folder of the app"));
    }
    if taken.iter().any(is) {
        return Err(refused("already a destination folder"));
    }
    if !real.is_dir() || !writable(&real) {
        return Err(refused("not a folder that can be written"));
    }
    Ok(())
}

fn refused(message: &str) -> CommandError {
    CommandError {
        code: "inbox",
        message: message.to_owned(),
    }
}

/// Where what arrives is saved.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri hands a command its arguments by value.
#[must_use]
pub fn inbox(state: State<'_, AppState>) -> InboxView {
    state.inbox().view()
}

/// [`AppState::choose_inbox`]; without a `path`, the usual folder.
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn choose_inbox(
    app: AppHandle,
    state: State<'_, AppState>,
    path: Option<PathBuf>,
) -> Result<InboxView, CommandError> {
    let view = state.choose_inbox(path).await?;
    // One that waits is looked at often from now on.
    let _ = app.emit("hf", json!({ "kind": "inbox" }));
    state.chosen.notify_one();
    Ok(view)
}
