//! The objects of the store as files of `data_dir`.

use std::path::{Path, PathBuf};

use axum::body::Bytes;
use hf_proto::common::Id16;
use hf_proto::relay::hex;

use super::{Object, Tables, add};

/// Bytes before an object's bytes: mailbox, transfer, n, deadline and token.
const HEADER: usize = 16 + 16 + 8 + 8 + 32;

pub(super) fn load(dir: &Path) -> Tables {
    let mut t = Tables::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return t;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Half written when the relay stopped.
        if path.extension().is_some() {
            _ = std::fs::remove_file(&path);
            continue;
        }
        let Ok(raw) = std::fs::read(&path) else {
            continue;
        };
        if let Some((mailbox, transfer, n, object)) = decode(&raw) {
            add(&mut t, mailbox, (transfer, n), object);
        }
    }
    t
}

pub(super) fn path(dir: &Path, m: &Id16, key: &(Id16, u64)) -> PathBuf {
    dir.join(format!("{}-{}-{}", hex(m), hex(&key.0), key.1))
}

pub(super) fn encode(mailbox: &Id16, key: &(Id16, u64), o: &Object) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + o.0.len());
    out.extend_from_slice(mailbox);
    out.extend_from_slice(&key.0);
    out.extend_from_slice(&key.1.to_be_bytes());
    out.extend_from_slice(&o.1.to_be_bytes());
    out.extend_from_slice(&o.2);
    out.extend_from_slice(&o.0);
    out
}

fn decode(raw: &[u8]) -> Option<(Id16, Id16, u64, Object)> {
    if raw.len() < HEADER {
        return None;
    }
    let id = |r: &[u8]| -> Option<Id16> { r.try_into().ok() };
    let num = |r: &[u8]| -> Option<u64> { r.try_into().ok().map(u64::from_be_bytes) };
    Some((
        id(&raw[0..16])?,
        id(&raw[16..32])?,
        num(&raw[32..40])?,
        Object(
            Bytes::copy_from_slice(&raw[HEADER..]),
            num(&raw[40..48])?,
            raw[48..80].try_into().ok()?,
        ),
    ))
}
