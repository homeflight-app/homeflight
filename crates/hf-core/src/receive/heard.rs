//! What the receive loop hears that is not a transfer's object.

use std::sync::atomic::Ordering;

use hf_proto::common::{Hash32, Id16, PublicKey};

use super::Shell;
use crate::api::Core;
use crate::control;
use crate::guardian;
use crate::replies::Answer;
use crate::service::links::may_answer;
use crate::service::relations::Receipt;
use crate::source::Incoming;
use crate::state::{self, SharedRelation};

/// Whether a relation ended since this round was opened.
pub(super) fn lost(shell: &Shell<'_>) -> bool {
    shell.core.inner.ends.load(Ordering::SeqCst) != shell.ends
}

/// Notes the token of `reply`; the end of a pair is no sign that it was made.
fn tagged(shell: &Shell<'_>, from: &PublicKey, token: [u8; 16], reply: &control::Reply) {
    if !matches!(reply, control::Reply::Revoked { .. }) {
        shell.core.heard_token(shell.state, from, token);
    }
}

/// Hands `object` to the sends when it is an answer to one, and tells the queue who is there.
pub(super) fn heard(shell: &Shell<'_>, object: &Incoming) -> bool {
    if !may_answer(object) {
        return false;
    }
    let Ok((from, reply, token, ids, signed)) =
        control::open_tagged(shell.state, &object.bytes, state::now())
    else {
        return false;
    };
    shell.core.refill(&from, false);
    tagged(shell, &from, token, &reply);
    let woken = shell.core.clone();
    shell.core.aside(woken.answered(from, state::now()));
    if let control::Reply::Unknown { envelope, ty } = reply {
        unsupported(shell, object, from, envelope, ty);
        return true;
    }
    if shell.core.relation_acked(&from, &reply) || shell.core.said_acked(&from, &reply) {
        shell.core.inner.queue.heard(&from);
        return true;
    }
    guardian::acked(shell.core, &from, &reply, signed.as_ref());
    // Not awaited here: the lock they take may be held by a send that waits for this loop.
    let core = shell.core;
    match reply {
        list @ (control::Reply::Folders(_)
        | control::Reply::Card(_)
        | control::Reply::WakeTokens(_)
        | control::Reply::PushRegistration(_)
        | control::Reply::Guardians(_)
        | control::Reply::TokenRotate { .. }) => {
            keep(shell.core, from, list, receipt(shell, object, from, ids));
        }
        control::Reply::RelationSync {
            shared,
            envelope,
            hash,
        } => relation(shell, object, from, *shared, (envelope, hash)),
        control::Reply::Revoked { relation } => {
            core.aside(core.clone().take_revoked(from, relation));
        }
        control::Reply::Decline { transfer, reason } => {
            let _ = shell.core.inner.control.send(object.bytes.clone());
            core.aside(core.clone().take_decline(from, transfer, reason));
        }
        control::Reply::Ack {
            transfer,
            manifest_hash,
        } => {
            let receipt = signed.and_then(|signed| signed.receipt);
            acked(core, object, from, (transfer, manifest_hash), receipt);
        }
        // No send may be waiting for it.
        reply => {
            if let control::Reply::Retry { transfer, .. } = reply {
                core.take_room(&from, transfer);
            }
            let _ = shell.core.inner.control.send(object.bytes.clone());
        }
    }
    shell.core.inner.queue.heard(&from);
    true
}

/// Hands the `ack` in `object` to the send it names.
fn acked(
    core: &Core,
    object: &Incoming,
    from: PublicKey,
    (transfer, hash): control::Ids,
    receipt: Option<Vec<u8>>,
) {
    // First: the hand-over that hears it looks at what this keeps.
    core.take_kept(&from, transfer, hash);
    let _ = core.inner.control.send(object.bytes.clone());
    core.aside(core.clone().take_mailed_ack(from, transfer, hash));
    if let Some(receipt) = receipt {
        core.aside(core.clone().take_receipt(from, transfer, receipt));
    }
}

/// The `ack` of what a paired device says of itself, to go by the way it came.
fn receipt(
    shell: &Shell<'_>,
    object: &Incoming,
    from: PublicKey,
    (transfer, manifest_hash): control::Ids,
) -> Receipt {
    let reply = control::Reply::Ack {
        transfer,
        manifest_hash,
    };
    let answer = Answer {
        to: from,
        pipe: object.pipe,
        reply,
    };
    (answer, shell.replier.clone())
}

/// Has what a paired device says of itself kept, aside of the loop.
fn keep(core: &Core, from: PublicKey, list: control::Reply, receipt: Receipt) {
    let task = core.clone();
    match list {
        control::Reply::Folders(list) => {
            core.aside(task.take_folders(from, list, receipt));
        }
        control::Reply::Card(card) => {
            core.aside(task.take_card(from, *card, receipt));
        }
        control::Reply::WakeTokens(tokens) => {
            core.aside(task.take_wake_tokens(from, tokens));
        }
        control::Reply::PushRegistration(registration) => {
            core.aside(task.take_registration(from, registration));
        }
        control::Reply::Guardians(list) => {
            core.aside(task.take_guardians(from, list));
        }
        rotation @ control::Reply::TokenRotate { .. } => {
            core.aside(task.take_rotation(from, rotation));
        }
        _ => {}
    }
}

/// Answers a control of a type this version does not know.
fn unsupported(shell: &Shell<'_>, object: &Incoming, from: PublicKey, transfer: Id16, what: u64) {
    let reply = control::Reply::Unsupported { transfer, what };
    let answer = Answer {
        to: from,
        pipe: object.pipe,
        reply,
    };
    drop(shell.replier.post(vec![answer]));
}

/// Keeps a shared relation aside of the loop; its `ack` goes once it is saved.
fn relation(
    shell: &Shell<'_>,
    object: &Incoming,
    from: PublicKey,
    shared: SharedRelation,
    (transfer, manifest_hash): (Id16, Hash32),
) {
    let answer = Answer {
        to: from,
        pipe: object.pipe,
        reply: control::Reply::Ack {
            transfer,
            manifest_hash,
        },
    };
    let (core, replier) = (shell.core.clone(), shell.replier.clone());
    shell
        .core
        .aside(core.take_relation(shared, answer, replier));
}

#[cfg(all(test, feature = "iroh"))]
mod tests;
