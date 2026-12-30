//! The mark a received file carries that says it came from outside the device: Windows' mark of the
//! web and macOS' quarantine, so the system asks before opening it. Nothing here ever opens a file.

use std::io;
use std::path::Path;

use crate::report::Report;

/// Marks the received file at `path` as coming from outside.
///
/// Windows writes the alternate data stream `<file>:Zone.Identifier` with zone 3, the internet; macOS
/// sets the extended attribute `com.apple.quarantine`. Elsewhere there is nothing to set.
///
/// # Errors
/// `Io` when the mark cannot be written; the file itself stays as it was.
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    allow(clippy::unnecessary_wraps)
)]
pub fn mark(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        // The zone lives in a stream beside the file, not in it.
        let mut stream = path.as_os_str().to_os_string();
        stream.push(":Zone.Identifier");
        std::fs::write(stream, b"[ZoneTransfer]\r\nZoneId=3\r\n")
    }
    #[cfg(target_os = "macos")]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        // Quarantine value: flags, the time in hex seconds, and who downloaded it.
        let value = format!("0083;{secs:x};Homeflight;");
        xattr::set(path, "com.apple.quarantine", value.as_bytes())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = path;
        Ok(())
    }
}

/// Marks every received file of `dir` as coming from outside; a mark that fails is reported and never
/// fails the transfer.
pub(crate) fn mark_all(dir: &Path, names: &[String], report: Option<&dyn Report>) {
    for name in names {
        if let Err(e) = mark(&dir.join(name))
            && let Some(report) = report
        {
            report.say(&format!("cannot mark {name} as received: {e}"));
        }
    }
}
