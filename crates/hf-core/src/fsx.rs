//! What the engine asks of a file system and does differently on each system: the only place with
//! `cfg(unix)` and `cfg(windows)`.
//!
//! On Unix, private folders are 0700 and private files 0600. On Windows both inherit the access list of
//! the folder they are in, the user's profile for the home: there is nothing to set.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
mod claim;
mod closed;

#[cfg(all(test, unix))]
pub(crate) use closed::READ_ONLY;
pub(crate) use closed::may_write;

/// Takes the exclusive lock on `file` without waiting; `false` when someone else holds it. It goes when
/// the file is closed.
///
/// `flock` on Unix: the standard library's `File::try_lock` answers "unsupported" on Android.
pub(crate) fn try_lock(file: &File) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use rustix::fs::{FlockOperation, flock};
        match flock(file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(true),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    #[cfg(windows)]
    {
        match file.try_lock() {
            Ok(()) => Ok(true),
            Err(fs::TryLockError::WouldBlock) => Ok(false),
            Err(fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(fs::TryLockError::Error(e)) => Err(e),
        }
    }
}

/// Options that make a new file private.
#[must_use]
pub fn private_options() -> OpenOptions {
    #[cfg_attr(windows, allow(unused_mut))]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// [`private_options`] for what lies half received in a folder the user sees: hidden on Windows, where a
/// dot hides nothing. [`link_no_replace`] shows the file again as it gives it its name.
pub(crate) fn hidden_options() -> OpenOptions {
    #[cfg_attr(unix, allow(unused_mut))]
    let mut options = private_options();
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::attributes(&mut options, HIDDEN);
    options
}

/// `FILE_ATTRIBUTE_HIDDEN`.
#[cfg(windows)]
pub(crate) const HIDDEN: u32 = 2;

fn private_builder() -> DirBuilder {
    #[cfg_attr(windows, allow(unused_mut))]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

/// Makes a private folder that must not be there yet.
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    private_builder().create(path)
}

/// Makes a private folder and its missing parents; one that is there stays as it is.
pub(crate) fn create_private_dir_all(path: &Path) -> io::Result<()> {
    private_builder().recursive(true).create(path)
}

/// Makes an existing folder private.
#[cfg_attr(windows, allow(clippy::unnecessary_wraps))]
pub(crate) fn set_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
}

/// How many names the file at `path` has: 2 between the link and the removal in [`link_no_replace`].
/// Always 1 on Windows, and 1 for every file the engine makes on Android: true on both because
/// [`link_no_replace`] moves there and never links.
pub(crate) fn names(path: &Path) -> io::Result<u64> {
    let metadata = fs::metadata(path)?;
    #[cfg(unix)]
    {
        Ok(std::os::unix::fs::MetadataExt::nlink(&metadata))
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        Ok(1)
    }
}

/// Whether `a` and `b` are two names of one file. Windows moves and never links: there it is `false`.
pub(crate) fn same(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |path| fs::symlink_metadata(path).map(|m| (m.dev(), m.ino()));
        matches!((id(a), id(b)), (Ok(a), Ok(b)) if a == b)
    }
    #[cfg(windows)]
    {
        let _ = (a, b);
        false
    }
}

/// Has what was written to `file` reach the disk. Some network shares refuse Apple's full flush and take
/// the plain one.
pub(crate) fn sync_file(file: &File) -> io::Result<()> {
    let synced = file.sync_data();
    #[cfg(target_vendor = "apple")]
    if synced.is_err() {
        return Ok(rustix::fs::fsync(file)?);
    }
    synced
}

/// Syncs a folder so its entries survive a crash, where its file system can: some shares cannot. Windows
/// cannot open a folder this way, and NTFS journals its entries: nothing is done there.
#[cfg_attr(windows, allow(clippy::unnecessary_wraps))]
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    SYNCED.with_borrow_mut(|all| all.push(dir.to_owned()));
    #[cfg(unix)]
    {
        use rustix::io::Errno;
        let cannot = [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP];
        match sync_file(&File::open(dir)?) {
            Err(e) if Errno::from_io_error(&e).is_some_and(|e| cannot.contains(&e)) => Ok(()),
            synced => synced,
        }
    }
    #[cfg(windows)]
    {
        let _ = dir;
        Ok(())
    }
}

/// Renames `from` over `to`, replacing it.
pub(crate) fn replace(from: &Path, to: &Path) -> io::Result<()> {
    retry(|| fs::rename(from, to))
}

