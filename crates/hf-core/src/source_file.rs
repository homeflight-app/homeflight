//! What a send reads: a file at a path, or a stream a shell hands over, as a phone does with a content
//! handle.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use hf_crypto::envelope::FileMeta;

use crate::error::Error;
use crate::partial::sanitise;

/// Bytes asked of a [`ByteSource`] at once.
const ASK: u32 = 1024 * 1024;

/// How often a read that has not answered looks whether the send was stopped.
const LOOK: Duration = Duration::from_millis(100);

/// The bytes of a file the engine cannot open by itself.
pub trait ByteSource: Send + Sync {
    /// At most `max` bytes from `offset`. It may answer fewer than asked anywhere in the file: only an
    /// empty answer is the end. It may block (the file may have to be fetched first): it is called on a
    /// thread of its own, with no lock of the engine held.
    ///
    /// # Errors
    /// When the bytes cannot be read any more; the send fails with it.
    fn read(&self, offset: u64, max: u32) -> Result<Vec<u8>, Error>;
}

/// A file to send.
#[derive(Clone)]
pub enum FileSource {
    /// The file at this path.
    Path(PathBuf),
    /// Bytes read from the shell. A send made from one cannot be retried.
    Stream {
        /// The file's name: one path component.
        name: String,
        /// Its size in bytes; the stream must give exactly these.
        size: u64,
        /// Modification time, Unix seconds.
        modified: u64,
        /// Media type.
        media_type: String,
        /// Where the bytes come from.
        reader: Arc<dyn ByteSource>,
    },
}

impl fmt::Debug for FileSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileSource::Path(path) => f.debug_tuple("Path").field(path).finish(),
            FileSource::Stream { name, size, .. } => f
                .debug_struct("Stream")
                .field("name", name)
                .field("size", size)
                .finish_non_exhaustive(),
        }
    }
}

impl FileSource {
    /// What the manifest says about the file.
    pub(crate) fn meta(&self) -> Result<FileMeta, Error> {
        match self {
            FileSource::Path(path) => meta_of(path),
            FileSource::Stream {
                name,
                size,
                modified,
                media_type,
                ..
            } => {
                // Another app chose it: the one component a path's `file_name` would give, or nothing.
                let component = Path::new(name).file_name().and_then(|n| n.to_str());
                if component != Some(name) || sanitise(name).is_none() {
                    return Err(Error::Usage(format!("invalid file name: {name:?}")));
                }
                Ok(FileMeta {
                    name: name.clone(),
                    size: *size,
                    media_type: media_type.clone(),
                    modified: *modified,
                })
            }
        }
    }

    /// The size it has now; `None` for a path that cannot be read.
    pub(crate) fn size(&self) -> Option<u64> {
        match self {
            FileSource::Path(path) => path.metadata().ok().map(|file| file.len()),
            FileSource::Stream { size, .. } => Some(*size),
        }
    }

    /// Opens it to be read from the start; `stopped` ends the wait for a stream that does not answer.
    pub(crate) fn open<'a>(
        &self,
        stopped: &'a dyn Fn() -> bool,
    ) -> Result<Box<dyn Read + 'a>, Error> {
        Ok(match self {
            FileSource::Path(path) => Box::new(File::open(path)?),
            FileSource::Stream { reader, .. } => {
                Box::new(Stream::new(Arc::clone(reader), stopped)?)
            }
        })
    }
}

/// What the manifest says about the file at `path`.
fn meta_of(path: &Path) -> Result<FileMeta, Error> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::Usage(format!("{} is not a file", path.display())))?
        .to_owned();
    if sanitise(&name).is_none() {
        return Err(Error::Usage(format!(
            "a file with this name cannot be sent: {name:?}"
        )));
    }
    let info = std::fs::metadata(path)?;
    if info.is_dir() {
        return Err(Error::Usage(
            "folders are not sent; choose the files inside".into(),
        ));
    }
    if !info.is_file() {
        return Err(Error::Usage(format!("{} is not a file", path.display())));
    }
    let modified = info
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Ok(FileMeta {
        name,
        size: info.len(),
        media_type: "application/octet-stream".into(),
        modified,
    })
}

/// A [`ByteSource`] read in order. Its calls run on a thread of their own, which is left behind if one
/// never returns.
struct Stream<'a> {
    ask: SyncSender<u64>,
    answers: Receiver<Result<Vec<u8>, Error>>,
    stopped: &'a dyn Fn() -> bool,
    /// The last answer, and how much of it was taken.
    piece: Vec<u8>,
    taken: usize,
    /// Where the next answer starts.
    offset: u64,
}

impl<'a> Stream<'a> {
    fn new(source: Arc<dyn ByteSource>, stopped: &'a dyn Fn() -> bool) -> io::Result<Self> {
        let (ask, asked) = mpsc::sync_channel::<u64>(1);
        let (answer, answers) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("byte-source".into())
            .spawn(move || {
                for offset in asked {
                    if answer.send(source.read(offset, ASK)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Stream {
            ask,
            answers,
            stopped,
            piece: Vec::new(),
            taken: 0,
            offset: 0,
        })
    }

    fn next(&mut self) -> Result<Vec<u8>, Error> {
        let gone = || Error::Usage("the file cannot be read any more".into());
        let stopped = || Error::Usage("this send was cancelled".into());
        if (self.stopped)() {
            return Err(stopped());
        }
        self.ask.send(self.offset).map_err(|_| gone())?;
        loop {
            match self.answers.recv_timeout(LOOK) {
                Ok(piece) => return piece,
                Err(RecvTimeoutError::Timeout) if (self.stopped)() => return Err(stopped()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(gone()),
            }
        }
    }
}

impl Read for Stream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.taken == self.piece.len() {
            self.piece = self.next().map_err(io::Error::other)?;
            self.taken = 0;
            self.offset = self.offset.saturating_add(self.piece.len() as u64);
        }
        let n = (&self.piece[self.taken..]).read(buf)?;
        self.taken += n;
        Ok(n)
    }
}
