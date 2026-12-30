//! Opening heads and parked transfers, and finishing them.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Instant;

use hf_crypto::envelope::{Opener, TagKey};
use hf_crypto::kdf::signed_hash;
use hf_proto::Error as ProtoError;
use hf_proto::common::{Id16, PublicKey, Verified};
use hf_proto::envelope::{
    header::Head,
    manifest::{KIND_FILES, KIND_NOTE, Manifest},
};

use crate::error::Error;
use crate::parked;
use crate::partial::Partial;
use crate::replies::Finished;
use crate::state;
use crate::transfers::{Active, Context};

/// The tokens this device issued to its paired devices, with their identities (§8.2).
pub(crate) fn tokens_of(state: &state::State) -> Vec<(PublicKey, [u8; 16])> {
    state
        .devices
        .iter()
        .filter_map(|d| {
            let id: PublicKey = hex::decode(&d.identity).ok()?.try_into().ok()?;
            let tokens = d.heard_tokens(state::now()).into_iter();
            Some(tokens.map(move |token| (id, token)))
        })
        .flatten()
        .collect()
}

/// The manifest recipient of a head that opens with this device's prekeys, or `None` when it does not
/// open with them: the recipient is read during opening, before the device and freshness checks.
fn recipient_of(head: &Head, ctx: &Context<'_>) -> Option<Id16> {
    let prekey = ctx
        .prekeys
        .iter()
        .find(|(created, _)| *created == head.header.prekey_created)
        .map(|(_, secret)| secret)?;
    let mut recipient = None;
    let _ = Opener::open(head, prekey, &ctx.own, state::now(), |manifest| {
        recipient = Some(manifest.recipient);
        tag_key(ctx, manifest, 0)
    });
    recipient
}

/// Whether a parked head parses and its manifest names this device; `false` when it does not open with
/// this device's prekeys.
pub(crate) fn head_is_mine(ctx: &Context<'_>, tid: &Id16) -> bool {
    let Ok(Some(bytes)) = parked::read_head(ctx.parked_in(tid), tid) else {
        return false;
    };
    let Ok(head) = Head::receive(&bytes) else {
        return false;
    };
    recipient_of(&head, ctx) == Some(ctx.own)
}

/// Who sent a parked head; `None` when it does not open any more.
pub(crate) fn parked_sender(ctx: &Context<'_>, tid: &Id16) -> Option<PublicKey> {
    let bytes = parked::read_head(ctx.parked_in(tid), tid).ok()??;
    let opener = open_head(&Head::receive(&bytes).ok()?, ctx).ok()?;
    Some(opener.manifest().sender)
}

/// The tag key number `nth` this device expects from the manifest's sender, if the kind is a file
/// transfer or a note.
fn tag_key(ctx: &Context<'_>, manifest: &Verified<Manifest>, nth: usize) -> Option<TagKey> {
    ctx.tokens
        .iter()
        .filter(|(id, _)| *id == manifest.sender)
        .nth(nth)
        .filter(|_| matches!(manifest.kind, KIND_FILES | KIND_NOTE))
        .map(|(_, token)| TagKey::Token(*token))
}

/// Opens a head with every check of a new head.
pub(crate) fn open_head<'a>(head: &Head, ctx: &Context<'a>) -> Result<Opener<'a>, Error> {
    let prekey = ctx
        .prekeys
        .iter()
        .find(|(created, _)| *created == head.header.prekey_created)
        .map(|(_, secret)| secret)
        .ok_or(Error::Proto(ProtoError::Rejected))?;
    // A sender whose token was rotated may tag with any of those still taken.
    let mut nth = 0;
    loop {
        let more = Cell::new(false);
        let tried = Opener::open(head, prekey, &ctx.own, state::now(), |manifest| {
            more.set(tag_key(ctx, manifest, nth + 1).is_some());
            tag_key(ctx, manifest, nth)
        });
        match tried {
            Ok(opener) => return Ok(opener),
            Err(error) if !more.get() => return Err(error.into()),
            Err(_) => nth += 1,
        }
    }
}

pub(crate) fn names_of(opener: &Opener<'_>) -> Vec<String> {
    opener
        .manifest()
        .files
        .iter()
        .flatten()
        .map(|f| f.name.clone())
        .collect()
}

/// Reopens a parked transfer from its head and committed chunks, cutting each partial to its length.
pub(crate) fn open_stored<'a>(
    ctx: &Context<'a>,
    tid: &Id16,
    now: Instant,
) -> Result<Active<'a>, Error> {
    let dir = ctx.parked_in(tid);
    let bytes = parked::read_head(dir, tid)?.ok_or(Error::Proto(ProtoError::Rejected))?;
    let head = Head::receive(&bytes)?;
    if head.header.transfer_id != *tid {
        return Err(Error::Proto(ProtoError::Rejected));
    }
    let done = parked::read_next(dir, tid)?.ok_or(Error::Proto(ProtoError::Rejected))?;
    let mut opener = open_head(&head, ctx)?;
    let names = names_of(&opener);
    let lengths = opener.committed(done);
    let recovery = if done == head.header.chunk_count {
        Partial::recovery(dir, *tid, &names)?
    } else {
        None
    };
    let recovering = recovery.is_some();
    let mut sink = match recovery {
        Some(sink) => sink,
        None => Partial::resume(dir, *tid, names, &lengths)?,
    };
    if !recovering {
        let mut read = |file: usize, offset: u64, buf: &mut [u8]| sink.read(file, offset, buf);
        opener.restore(done, &mut read)?;
    }
    Ok(Active {
        tid: *tid,
        dir,
        opener,
        sink,
        chunk_count: head.header.chunk_count,
        next: done + 1,
        tries: 0,
        last: now,
        resumed: true,
        asked: None,
        asks: 0,
    })
}

/// Finishes a transfer whose last chunk passed: its file names, bytes and what to remember of it.
pub(crate) fn finish(t: Active<'_>) -> Result<(Vec<String>, u64, Finished), Error> {
    let Active {
        tid,
        dir,
        opener,
        sink,
        ..
    } = t;
    let manifest = opener.manifest();
    let bytes = manifest.files.iter().flatten().map(|f| f.size).sum();
    let finished = Finished {
        transfer: tid,
        sender: manifest.sender,
        manifest_hash: signed_hash(manifest.signed()),
        at: state::now(),
        dir: dir.to_owned(),
    };
    if !sink.is_recovery() {
        opener.finish()?;
    }
    let paths = sink.finish()?;
    let names = paths.iter().map(PathBuf::as_path).map(name_of).collect();
    Ok((names, bytes, finished))
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned()
}
