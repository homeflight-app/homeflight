//! Sending through the running service.

use std::cell::Cell;
use std::io::ErrorKind;

use hf_delivery::{Action, Block, FailReason, SendState, TOO_BIG};
use hf_proto::common::Id16;
use hf_proto::envelope::padme::padme;
use hf_proto::identity::card::SignedCard;

use super::forecast::{FILES, supports};
use super::{Core, Direction};
use crate::error::Error;
use crate::fsx::known_space;
use crate::history::{Outbox, Record, Source, finished};
use crate::peer::Peer;
use crate::send;
use crate::service::links::Wire;
use crate::service::queue::Claim;
use crate::service::{add_record, set_state};
pub use crate::source_file::{ByteSource, FileSource};
use crate::state::{Home, State, Store};
use crate::transfers::space::MARGIN;
use crate::{outgoing, peer, state};

/// How many sends push at once; the others wait in order.
pub(super) const PUSHES: usize = 2;

impl Core {
    /// Seals the files into the spool and hands them to the sender's queue; returns the transfer id
    /// once the spool record exists.
    /// One of the same files, by their paths, that found no space at that device and still waits for it is
    /// cancelled before this one leaves.
    /// `to` is a device, or "device/folder id" for one of its folders.
    ///
    /// # Errors
    /// `Usage` without [`Core::start`], for no file, more than 4096, a folder or an unknown destination; `Proto` for
    /// the file or the envelope; `Io` for the file and the spool, of the kind `StorageFull` when this device has no
    /// room for the sealed copy; `Blocked` when the destination cannot take it, with
    /// nothing sealed or listed.
    pub async fn send_files(&self, to: &str, files: Vec<FileSource>) -> Result<String, Error> {
        if self.inner.service.lock().await.is_none() {
            return Err(Error::Usage("start the service before sending".into()));
        }
        let home = self.home();
        let now = state::now();
        outgoing::prune(&home, now);
        let (device, folder) = destination(to);
        let (state, peer) = self.recipient(device, now, |_| Ok(())).await?;
        // A file whose size cannot be read fails the sealing, which says why.
        let sizes = files.iter().filter_map(FileSource::size);
        let bytes = sizes.fold(0, u64::saturating_add);
        refusal(&state, &hex::encode(peer.prekey.identity), bytes)?;
        fits(&home, bytes)?;
        let (device, sent) = (hex::encode(peer.prekey.identity), files.clone());
        let claim = self.seal(home, state, peer, folder, files, now).await?;
        // Not before: a sealing that fails leaves the one that waits as it was.
        let told = self.replace_full(&device, &sent);
        let id = claim.id().to_owned();
        self.push_after(claim, told).await;
        self.inner.queue.wake();
        Ok(id)
    }

    /// The device `to` with a prekey that lasts, noted as used `now`, and the state that says so; nothing
    /// is asked of anybody when `takes` refuses it.
    pub(super) async fn recipient(
        &self,
        to: &str,
        now: u64,
        takes: impl FnOnce(&State) -> Result<(), Error>,
    ) -> Result<(State, Peer), Error> {
        let home = self.home();
        // Before the lock: the receive loop takes it too, to open the connections this waits for.
        let wire = Wire::Service(self.inner.links.subscribe());
        let links = wire.links().await.ok();
        let state = {
            let _changes = self.inner.changes.lock().await;
            home.prepare()?
        };
        let peer = peer::find(&state, to, now)?;
        takes(&state)?;
        // Outside it: a peer that does not answer is waited for, and everything else saves meanwhile.
        let fresh = send::fresh_prekey(&state, &peer, links, &self.inner.asked, now).await?;
        let identity = hex::encode(fresh.identity);
        let _changes = self.inner.changes.lock().await;
        // Read again: the device may have been removed.
        let mut state = home.load()?;
        let mut peer = peer::find(&state, &identity, now)?;
        send::keep_prekey(&mut state, &mut peer, fresh);
        if let Some(used) = state.devices.iter_mut().find(|d| d.identity == identity) {
            used.last_used = now;
        }
        home.store.save(&state)?;
        Ok((state, peer))
    }

