//! Whether the system lets this app write in a folder, asked without writing anything.

use std::io;
use std::path::Path;

/// Whether `dir` takes new folders and, with `files`, new files, as far as its permissions say: an error when
/// it does not.
pub(crate) fn may_write(dir: &Path, files: bool) -> io::Result<()> {
    #[cfg(all(test, unix))]
    if READ_ONLY.get() {
        return Err(io::ErrorKind::ReadOnlyFilesystem.into());
    }
    #[cfg(unix)]
    {
        use rustix::fs::Access;
        // One right for both.
        let _ = files;
        Ok(rustix::fs::access(dir, Access::WRITE_OK | Access::EXEC_OK)?)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Each may be denied alone. A user may only make folders at the root of the disk.
        let rights = FILE_ADD_SUBDIRECTORY | if files { FILE_ADD_FILE } else { 0 };
        let mut options = std::fs::OpenOptions::new();
        options.access_mode(rights);
        options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        options.open(dir).map(drop)
    }
}

/// The right to make a file in a folder.
#[cfg(windows)]
const FILE_ADD_FILE: u32 = 0x2;

/// The right to make a folder in a folder.
#[cfg(windows)]
const FILE_ADD_SUBDIRECTORY: u32 = 0x4;

/// Without it Windows opens no folder.
#[cfg(windows)]
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

#[cfg(all(test, unix))]
thread_local! {
    /// Test switch: this thread's disk is read-only.
    pub(crate) static READ_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
