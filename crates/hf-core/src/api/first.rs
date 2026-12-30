//! A person's first send: what the shell is told of it and what the user answers.

use std::path::PathBuf;

use hf_delivery::{Action, SendState, WaitReason};
use hf_proto::common::Id16;

use super::{Core, Direction, Event};
use crate::control::Reply;
use crate::error::Error;
use crate::history::Record;
use crate::permissions::Person;
use crate::relations;
use crate::state::{self, State, Store};
use crate::transfers::waiting::{self, Entry, FirstSend};

impl Core {
    /// Where the first sends that wait are kept.
    pub(crate) fn waiting_dir(&self) -> PathBuf {
        self.inner.options.home.join("waiting")
    }

    /// Holds back the chunks of the transfers that wait for the user, and of no other: nor of those of
    /// the people `accepted`, which the round about to start takes up. The relay offers a chunk once to
    /// each round, and its sender waits there, deaf to what it is asked, until the relay gives up.
    pub(crate) fn hold_waiting(&self, accepted: &[Person]) {
        let mut held = waiting::list(&self.waiting_dir());
        held.retain(|e| {
            let sender = accepted.iter().find(|p| p.identity == e.sender);
            !sender.is_some_and(|p| p.device.accepted)
        });
        let held = held.into_iter().map(|e| e.transfer);
        self.inner.moved.hold_only(held);
    }

    /// The user's answer to [`Event::FirstSend`] `id`. Accepting takes the person's sends from now on;
    /// refusing declines this one and nothing else, however many times: only the user removes a person.
    ///
    /// # Errors
    /// `Usage` when nothing waits under `id` or it expired; `Io` and `Json`.
    pub async fn accept_first(&self, id: &str, accept: bool) -> Result<(), Error> {
        let none = || Error::Usage(format!("nothing waits under {id}"));
        let _changes = self.inner.changes.lock().await;
        let mut held = waiting::list(&self.waiting_dir()).into_iter();
        let entry = held.find(|e| !e.refused && hex::encode(e.transfer) == id);
        let entry = entry.ok_or_else(none)?;
        let now = state::now();
        if entry.expires <= now {
            self.expire_waiting();
            return Err(none());
        }
        let mut state = self.inner.store.load()?;
        let sender = hex::encode(entry.sender);
        let mut devices = state.devices.iter();
        let at = devices.position(|d| d.identity == sender && !d.is_own());
        let at = at.ok_or_else(none)?;
        if accept {
            state.devices[at].accepted = true;
            relations::changed(&mut state.devices[at]);
            self.inner.store.save(&state)?;
            self.inner.changed.send_replace(());
            self.refill(&entry.sender, false);
            return Ok(());
        }
        self.decline(&entry)
    }

    fn decline(&self, entry: &Entry) -> Result<(), Error> {
        let reply = Reply::Decline {
            transfer: entry.transfer,
            reason: 1,
        };
        self.say_to(vec![hex::encode(entry.sender)], &reply);
        waiting::refuse(entry)?;
        self.end_waiting(&entry.transfer, SendState::Declined(state::now()));
        Ok(())
    }

    /// Lists the first sends that just arrived and asks the user about each.
    pub(crate) fn ask_first(&self, state: &State, first: Vec<FirstSend>) {
        for send in first {
            let (id, from) = (hex::encode(send.transfer), hex::encode(send.sender));
            self.inner.moved.hold(send.transfer);
            let now = state::now();
            let records = self.history().list(now);
            // Someone else's transfer id: it must not take that one's place in the list.
            let taken = records
                .iter()
                .any(|r| r.direction == Direction::Received && r.id == id && r.peer != from);
            if taken {
                continue;
            }
            let device = state.devices.iter().find(|d| d.identity == from);
            let record = Record {
                id: id.clone(),
                direction: Direction::Received,
                peer: from.clone(),
                peer_name: device.map(|d| d.name.clone()).unwrap_or_default(),
                names: send.names,
                bytes: send.bytes,
                state: SendState::Waiting(WaitReason::Accept),
                updated: now,
                folder: None,
                path: None,
                outbox: None,
                note: None,
                action: Action::Show,
            };
            self.list_and_tell(record);
            self.inner.options.events.on_event(Event::FirstSend {
                id,
                from,
                count: send.count,
                bytes: send.bytes,
            });
        }
    }

    fn list_and_tell(&self, record: Record) {
        let transfer = self.told(&record);
        self.history().put(record);
        let events = &self.inner.options.events;
        events.on_event(Event::Transfer(transfer));
    }

    /// Moves a received transfer that waited for the user to `state`.
    pub(crate) fn end_waiting(&self, transfer: &Id16, state: SendState) {
        let id = hex::encode(transfer);
        let records = self.history().list(state::now());
        let waited = records.into_iter().find(|r| {
            r.direction == Direction::Received
                && r.id == id
                && r.state == SendState::Waiting(WaitReason::Accept)
        });
        if let Some(mut record) = waited {
            record.state = state;
            record.updated = state::now();
            self.list_and_tell(record);
        }
    }

    /// Ends the first sends whose envelope expired unanswered.
    pub(crate) fn expire_waiting(&self) {
        let now = state::now();
        for entry in waiting::expire(&self.waiting_dir(), now) {
            self.end_waiting(&entry.transfer, SendState::Expired(now));
        }
    }
}