    /// Seals the files off the runtime, listing the send from the moment sealing starts.
    async fn seal(
        &self,
        home: Home,
        state: State,
        peer: Peer,
        folder: Option<Id16>,
        files: Vec<FileSource>,
        now: u64,
    ) -> Result<Claim, Error> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            // A file that cannot be read here fails the sealing, which says why.
            // Only paths are kept: a stream is gone once read, so such a send is not made again.
            let paths = files.iter().filter_map(|file| match file {
                FileSource::Path(path) => Source::of(path).ok(),
                FileSource::Stream { .. } => None,
            });
            let outbox = Outbox {
                files: paths.collect(),
                expires: send::expires(&peer, now),
                held_by: None,
                both_open: false,
                mailed_until: 0,
                manifest_hash: None,
            };
            let started = Cell::new(None);
            let claim = Cell::new(None);
            let listed = |transfer: Id16, names, bytes| {
                started.set(Some(transfer));
                // Claimed before it is listed, so the queue leaves it to this call.
                claim.set(core.claim(&hex::encode(transfer)));
                let record = record(transfer, &peer, folder, names, bytes, outbox.clone());
                add_record(&core, record);
            };
            let stopped = || started.get().is_some_and(|transfer| ended(&core, transfer));
            let watch = send::Watch {
                listed: &listed,
                stopped: &stopped,
            };
            let sealed = send::seal(&home, &state, &peer, folder, &files, now, &watch);
            if let (Err(_), Some(transfer)) = (&sealed, started.get()) {
                let failed = SendState::Failed(FailReason::Other, state::now());
                set_state(&core, transfer, failed);
            }
            sealed?;
            claim
                .into_inner()
                .ok_or_else(|| Error::Usage("this send is already being made".into()))
        })
        .await
        .map_err(|e| Error::Io(e.into()))?
    }
}

/// Whether the send was cancelled, so that it is not listed as going on.
fn ended(core: &Core, transfer: Id16) -> bool {
    let id = hex::encode(transfer);
    let records = core.history().list(state::now());
    !records
        .iter()
        .any(|r| r.direction == Direction::Sent && r.id == id && !finished(&r.state))
}

/// What stops a send of `bytes` before it is sealed, as `plan()` says; the relay has no part in it. A
/// spent quota does not: the queue waits for the reset.
fn refusal(state: &State, device: &str, bytes: u64) -> Result<(), Error> {
    let record = peer::resolve(&state.devices, device)?;
    let card = SignedCard::decode(&hex::decode(&record.card)?)?;
    let block = if record.ended_by_peer {
        Block::Revoked
    } else if !supports(card.unverified(), FILES) {
        Block::UpdateNeeded
    } else if bytes > TOO_BIG {
        Block::TooBig
    } else {
        return Ok(());
    };
    Err(Error::Blocked(block))
}

/// `Io` of the kind `StorageFull` when the disk of `home` has no room for the sealed copy of `bytes`, which stays
/// until they arrive. One that does not say how much it has is tried.
fn fits(home: &Home, bytes: u64) -> Result<(), Error> {
    let full = known_space(&home.dir).is_some_and(|free| free < room(bytes));
    if full {
        return Err(Error::Io(ErrorKind::StorageFull.into()));
    }
    Ok(())
}

/// What the disk must have free to seal `bytes`: a small send still leaves from a device that is almost full.
fn room(bytes: u64) -> u64 {
    let sealed = padme(bytes).unwrap_or(bytes);
    sealed.saturating_add(sealed.clamp(1024 * 1024, MARGIN))
}

/// A send whose sealing starts now.
fn record(
    transfer: Id16,
    peer: &Peer,
    folder: Option<Id16>,
    names: Vec<String>,
    bytes: u64,
    outbox: Outbox,
) -> Record {
    let mut to = hex::encode(peer.prekey.identity);
    if let Some(folder) = folder {
        to = format!("{to}/{}", hex::encode(folder));
    }
    Record {
        id: hex::encode(transfer),
        direction: Direction::Sent,
        peer: to,
        peer_name: peer.name.clone(),
        names,
        bytes,
        state: SendState::Preparing,
        updated: state::now(),
        folder: None,
        path: None,
        outbox: Some(outbox),
        note: None,
        action: Action::Show,
    }
}

/// The device and the folder a destination id names. A name may hold a `/` of its own.
pub(super) fn destination(to: &str) -> (&str, Option<Id16>) {
    let folder = to.rsplit_once('/').and_then(|(device, folder)| {
        let folder: Id16 = hex::decode(folder).ok()?.try_into().ok()?;
        Some((device, Some(folder)))
    });
    folder.unwrap_or((to, None))
}

/// The identity, hex, in a listed send's destination id.
pub(crate) fn device_of(destination_id: &str) -> &str {
    destination(destination_id).0
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::room;
    use super::*;

    /// procfs has no size and no free byte.
    #[test]
    fn a_disk_that_does_not_say_what_it_has_is_tried() {
        let home = Home::open(Some("/proc/self".into()));
        assert_eq!(crate::fsx::free_space(&home.dir), Some(0));
        assert!(fits(&home, 1).is_ok());
    }

    #[test]
    fn a_small_send_asks_for_little_room_and_a_big_one_for_its_margin() {
        assert!(room(10_000) < 2_000_000);
        assert!(room(60_000_000) > 119_000_000);
        assert!(room(1 << 30) >= (1 << 30) + (64 << 20));
    }
}
