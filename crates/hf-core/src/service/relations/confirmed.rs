//! What a device says of itself, its card and its folders, is said again until the other `ack`s it,
//! and whoever takes it, new or held already, `ack`s it.

use std::time::Duration;

use hf_proto::common::{Id16, PublicKey};

use super::Sent;
use crate::api::Core;
use crate::control::Reply;
use crate::replies::{Answer, Replier};
use crate::service::queue::knobs::first_wait;
use crate::state::{self, Device, State, Store};

/// The most times it is said again, in one run, to one that takes it and does not `ack`.
const REPEATS: u8 = 3;

/// The longest an `ack` holds back what follows it: the direct try, and then the pipe.
const ACK_OUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy)]
pub(crate) enum What {
    Card = 1,
    Folders,
}

impl What {
    /// Its key among what was sent; the second half tells which it is.
    fn key(self, device: &str) -> (String, Id16) {
        (device.to_owned(), [self as u8; 16])
    }

    /// The newest number that left for `device`, and the newest it `ack`ed.
    fn numbers(self, device: &Device) -> (u64, u64) {
        match self {
            What::Card => (device.card_told, device.card_confirmed),
            What::Folders => (device.folders_told, device.folders_confirmed),
        }
    }
}

/// The `ack` of what was taken, and how it goes.
pub(crate) type Receipt = (Answer, Replier);

/// Sends it. Lost, what it is about is said again.
pub(crate) async fn ack((answer, replier): Receipt) {
    let _ = tokio::time::timeout(ACK_OUT, replier.deliver(answer)).await;
}

impl Core {
    /// Whether `device` is to be told `what`, numbered `number`: it never left, or no `ack` came. Not one that
    /// ended the relation.
    pub(crate) fn to_say(&self, device: &Device, what: What, number: u64) -> bool {
        // It takes nothing of this device any more: it would be tried for ever.
        if device.ended_by_peer {
            return false;
        }
        let (told, confirmed) = what.numbers(device);
        if told < number {
            return true;
        }
        if confirmed >= number {
            return false;
        }
        let now = state::now();
        let again = |s: &Sent| s.tries <= REPEATS && now >= s.at + first_wait().as_secs();
        let said = self.inner.said.lock();
        let sent = said.get(&what.key(&device.identity));
        sent.filter(|s| s.counter == number).is_none_or(again)
    }

    /// Whether `what`, numbered `number`, was not said to `device` too many times in this run.
    pub(crate) fn may_repeat(&self, device: &str, what: What, number: u64) -> bool {
        let said = self.inner.said.lock();
        let sent = said.get(&what.key(device));
        sent.is_none_or(|s| s.counter != number || s.tries <= REPEATS)
    }

    /// [`Core::say`] of `what`, noted for its `ack`.
    pub(crate) async fn say_for_ack(
        &self,
        device: &str,
        what: What,
        pipe: bool,
        of: impl FnOnce(&State) -> Option<(u64, Reply)>,
    ) -> Option<u64> {
        let key = what.key(device);
        // Noted before it leaves: the `ack` may be back before the send returns.
        let note = |number, envelope, hash| {
            let envelope = (envelope, hash);
            let said = &self.inner.said;
            said.sent(key.clone(), number, envelope, state::now());
        };
        let number = self.say_noting(device, pipe, of, note).await?;
        if let Some(sent) = self.inner.said.lock().get_mut(&key) {
            sent.tries = sent.tries.saturating_add(1);
        }
        Some(number)
    }

    /// Whether `reply` is the `ack` of a card or a folder list; if so, keeps the number that was sent.
    pub(crate) fn said_acked(&self, from: &PublicKey, reply: &Reply) -> bool {
        let Reply::Ack {
            transfer,
            manifest_hash,
        } = reply
        else {
            return false;
        };
        let device = hex::encode(from);
        let envelope = (*transfer, *manifest_hash);
        let Some((id, number)) = self.inner.said.acked(&device, envelope) else {
            return false;
        };
        let what = if id == [What::Card as u8; 16] {
            What::Card
        } else {
            What::Folders
        };
        // Not awaited by the receive loop: the lock may be held by a send that waits for it.
        self.aside(self.clone().keep_confirmed(device, what, number));
        true
    }

    async fn keep_confirmed(self, device: String, what: What, number: u64) {
        let _changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        if let Some(has) = state.devices.iter_mut().find(|d| d.identity == device) {
            let confirmed = match what {
                What::Card => &mut has.card_confirmed,
                What::Folders => &mut has.folders_confirmed,
            };
            *confirmed = number.max(*confirmed);
        }
        // Not saved, it is only said once more.
        let _ = self.inner.store.save(&state);
    }
}
