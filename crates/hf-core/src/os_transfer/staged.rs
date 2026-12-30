//! The chunks the system downloaded, or that came early by the pipe, in the staging folder until their turn.

use std::fs;
use std::path::{Path, PathBuf};

use hf_proto::common::Id16;
use hf_proto::envelope::chunk::object_max;

use crate::error::Error;
use crate::parked;
use crate::partial::PARTIAL_DIR;
use crate::source::Incoming;
use crate::transfers::Context;

pub(super) fn chunk_path(dir: &Path, tid: Id16, n: u64) -> PathBuf {
    dir.join(PARTIAL_DIR)
        .join(format!("{}-{n}.os.partial", hex::encode(tid)))
}

/// Where the system writes the chunk `n`: under this name nobody looks at it until it says that it ended.
/// It ends in `.partial`, so that `parked` deletes it with its transfer.
pub(super) fn download_path(dir: &Path, tid: Id16, n: u64) -> PathBuf {
    chunk_path(dir, tid, n).with_extension("dl.partial")
}

/// Whether the chunk `n` waits here for its turn.
pub(crate) fn is_staged(dir: &Path, tid: Id16, n: u64) -> bool {
    chunk_path(dir, tid, n).is_file()
}

/// Keeps the chunk `n`, whose hash was checked, until its turn. Its temporary name also ends in
/// `.partial`, so that `parked` deletes what a crash leaves.
pub(crate) fn stage(dir: &Path, tid: Id16, n: u64, bytes: &[u8]) -> Result<(), Error> {
    let name = format!("{}-{n}", hex::encode(tid));
    let target = format!("{name}.os.partial");
    let tmp = format!("{name}.new.partial");
    parked::write_atomic(&dir.join(PARTIAL_DIR), &target, &tmp, bytes)
}

/// The staged chunk that is next for some parked transfer, taken off the disk: one that does
/// not pass is asked for again.
pub(crate) fn next_staged(ctx: &Context<'_>) -> Option<Incoming> {
    ctx.dirs().find_map(|dir| {
        parked::list(dir).into_iter().find_map(|tid| {
            let n = parked::read_next(dir, &tid).ok()??.checked_add(1)?;
            let path = chunk_path(dir, tid, n);
            let size = fs::metadata(&path).ok()?.len();
            let bytes = (1..=object_max(n))
                .contains(&size)
                .then(|| fs::read(&path).ok());
            fs::remove_file(&path).ok()?;
            Some(Incoming {
                transfer: tid,
                n,
                bytes: bytes??,
                pipe: true,
                pool: None,
                seen: None,
            })
        })
    })
}