/// Windows refuses to move a file that an antivirus or an indexer holds: tried again for about a second.
fn retry(mut op: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match op() {
            // Access denied, sharing violation, lock violation.
            Err(e)
                if cfg!(windows) && tries < 10 && matches!(e.raw_os_error(), Some(5 | 32 | 33)) =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

/// Gives the file at `from` the name `to` and takes `from` away; `false`, with nothing changed, when
/// `to` is taken. Nothing is ever replaced.
///
/// A hard link, then the removal of `from`. A crash before the link leaves only `from`; between the two,
/// both names of one file; after, only `to`. Where the file system has no hard links (FAT, exFAT, some
/// network shares) the file is moved in one step: a crash leaves `from` or `to`, never both or neither.
/// Where that move cannot refuse to replace either (FAT and exFAT on a Mac, some FUSE and network shares),
/// `to` is claimed first, as on Android: see [`claim`].
///
/// # Errors
/// `Io` when the file can be given its name in none of those ways; `from` stays.
#[cfg(all(unix, not(target_os = "android")))]
pub fn link_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    #[cfg(test)]
    if NO_NAMES.get() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(test)]
    if CLAIMS.get() {
        return claim::claim_then_rename(from, to);
    }
    // Before `to` is looked at: it may be the empty file that a crash left for this one.
    claim::reclaim(from)?;
    match hard_link(from, to) {
        Ok(()) => {
            fs::remove_file(from)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        // Systems differ in how they say that they cannot; neither way replaces, so any error may try them.
        Err(_) => move_no_replace(from, to).or_else(|_| claim::claim_then_rename(from, to)),
    }
}

/// Gives the file at `from` the name `to` and takes `from` away; `false`, with nothing changed, when
/// `to` is taken. Nothing is ever replaced.
///
/// Android's `SELinux` policy refuses hard links to apps, and `renameat2` is not surely in the seccomp
/// list of every version from 8 on, where calling it would kill the process: neither is tried. `to` is
/// claimed with a new empty file, which fails when the name is taken, and `from` is renamed over it.
/// Only another writer that opens that name between the two steps could lose what it writes; the
/// engine's folders are its own.
///
/// A crash before the claim leaves only `from`; after the rename, only `to`; between the two, `from`
/// and an empty `to`, which the next call for `from` removes before it names it again. The partial's
/// transfer is resumed at the next start, so it ends as one whole file. Only a transfer that is deleted
/// before any such call (parked for a day) leaves the empty file behind.
///
/// # Errors
/// `Io` when the file cannot be moved; `from` stays.
#[cfg(target_os = "android")]
pub fn link_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    claim::claim_then_rename(from, to)
}

#[cfg(all(unix, not(target_os = "android")))]
fn hard_link(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if NO_HARD_LINKS.get() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    fs::hard_link(from, to)
}

#[cfg(test)]
thread_local! {
    /// Test switch: this thread's file system has no hard links, so files are moved.
    pub(crate) static NO_HARD_LINKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The folders this thread synced.
    pub(crate) static SYNCED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Test switch: nor does it name them in any way, as FAT may say it.
    pub(crate) static NO_NAMES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Test switch: nor does it move them without replacing.
    pub(crate) static NO_MOVES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Test switch: this thread names files as on Android.
    pub(crate) static CLAIMS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn move_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    #[cfg(test)]
    if NO_MOVES.get() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::EXIST) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
fn move_no_replace(_from: &Path, _to: &Path) -> io::Result<bool> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Gives the file at `from` the name `to` and takes `from` away; `false`, with nothing changed, when
/// `to` is taken. Nothing is ever replaced, and no empty file stands in for the real one.
///
/// One move (`MoveFileExW` without replacing), with or without hard links on the file system: a crash
/// leaves `from` or `to`, never both or neither.
///
/// # Errors
/// `Io` when the file cannot be moved; `from` stays.
#[cfg(windows)]
pub fn link_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    let (long_from, long_to) = (long(from)?, long(to)?);
    let moved = retry(|| {
        let mut path = tempfile::TempPath::try_from_path(long_from.clone())?;
        // A `TempPath` deletes its file when dropped, also the one a failed move hands back.
        path.disable_cleanup(true);
        path.persist_noclobber(&long_to).map_err(|e| e.error)
    });
    match moved {
        Ok(()) => Ok(true),
        // A folder of that name may be reported as something else than "already exists".
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(_) if fs::symlink_metadata(&long_to).is_ok() && long_from.exists() => Ok(false),
        Err(e) => Err(e),
    }
}

/// `path` with the `\\?\` prefix, which `tempfile` does not add and paths over 260 characters need.
#[cfg(windows)]
fn long(path: &Path) -> io::Result<PathBuf> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    Ok(fs::canonicalize(parent)?.join(name))
}

/// Whether another disk than its parent's is at `dir`.
#[cfg(unix)]
#[must_use]
pub fn is_mounted(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let device = |dir: &Path| fs::metadata(dir).map(|m| m.dev()).ok();
    let own = device(dir);
    own.is_some() && dir.parent().is_some_and(|parent| device(parent) != own)
}

/// On Windows the letter of a disk goes with it, and leaves no empty folder.
#[cfg(windows)]
#[must_use]
pub fn is_mounted(_dir: &Path) -> bool {
    false
}

/// The directory where the disk of `dir` is mounted; `None` for that of the system. Its place is
/// kept and not its number, which is another one after each start or mount.
#[must_use]
pub fn mount_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| is_mounted(d)).map(Path::to_owned)
}

/// The bytes free for this user on the file system that holds `dir`, or will hold it. In a debug build, the
/// bytes in `HF_TEST_FREE`.
pub(crate) fn free_space(dir: &Path) -> Option<u64> {
    space(dir).map(|(free, _)| free)
}

/// [`free_space`], and `None` too of a disk without a size, as some network ones: what it has is not known.
pub(crate) fn known_space(dir: &Path) -> Option<u64> {
    space(dir).filter(|(_, sized)| *sized).map(|(free, _)| free)
}

fn space(dir: &Path) -> Option<(u64, bool)> {
    if cfg!(debug_assertions)
        && let Ok(free) = std::env::var("HF_TEST_FREE")
    {
        return Some((free.parse().ok()?, true));
    }
    #[cfg(unix)]
    {
        let stat = dir.ancestors().find_map(|p| rustix::fs::statvfs(p).ok())?;
        let free = stat.f_bavail.saturating_mul(stat.f_frsize);
        Some((free, stat.f_blocks > 0))
    }
    #[cfg(windows)]
    {
        let mut free = dir.ancestors().map(fs4::available_space);
        free.find_map(Result::ok).map(|free| (free, true))
    }
}

/// The permission bits of `path`, where the system has them.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[cfg_attr(unix, allow(clippy::unnecessary_wraps))]
pub(crate) fn mode(path: &Path) -> Option<u32> {
    let metadata = fs::metadata(path).unwrap();
    #[cfg(unix)]
    {
        Some(std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o777)
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        None
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests;
