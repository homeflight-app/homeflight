//! Sends that found no space at their device: they show as failed, and go on by themselves while what was
//! sealed is kept, unless the user cancels them or sends the same files again.

use std::time::Duration;

use super::ends::Told;
use super::tid;
use crate::api::{Core, FileSource, device_of};
use crate::history::clear::half_there;
use crate::history::{Record, Source};
use crate::service::tell;
use crate::state;

/// The longest wait for a receiver to hear that a send is withdrawn before the one in its place: by the
/// direct path and by the pipe.
pub(crate) const TOLD: Duration = Duration::from_secs(35);

/// Whether `files`, sent now, are all of what `record` was to send, unchanged. Never for one sent from a
/// stream: nothing says that another of its name is the same.
fn same(record: &Record, files: &[FileSource]) -> bool {
    let Some(outbox) = record.outbox.as_ref().filter(|_| record.note.is_none()) else {
        return false;
    };
    let now = files.iter().filter_map(|file| match file {
        FileSource::Path(path) => Source::of(path).ok(),
        FileSource::Stream { .. } => None,
    });
    let now: Vec<Source> = now.collect();
    outbox.files.len() == record.names.len() && outbox.files.iter().all(|file| now.contains(file))
}

impl Core {
    /// Whether the send of `record` found no space and goes on by itself once there is some.
    pub(crate) fn waits_for_space(&self, record: &Record) -> bool {
        self.history().is_full(&record.id) && self.half_there(record)
    }

    /// Whether its device has a part of the send of `record`, and what was sealed is here.
    pub(crate) fn half_there(&self, record: &Record) -> bool {
        half_there(&self.inner.options.home, &record.id)
    }

    /// Cancels the send of `record`, which [`Core::waits_for_space`]: its receiver drops its half. The tries
    /// that tell it; `None` when it went on or ended meanwhile.
    pub(crate) fn drop_full(&self, record: &Record) -> Option<Vec<Told>> {
        let id = tid(&record.id).ok()?;
        let cancelled = self.history().cancel_full(&record.id, state::now())?;
        self.forget(id);
        tell(self, &cancelled);
        Some(self.withdraw(id, &cancelled))
    }

    /// Cancels the sends to the device `peer` that wait for space with the same `files`: they would come
    /// twice. The tries that tell it.
    pub(crate) fn replace_full(&self, peer: &str, files: &[FileSource]) -> Vec<Told> {
        let mut records = self.history().list(state::now());
        records.retain(|r| device_of(&r.peer) == peer && self.waits_for_space(r) && same(r, files));
        let told = records.iter().filter_map(|r| self.drop_full(r));
        told.flatten().collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use hf_delivery::{Action, SendState};

    use super::same;
    use crate::api::{Direction, FileSource};
    use crate::error::Error;
    use crate::history::{Outbox, Record, Source};
    use crate::source_file::ByteSource;

    struct Nothing;

    impl ByteSource for Nothing {
        fn read(&self, _: u64, _: u32) -> Result<Vec<u8>, Error> {
            Ok(Vec::new())
        }
    }

    fn sent(names: &[&str], bytes: u64, files: Vec<Source>) -> Record {
        Record {
            id: String::new(),
            direction: Direction::Sent,
            peer: "b".into(),
            peer_name: "b".into(),
            names: names.iter().map(|&n| n.into()).collect(),
            bytes,
            state: SendState::Preparing,
            updated: 0,
            folder: None,
            path: None,
            outbox: Some(Outbox {
                files,
                expires: 0,
                held_by: None,
                both_open: false,
                mailed_until: 0,
                manifest_hash: None,
            }),
            note: None,
            action: Action::Show,
        }
    }

    /// A phone hands over streams, which have no path: another file may have the same name and size.
    #[test]
    fn a_stream_is_never_the_same() {
        let stream = |name: &str, size| FileSource::Stream {
            name: name.into(),
            size,
            modified: 0,
            media_type: String::new(),
            reader: Arc::new(Nothing),
        };
        let record = sent(&["a", "b"], 5, Vec::new());
        assert!(!same(&record, &[stream("a", 2), stream("b", 3)]));
    }

    #[test]
    fn files_are_the_same_while_nobody_changes_them() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = |name: &str| -> PathBuf { tmp.path().join(name) };
        for name in ["a", "b"] {
            std::fs::write(path(name), name).unwrap();
        }
        let record = sent(&["a"], 1, vec![Source::of(&path("a")).unwrap()]);
        let now = [path("b"), path("a")].map(FileSource::Path);
        assert!(same(&record, &now));
        assert!(!same(&record, &now[..1]));
        std::fs::write(path("a"), "longer").unwrap();
        assert!(!same(&record, &now));
    }
}
