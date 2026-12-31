//! This device's folders, told to its own devices until each has the newest list, and theirs, kept.

use std::collections::HashSet;
use std::sync::Arc;

use hf_identity::replaces;
use hf_proto::common::{Ext, Hash32, Id16, PublicKey};
use hf_proto::control::{FolderEntry, Folders};
use tokio::sync::mpsc;

use crate::api::{Core, Event, Folder};
use crate::control::Reply;
use crate::replies::{Answer, Replier};
use crate::service::links::{Links, Wire};
use crate::service::queue::Claim;
use crate::service::relations::{Receipt, What, ack};
use crate::state::{self, RemoteFolder, State, Store};

impl Core {
    /// Shares a round's connections with the sends; after a start or a pairing, a device may not have
    /// the folders or the card yet.
    pub(crate) async fn connected(&self, links: Arc<Links>) {
        self.inner.links.send_replace(Some(links));
        self.lan_changed();
        self.tell_folders(None).await;
        self.greet(true).await;
        // What was said with a pair that waits may have reached a round of theirs opened before they kept
        // the pair, which drops it; whichever side opens its round last says it again to one that takes it.
        self.inner.waits.forget("pair ");
        self.tell_cards(None).await;
        self.tell_ended().await;
        // At each start of a round, which a new pairing is too.
        self.refill_all();
    }

    /// Sends the folders to the own devices of `peers`, or all, that do not have the newest list.
    pub(crate) async fn tell_folders(&self, peers: Option<&HashSet<String>>) {
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let mut sends = self.inner.sends.lock().await;
        for device in state.own_devices() {
            let due = self.to_say(device, What::Folders, state.folders_issued)
                && peers.is_none_or(|peers| peers.contains(&device.identity));
            // The claim keeps it to one try at a time.
            if due && let Some(claim) = self.claim(&format!("folders {}", device.identity)) {
                sends.spawn(self.clone().tell(claim, device.identity.clone()));
            }
        }
    }

    /// One try; a list that does not arrive is tried again at the queue's next look.
    async fn tell(self, claim: Claim, device: String) {
        let list = |state: &State| {
            let list = Folders {
                folders: state.folders.iter().filter_map(entry).collect(),
                issued: state.folders_issued,
                ext: Ext::default(),
            };
            Some((state.folders_issued, Reply::Folders(list)))
        };
        let Some(issued) = self.say_for_ack(&device, What::Folders, false, list).await else {
            return;
        };
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        if let Some(told) = state.devices.iter_mut().find(|d| d.identity == device) {
            told.folders_told = issued;
        }
        // Not saved, it is only sent once more.
        let _ = self.inner.store.save(&state);
        drop((changes, claim));
        if state.folders_issued > issued {
            self.inner.queue.back.notify_one();
        }
    }

    /// One try at sending `device` the control `of` makes, and what `of` numbered it; `None` when it
    /// did not go. Why does not matter: it goes later.
    pub(crate) async fn say(
        &self,
        device: &str,
        of: impl FnOnce(&State) -> Option<(u64, Reply)>,
    ) -> Option<u64> {
        self.say_noting(device, false, of, |_, _, _| {}).await
    }

    /// [`Core::say`], by the `pipe` first if so, telling `note` the number and the envelope's ids before
    /// it leaves.
    pub(crate) async fn say_noting(
        &self,
        device: &str,
        pipe: bool,
        of: impl FnOnce(&State) -> Option<(u64, Reply)>,
        note: impl FnOnce(u64, Id16, Hash32) + Send,
    ) -> Option<u64> {
        let wire = Wire::Service(self.inner.links.subscribe());
        let links = wire.links().await.ok()?;
        // Read once connected, so that it is what holds at this moment.
        let state = self.inner.store.load().ok()?;
        let (number, reply) = of(&state)?;
        let to = PublicKey::try_from(hex::decode(device).ok()?).ok()?;
        let (messages, _) = mpsc::unbounded_channel();
        let replier = Replier::new(state, links.iroh()?, links.relay(), messages);
        let answer = Answer { to, pipe, reply };
        let note = |envelope, hash| note(number, envelope, hash);
        let sent = replier.deliver_noting(answer, note).await;
        sent.then_some(number)
    }

    /// Keeps the list of the own device `from`, unless it has a newer or equal one, and `ack`s it.
    pub(crate) async fn take_folders(self, from: PublicKey, list: Folders, receipt: Receipt) {
        let changes = self.inner.changes.lock().await;
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let from = hex::encode(from);
        let device = state.devices.iter_mut().find(|d| d.identity == from);
        let Some(device) = device.filter(|d| d.is_own() && !d.ended_by_peer) else {
            return;
        };
        // One held already is `ack`ed too, or its repeats would not end.
        let newer = replaces(list.issued, device.folders_issued, state::now());
        if newer {
            device.folders_issued = list.issued;
            let folders = list.folders.into_iter().map(|f| RemoteFolder {
                id: hex::encode(f.folder_id),
                label: f.label,
            });
            device.folders = folders.collect();
            if self.inner.store.save(&state).is_err() {
                return;
            }
        }
        drop(changes);
        if newer {
            self.inner.options.events.on_event(Event::Destinations);
        }
        ack(receipt).await;
    }
}

/// A folder as the control names it.
fn entry(folder: &Folder) -> Option<FolderEntry> {
    Some(FolderEntry {
        folder_id: hex::decode(&folder.id).ok()?.try_into().ok()?,
        label: folder.label.clone(),
        ext: Ext::default(),
    })
}
