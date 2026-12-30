//! `Core::send_note`: a link or a text as a kind-3 envelope, which is only a head (wire.md §4.8).

use hf_crypto::envelope::{Seal, TagKey, seal_note};
use hf_crypto::kdf::signed_hash;
use hf_delivery::{Action, Block, SendState};
use hf_proto::envelope::note::Note;
use hf_proto::identity::card::SignedCard;

use super::send::destination;
use super::{Core, Direction};
use crate::error::Error;
use crate::history::{Outbox, Record};
use crate::notes::{self, NoteRecord};
use crate::outgoing::Spool;
use crate::peer::{self, Peer};
use crate::service::add_record;
use crate::state::{self, Home, State};
use crate::{outgoing, send};

/// The feature of a card (§3.3 key 5) that takes notes.
const NOTES: u64 = 3;

/// What a note carries. It has no `Debug`: its content goes to no log.
pub enum NoteInput {
    /// An http or https URL.
    Link(String),
    /// A text.
    Text(String),
}

impl Core {
    /// Seals the note into the spool and hands it to the sender's queue; returns the transfer id.
    /// `to` is a device; a folder of it is ignored.
    ///
    /// # Errors
    /// `Usage` without [`Core::start`], for an unknown destination, a link that is not http or https
    /// or a text that is empty or too long; `Blocked` when the destination takes no notes, with
    /// nothing sealed or listed; `Proto` for the envelope; `Io` and `Json` for the spool.
    pub async fn send_note(&self, to: &str, note: NoteInput) -> Result<String, Error> {
        let (note, kept) = notes::outgoing(note)?;
        if self.inner.service.lock().await.is_none() {
            return Err(Error::Usage("start the service before sending".into()));
        }
        let home = self.home();
        let now = state::now();
        outgoing::prune(&home, now);
        let device = destination(to).0;
        let takes = |state: &State| takes_notes(state, device);
        let (state, peer) = self.recipient(device, now, takes).await?;
        let record = spool_note(&home, &state, &peer, note, kept, now)?;
        let id = record.id.clone();
        let claim = self
            .claim(&id)
            .ok_or_else(|| Error::Usage("this send is already being made".into()))?;
        add_record(self, record);
        self.push(claim).await;
        self.inner.queue.wake();
        Ok(id)
    }
}

fn takes_notes(state: &State, device: &str) -> Result<(), Error> {
    let record = peer::resolve(&state.devices, device)?;
    let card = SignedCard::decode(&hex::decode(&record.card)?)?;
    if card.unverified().features.contains(&NOTES) {
        return Ok(());
    }
    Err(Error::Blocked(Block::UpdateNeeded))
}

/// Seals the note into a spool with a head and no object, and returns the record to list.
fn spool_note(
    home: &Home,
    state: &State,
    peer: &Peer,
    note: Note,
    kept: NoteRecord,
    now: u64,
) -> Result<Record, Error> {
    let expires = send::expires(peer, now);
    let key = state::identity_key(state)?;
    let seal = Seal {
        key: &key,
        to: &peer.prekey,
        tag_key: TagKey::Token(peer.token),
        created: now,
        expires,
    };
    let sealed = seal_note(&seal, note)?;
    let transfer = sealed.manifest.unverified().transfer_id;
    let device = hex::encode(peer.prekey.identity);
    let bytes = kept.bytes();
    // The spool's record is not sealed: its name says nothing of the note.
    let mut spool = Spool::create(home, transfer, "note", bytes, &device, now, expires)?;
    spool.set_manifest_hash(signed_hash(&sealed.manifest));
    spool.set_head(sealed.head)?;
    Ok(Record {
        id: hex::encode(transfer),
        direction: Direction::Sent,
        peer: device,
        peer_name: peer.name.clone(),
        names: Vec::new(),
        bytes,
        state: SendState::Preparing,
        updated: state::now(),
        folder: None,
        path: None,
        outbox: Some(Outbox {
            files: Vec::new(),
            expires,
            held_by: None,
            both_open: false,
            mailed_until: 0,
            manifest_hash: None,
        }),
        note: Some(kept),
        action: Action::Show,
    })
}
