//! The sender's side: every object `PUT` with the send token, and what comes back.

use hf_delivery::plan::{Route, plan};
use hf_delivery::{SendState, WaitReason};
use hf_proto::common::{Hash32, Id16, PublicKey};

use super::{full, sender};
use crate::api::{Core, device_of};
use crate::control::{self, Reply};
use crate::error::Error;
use crate::history::finished;
use crate::outgoing::Spool;
use crate::peer::{self, Peer};
use crate::pipe;
use crate::service::set_state;
use crate::state::{self, State};

/// How long a mailbox is taken to keep what was put in it (`HOLD_TTL`); after it, it is put again.
const HOLD: u64 = 24 * 3600;
/// How long a full mailbox is left alone.
const FULL: u64 = 3600;
/// The name a full mailbox is kept under among the holders that declined.
const MAILBOX: &str = "server mailbox";

impl Core {
    /// Leaves the send in the receiver's server mailbox when its plan says so; whether it is there.
    /// This device keeps its copy all the same, until the `ack`.
    pub(crate) async fn mail(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
    ) -> bool {
        if spool.is_hold() {
            return false;
        }
        let (listed, now) = (hex::encode(id), state::now());
        if self.history().mailed_until(&listed) > now {
            return true;
        }
        let identity = hex::encode(peer.prekey.identity);
        let Ok(to) = pipe::target(state, &peer.prekey.identity, peer.token) else {
            return false;
        };
        if self.inner.queue.refused(MAILBOX, &identity, now)
            || self.mailbox_offer(state, &to.origin).await.is_none()
        {
            return false;
        }
        let input = self.plan_input(state, &identity, spool.bytes()).await;
        if !input.is_ok_and(|input| plan(&input).route == Route::ServerMailbox) {
            return false;
        }
        match put(state, &to, id, spool).await {
            Ok(()) => {
                let until = spool.expires().min(now + HOLD);
                self.history().set_mailed(&listed, until);
                spool.tell(SendState::Waiting(WaitReason::OpensApp));
                true
            }
            Err(Error::Relay(error)) if full(&error) => {
                self.inner.queue.refuse(MAILBOX, &identity, now + FULL);
                false
            }
            Err(_) => false,
        }
    }

    /// Leaves a `cancel` where the withdrawn send is: its receiver may not be there to hear it.
    pub(crate) fn unmail(&self, state: State, id: Id16, device: &str) {
        if self.history().mailed_until(&hex::encode(id)) <= state::now() {
            return;
        }
        let (core, device) = (self.clone(), device.to_owned());
        tokio::spawn(async move {
            // Not put, the receiver gets what was withdrawn, as when a `cancel` is lost.
            let _ = core.put_cancel(&state, id, &device).await;
        });
    }

    pub(crate) async fn put_cancel(
        &self,
        state: &State,
        id: Id16,
        device: &str,
    ) -> Result<(), Error> {
        let now = state::now();
        let peer = peer::find(state, device, now)?;
        let (envelope, head) = control::seal(state, &peer, &Reply::Cancel { transfer: id }, now)?;
        let to = pipe::target(state, &peer.prekey.identity, peer.token)?;
        let client = sender(state, &to.origin)?;
        client
            .put(&to.mailbox, &envelope, 0, head, &to.token)
            .await?;
        Ok(())
    }

    /// Ends the send that `from` acknowledged when no push waits for its answer: it is in the mailbox, or it
    /// expired or was cancelled and had arrived all the same.
    pub(crate) async fn take_mailed_ack(self, from: PublicKey, transfer: Id16, hash: Hash32) {
        let (id, from) = (hex::encode(transfer), hex::encode(from));
        let sent = self.history().sent(&id);
        let Some(sent) = sent.filter(|r| device_of(&r.peer) == from) else {
            return;
        };
        let outbox = sent.outbox.map(|o| (o.manifest_hash, o.mailed_until));
        let (kept, mailed) = outbox.unwrap_or_default();
        let spool = Spool::open(&self.home(), transfer).ok();
        if spool.and_then(|s| s.manifest_hash()).or(kept) != Some(hash) {
            return;
        }
        if mailed > 0 && !finished(&sent.state) {
            self.confirmed(transfer).await;
        }
        self.arrived_late(&id);
    }

    /// Ends the send `transfer`, which its target has, whatever is being done with it.
    pub(crate) async fn confirmed(&self, transfer: Id16) {
        set_state(self, transfer, SendState::Delivered(state::now()));
        self.halt(&hex::encode(transfer)).await;
        self.forget(transfer);
    }
}

/// `PUT`s the head and every chunk, one in memory at a time.
async fn put(state: &State, to: &pipe::Target, id: Id16, spool: &mut Spool) -> Result<(), Error> {
    let client = sender(state, &to.origin)?;
    // From here on the send goes no other way until this ends.
    spool.moved().send_replace(1);
    for pos in 0..=spool.len() as u64 {
        let (n, bytes) = spool.object_at(pos)?;
        client.put(&to.mailbox, &id, n, bytes, &to.token).await?;
        // The push is not stalled.
        spool.tell(SendState::Waiting(WaitReason::DeviceOn));
    }
    Ok(())
}
