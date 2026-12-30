//! Files the shell hands over as streams: a phone has a content handle, not a path.

#![deny(unsafe_code)]

use std::sync::Arc;

use hf_core::api::{ByteSource, FileSource};

use crate::callbacks::call;
use crate::types::{FfiError, number};

/// The bytes of one file. (A trait interface, not a `callback_interface`: a record cannot hold one.)
#[uniffi::export(with_foreign)]
pub trait ByteSourceCallback: Send + Sync {
    /// At most `max` bytes from `offset`; only an empty answer is the end. It is called on a thread of
    /// the engine, not on the one that called `send_files`, with no lock of the engine held. It may
    /// block: `cancel` ends the send without waiting for it.
    ///
    /// # Errors
    /// When the bytes cannot be read any more; the send fails.
    fn read(&self, offset: i64, max: i32) -> Result<Vec<u8>, FfiError>;
}

/// A file to send.
#[derive(uniffi::Record)]
pub struct FfiFile {
    /// Its name: one path component.
    pub name: String,
    /// Its size in bytes; the reader must give exactly these.
    pub size: i64,
    /// Modification time, Unix seconds.
    pub modified: i64,
    /// Media type.
    pub media_type: String,
    /// Where the bytes come from.
    pub reader: Arc<dyn ByteSourceCallback>,
}

struct Reader(Arc<dyn ByteSourceCallback>);

impl ByteSource for Reader {
    fn read(&self, offset: u64, max: u32) -> Result<Vec<u8>, hf_core::Error> {
        let max = i32::try_from(max).unwrap_or(i32::MAX);
        call(|| self.0.read(number(offset), max))
            .map_err(|_| std::io::Error::other("the file cannot be read any more").into())
    }
}

/// The engine's stream for `file`.
pub(crate) fn source(file: FfiFile) -> Result<FileSource, FfiError> {
    Ok(FileSource::Stream {
        name: file.name,
        size: u64::try_from(file.size).map_err(|_| FfiError::size())?,
        modified: u64::try_from(file.modified).unwrap_or(0),
        media_type: file.media_type,
        reader: Arc::new(Reader(file.reader)),
    })
}
