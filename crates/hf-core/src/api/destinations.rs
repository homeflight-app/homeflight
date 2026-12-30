//! Where this device may send to: the user's own devices with their folders, and people.

use std::cmp::Reverse;

use super::ending::{keep_ending, part_own};
use super::{Core, Event, device_of};
use crate::error::Error;
use crate::relations;
use crate::state::{Device, State, Store};

/// What a [`Destination`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestinationKind {
    /// A folder of one of the user's own devices.
    OwnFolder,
    /// One of the user's own devices, which names no folder.
    OwnDevice,
    /// Another person.
    Person,
}

/// Something [`Core::send_files`] can send to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// "identity" or "identity/folder id", hex.
    pub id: String,
    /// What it is.
    pub kind: DestinationKind,
    /// The user's label, else the device's name.
    pub name: String,
    /// The folder's label, for [`DestinationKind::OwnFolder`].
    pub folder: Option<String>,
    /// The device's platform (§3.3 key 4), or 7 for an Android tablet.
    pub platform: u64,
    /// When something was last sent to the device, Unix seconds.
    pub last_used: u64,
    /// The other side ended the relation: nothing can be sent there.
    pub ended: bool,
}

/// One entry per folder of an own `device`, or one for the device when it has none or is a person's.
fn entries(device: &Device) -> Vec<Destination> {
    let name = device.shown_name();
    let platform = device.shown_platform();
    let entry = |id, kind, folder| Destination {
        id,
        kind,
        name: name.to_owned(),
        folder,
        platform,
        last_used: device.last_used,
        ended: device.ended_by_peer,
    };
    let whole = |kind| vec![entry(device.identity.clone(), kind, None)];
    if !device.is_own() {
        return whole(DestinationKind::Person);
    }
    if device.folders.is_empty() {
        return whole(DestinationKind::OwnDevice);
    }
    let folders = device.folders.iter().map(|folder| {
        let id = format!("{}/{}", device.identity, folder.id);
        entry(id, DestinationKind::OwnFolder, Some(folder.label.clone()))
    });
    folders.collect()
}

/// Where in the state the device of the destination `id` is.
fn position(state: &State, id: &str) -> Result<usize, Error> {
    let device = device_of(id);
    let at = state.devices.iter().position(|d| d.identity == device);
    at.ok_or_else(|| Error::Usage(format!("no destination {id}")))
}

impl Core {
    /// The destinations, the latest used first.
    #[must_use]
    pub fn destinations(&self) -> Vec<Destination> {
        let state = self.inner.store.load().unwrap_or_default();
        let mut all: Vec<Destination> = state.devices.iter().flat_map(entries).collect();
        all.sort_by_key(|d| Reverse(d.last_used));
        all
    }

    /// Calls the device of the destination `id` `name`, on this device only. What arrives from a person from now on
    /// is saved in the directory of that name; what is there already, or has begun to arrive, stays where it is.
    ///
    /// # Errors
    /// `Usage` for a name outside 1 to 64 bytes or an unknown id; `Io` and `Json`.
    pub async fn rename_destination(&self, id: &str, name: &str) -> Result<(), Error> {
        if !(1..=64).contains(&name.len()) {
            return Err(Error::Usage("the name must be 1 to 64 bytes".into()));
        }
        self.change_device(id, |state, at| {
            let device = &mut state.devices[at];
            name.clone_into(&mut device.label);
            // Newer than the one typed for the pair that waits.
            if let Some(next) = &mut device.next {
                name.clone_into(&mut next.label);
            }
        })
        .await?;
        // The next round receives in the new directory.
        self.inner.changed.send_replace(());
        Ok(())
    }

    /// Removes the pair with the device of the destination `id`, with all its folders. The other side is told.
    ///
    /// # Errors
    /// `Usage` for an unknown id; `Io` and `Json`.
    pub async fn remove_destination(&self, id: &str) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        let at = position(&state, id)?;
        if !state.devices[at].is_own() {
            return self.end_relation(state, at).await;
        }
        let before = state.clone();
        let removed = state.devices.remove(at);
        let gone = &removed.identity;
        part_own(&mut state, gone, removed.platform)?;
        // It is told, unless it said so first.
        let both = std::iter::once(&removed).chain(removed.next.as_deref());
        for device in both.filter(|d| !d.ended_by_peer) {
            if let Some(relation) = relations::id_of(&device.relation) {
                keep_ending(&mut state, device, relation);
            }
        }
        self.inner.store.save(&state)?;
        self.parted_own(gone, &state);
        self.end_all_with(&before, gone).await;
        self.inner.options.events.on_event(Event::Destinations);
        self.inner.queue.back.notify_one();
        Ok(())
    }

    /// Saves what `change` does to the device of the destination `id`, and tells the shell.
    async fn change_device(
        &self,
        id: &str,
        change: impl FnOnce(&mut State, usize),
    ) -> Result<(), Error> {
        let changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        let at = position(&state, id)?;
        change(&mut state, at);
        self.inner.store.save(&state)?;
        drop(changes);
        self.inner.options.events.on_event(Event::Destinations);
        Ok(())
    }
}
