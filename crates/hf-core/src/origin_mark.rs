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
    #[cfg(test)]
    MARKED.with_borrow_mut(|all| all.push(path.to_owned()));
    #[cfg(windows)]
    {
        // The zone lives in a stream beside the file, not in it.
        let mut stream = path.as_os_str().to_os_string();
        stream.push(":Zone.Identifier");
        // Not cut first, as `fs::write` does: Windows refuses that on a hidden file, which a partial one is.
        let mut stream = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(stream)?;
        io::Write::write_all(&mut stream, b"[ZoneTransfer]\r\nZoneId=3\r\n")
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

#[cfg(test)]
thread_local! {
    /// The files this thread marked.
    pub(crate) static MARKED: std::cell::RefCell<Vec<std::path::PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Instant;

    use super::MARKED;
    use crate::parked;
    use crate::partial::PARTIAL_DIR;
    use crate::partial::fixture::{Fixture, object};
    use crate::transfers::{Outcome, Transfers};

    /// With its name first, a watcher of the folder, or a crash, could find it with no mark.
    #[test]
    fn a_received_file_is_marked_before_it_has_its_name() {
        let f = Fixture::new();
        let (tid, head, chunks) = f.sealed_many(&[("a.exe", 1), ("b.exe", 1)], b"ab");
        let (mut transfers, now) = (Transfers::default(), Instant::now());
        let mut end = transfers.serve(&object(tid, 0, &head), &f.ctx(), now);
        for (n, chunk) in &chunks {
            end = transfers.serve(&object(tid, *n, chunk), &f.ctx(), now);
        }
        assert!(matches!(end, Ok(Outcome::Done(names, 2)) if names == ["a.exe", "b.exe"]));
        let partials = f.dir.join(PARTIAL_DIR);
        let marked = MARKED.take();
        assert_eq!(marked.len(), 2);
        assert!(
            marked.iter().all(|m| m.starts_with(&partials)),
            "{marked:?}"
        );
        for name in ["a.exe", "b.exe"] {
            let path = f.dir.join(name);
            #[cfg(windows)]
            std::fs::read(format!("{}:Zone.Identifier", path.display())).unwrap();
            #[cfg(target_os = "macos")]
            xattr::get(&path, "com.apple.quarantine").unwrap().unwrap();
            assert!(path.exists());
        }
    }

    /// One that a crash left with its name already is marked there.
    #[test]
    fn a_file_named_before_a_crash_is_marked_by_its_name() {
        let f = Fixture::new();
        let (tid, head, chunks) = f.sealed("a.exe", b"a");
        parked::create(&f.dir, &tid, &head).unwrap();
        parked::write_next(&f.dir, &tid, chunks.len() as u64).unwrap();
        std::fs::write(f.dir.join("a.exe"), b"a").unwrap();
        let mut transfers = Transfers::default();
        let end = transfers.start(&f.ctx(), Instant::now(), std::time::SystemTime::now());
        assert_eq!(end.completed, [(vec!["a.exe".to_owned()], 1)]);
        assert_eq!(MARKED.take(), [f.dir.join("a.exe")]);
    }
}
