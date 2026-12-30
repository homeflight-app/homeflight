//! The sends that wait, from what was sealed of them, when no list says which they are.

use std::fs;
use std::path::Path;

use hf_delivery::{Action, SendState, WaitReason};

use super::{Outbox, Record};
use crate::api::Direction;
use crate::outgoing::{OUTGOING_DIR, Spool};

/// The sends of `home` that were sealed and not ended: they go on. What was only in the list is lost: the paths of the
/// files, so none can be sent again as a new one, and all names but the first.
pub(super) fn waiting(home: &Path) -> Vec<Record> {
    let root = home.join(OUTGOING_DIR);
    let found = fs::read_dir(&root).into_iter().flatten().flatten();
    found
        .filter_map(|entry| {
            let id = entry.file_name().into_string().ok()?;
            let transfer = hex::decode(&id).ok()?.try_into().ok()?;
            // One that was still being sealed has nothing to send.
            let spool = Spool::open_in(&root, transfer).ok()?;
            Some(record(&spool, id))
        })
        .collect()
}

fn record(spool: &Spool, id: String) -> Record {
    Record {
        id,
        direction: Direction::Sent,
        peer: spool.device().to_owned(),
        // The name the device has now is shown.
        peer_name: String::new(),
        names: vec![spool.name().to_owned()],
        bytes: spool.size(),
        state: SendState::Waiting(WaitReason::DeviceOn),
        updated: spool.created(),
        folder: None,
        path: None,
        outbox: Some(Outbox {
            files: Vec::new(),
            expires: spool.expires(),
            held_by: None,
            both_open: false,
            mailed_until: 0,
            manifest_hash: None,
        }),
        note: None,
        action: Action::Show,
    }
}
