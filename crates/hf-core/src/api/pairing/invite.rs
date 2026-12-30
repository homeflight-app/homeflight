//! The list of link invitations: kept before the link is shown, gone when it ends.

use hf_pairing::UsedInvites;
use hf_proto::pairing::Invite;

use super::{Core, LINK_LIFE, PairFailure, PairingStep, relay_of};
use crate::error::Error;
use crate::invitations::{MAX, StoredInvitation};
use crate::state::{self, State, Store};
use hf_crypto::random;

/// An invitation by link that still waits for its person.
#[derive(Clone, PartialEq, Eq)]
pub struct Invitation {
    /// [`Core::pair_cancel`] takes it, and its pairing steps come under it.
    pub id: String,
    /// What the inviter typed.
    pub name_hint: String,
    /// The link.
    pub link: String,
    /// When the link stops working, Unix seconds.
    pub expires: u64,
}

impl std::fmt::Debug for Invitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let id = &self.id;
        write!(
            f,
            "Invitation {{ id: {id:?}, expires: {}, .. }}",
            self.expires
        )
    }
}

/// The entries dropped from the list, each with what the shell is told about it.
pub(super) type Gone = Vec<(String, PairFailure)>;

impl Core {
    /// The invitations by link that still wait, oldest first.
    #[must_use]
    pub fn invitations(&self) -> Vec<Invitation> {
        let state = self.inner.store.load().unwrap_or_default();
        let (now, used) = (state::now(), self.home().used());
        let live = state.invitations.into_iter();
        live.filter(|i| i.shown && i.live(now, &used))
            .map(|i| Invitation {
                id: i.id,
                name_hint: i.name_hint.to_string(),
                link: i.link.to_string(),
                expires: i.expires,
            })
            .collect()
    }

    /// Whether there is nobody to receive from: no device, and no invitation by link that waits.
    ///
    /// # Errors
    /// Those of reading the state: then it is not known.
    pub fn is_alone(&self) -> Result<bool, Error> {
        let state = self.inner.store.load()?;
        let (now, used) = (state::now(), self.home().used());
        let waits = |i: &StoredInvitation| i.shown && i.live(now, &used);
        Ok(state.devices.is_empty() && !state.invitations.iter().any(waits))
    }

    /// Drops the entries that ended and have no task. The caller holds `changes` and saves.
    pub(super) fn prune(&self, state: &mut State) -> Gone {
        let (now, used) = (state::now(), self.home().used());
        let running = self.pairings();
        let mut gone = Vec::new();
        state.invitations.retain(|i| {
            if running.contains_key(&i.id) || (i.shown && i.live(now, &used)) {
                return true;
            }
            // Nobody has the link of one that was never shown: there is nothing to tell.
            if i.shown {
                let why = if now < i.expires {
                    PairFailure::Used
                } else {
                    PairFailure::Expired
                };
                gone.push((i.id.clone(), why));
            }
            false
        });
        gone
    }

    pub(super) fn tell_gone(&self, gone: Gone) {
        for (id, why) in gone {
            self.show(&id, PairingStep::Failed(why));
        }
    }

    /// Makes the invite of a link and saves its entry, not yet shown. The caller holds `changes`.
    pub(super) fn keep_invitation(
        &self,
        state: &mut State,
        id: &str,
        name_hint: &str,
        folder: Option<String>,
    ) -> Result<Gone, Error> {
        let gone = self.prune(state);
        let (now, used) = (state::now(), self.home().used());
        let live = state.invitations.iter().filter(|i| i.live(now, &used));
        if live.count() >= MAX {
            return Err(Error::Usage(format!("at most {MAX} invitations at once")));
        }
        let invite = Invite {
            relay: relay_of(state)?.url,
            nameplate: random::bytes()?,
            psk: random::bytes()?,
            expires: now + LINK_LIFE,
            kind: if folder.is_some() { 3 } else { 2 },
            ..Invite::default()
        };
        state.invitations.push(StoredInvitation {
            id: id.to_owned(),
            name_hint: name_hint.to_owned().into(),
            link: invite.to_link().into(),
            expires: invite.expires,
            folder,
            shown: false,
            watch: hex::encode(random::bytes::<16>()?).into(),
        });
        self.inner.store.save(state)?;
        Ok(gone)
    }

    /// Removes an entry, if it is still there.
    pub(super) async fn drop_invitation(&self, id: &str) {
        let _changes = self.inner.changes.lock().await;
        self.remove_entry(id);
    }

    /// The caller holds `changes`.
    fn remove_entry(&self, id: &str) {
        let Ok(mut state) = self.inner.store.load() else {
            return;
        };
        let before = state.invitations.len();
        state.invitations.retain(|i| i.id != id);
        if state.invitations.len() < before {
            // One that stays is used or expired, and the next look drops it.
            let _ = self.inner.store.save(&state);
        }
    }

    /// Burns the invitation `id`, if there is one, and takes it off the list.
    pub(super) fn burn(&self, id: &str) {
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let found = state.invitations.iter().find(|i| i.id == id);
        let Some(invite) = found.and_then(StoredInvitation::invite) else {
            return;
        };
        // On the disk at once: no restart may take it up again. A store that fails here reads as used.
        let _ = self.home().used().mark_used(&invite.nameplate);
        if let Ok(_changes) = self.inner.changes.try_lock() {
            self.remove_entry(id);
        } else if tokio::runtime::Handle::try_current().is_ok() {
            let (core, id) = (self.clone(), id.to_owned());
            let task = async move { core.drop_invitation(&id).await };
            self.inner.aside.asked(task);
        }
    }

    /// Cancels the invitations that grant `folder`. The caller holds `changes` and saves `state`.
    pub(crate) fn cancel_invitations_to(&self, state: &mut State, folder: &str) -> bool {
        let mut used = self.home().used();
        let before = state.invitations.len();
        state.invitations.retain(|i| {
            if i.folder.as_deref() != Some(folder) {
                return true;
            }
            if let Some(running) = self.pairings().remove(&i.id) {
                running.task.abort();
            }
            if let Some(invite) = i.invite() {
                let _ = used.mark_used(&invite.nameplate);
            }
            false
        });
        state.invitations.len() < before
    }
}
