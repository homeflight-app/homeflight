//! Pairing as events and answers: each pairing is a task that shows its steps and waits for
//! [`Core::pair_confirm`].

use std::sync::{MutexGuard, PoisonError};

use hf_crypto::random;
use hf_pairing::{Join, PairingSession, Relation, Rendezvous, UsedInvites, new_code};
use hf_proto::common::PublicKey;
use hf_proto::pairing::{Grant, Invite, PairCode};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use super::{Core, Event};
use crate::channel::{self, Ws};
use crate::error::Error;
use crate::state::{self, Home, Relay, State, Store, Used};
use crate::{card, session};

mod invite;
mod resume;
mod store;
mod types;

pub use invite::Invitation;
use store::Stored;
pub use types::{InviteBy, PairFailure, PairStart, PairingStep};

/// How long the QR code and the link that invite a person last, in seconds (§9.2 rule 4).
const QR_LIFE: u64 = 600;
const LINK_LIFE: u64 = 86_400;

/// A pairing whose task has not ended.
pub(super) struct Running {
    /// There from the question on, and taken by the first answer.
    confirm: Option<oneshot::Sender<bool>>,
    /// Who the question is about, and whether as a person.
    peer: Option<(PublicKey, bool)>,
    task: AbortHandle,
}

impl Core {
    /// Starts a pairing and returns its id at once; what happens then comes as [`Event::Pairing`].
    ///
    /// # Errors
    /// `Usage` without a relay, except to join a link, for an unknown folder or one with a code, a name
    /// outside 1 to 64 bytes or a ninth invitation by link; `Proto` for a code that does not parse; `Io` and `Json`.
    pub async fn pair_start(&self, start: PairStart) -> Result<String, Error> {
        let changes = self.inner.changes.lock().await;
        let mut state = self.home().prepare()?;
        if !matches!(start, PairStart::JoinLink { .. }) {
            relay_of(&state)?;
        }
        if let PairStart::JoinCode(code) | PairStart::JoinPersonCode(code) = &start {
            PairCode::parse(code)?;
        }
        let mut grant = None;
        if let PairStart::InvitePerson {
            by,
            folder,
            name_hint,
        } = &start
        {
            if !(1..=64).contains(&name_hint.len()) {
                return Err(Error::Usage("the name must be 1 to 64 bytes".into()));
            }
            grant = grant_of(*by, folder.as_deref(), &state)?;
        }
        let id = hex::encode(random::bytes::<8>()?);
        if let PairStart::InvitePerson {
            by: InviteBy::Link,
            folder,
            name_hint,
        } = &start
        {
            let gone = self.keep_invitation(&mut state, &id, name_hint, folder.clone())?;
            // Listed before the lock goes, so that no look takes the new entry for an orphan.
            self.spawn_invitation(&mut self.pairings(), id.clone(), true);
            drop(changes);
            self.tell_gone(gone);
            return Ok(id);
        }
        drop(changes);
        let (core, task_id) = (self.clone(), id.clone());
        // Held over the spawn, so that the task cannot end before it is listed.
        let mut pairings = self.pairings();
        let task = self.inner.aside.asked(async move {
            let paired = Box::pin(core.pair(&task_id, start, grant, &state)).await;
            core.pairings().remove(&task_id);
            core.show(
                &task_id,
                match paired {
                    Ok(name) => PairingStep::Paired { name },
                    Err(error) => PairingStep::Failed(PairFailure::from(&error)),
                },
            );
        });
        let running = Running {
            confirm: None,
            peer: None,
            task,
        };
        pairings.insert(id.clone(), running);
        Ok(id)
    }

    /// The user's answer to [`PairingStep::Emojis`]. One for a pairing that is over says that it failed,
    /// so that no question stays up that nobody waits for. One before the question is not kept for it:
    /// nobody has compared anything.
    pub fn pair_confirm(&self, id: &str, accepted: bool) {
        // None: nothing is listed. An early or a second answer finds no sender and says nothing.
        // One listed whose session has just ended says by itself how.
        let listed = self.pairings().get_mut(id).map(|running| {
            let confirm = running.confirm.take();
            // One that cannot be kept is a no, while the other side can still hear it: else it would keep the pair.
            let accepted = accepted && !self.other_kind(running);
            let _ = confirm.map(|confirm| confirm.send(accepted));
        });
        if listed.is_none() {
            self.show(id, PairingStep::Failed(PairFailure::Other));
        }
    }

    /// Whether the peer of `running` is here as the other kind, one's own or a person's. What is left of a pair
    /// that is over does not count.
    fn other_kind(&self, running: &Running) -> bool {
        let (Some((peer, person)), Ok(state)) = (running.peer, self.inner.store.load()) else {
            return false;
        };
        let peer = hex::encode(peer);
        let mut held = state.devices.iter().filter(|d| !d.ended_by_peer);
        held.any(|d| d.identity == peer && d.is_own() == person)
    }

    /// Why the pairing `id` failed, as its user is to know: the no of either side comes of what is here.
    fn refusal(&self, id: &str, error: Error) -> Error {
        let other = self.pairings().get(id).is_some_and(|r| self.other_kind(r));
        if other { Error::Already } else { error }
    }

    /// Where the answer to the question of `id`, shown next, comes. It is about `peer`, as a `person` or not.
    fn question(&self, id: &str, peer: Option<PublicKey>, person: bool) -> oneshot::Receiver<bool> {
        let (confirm, answer) = oneshot::channel();
        if let Some(running) = self.pairings().get_mut(id) {
            running.confirm = Some(confirm);
            running.peer = peer.map(|peer| (peer, person));
        }
        answer
    }

    /// Ends a pairing: its channel closes and nothing is stored.
    pub fn pair_cancel(&self, id: &str) {
        if let Some(running) = self.pairings().remove(id) {
            running.task.abort();
        }
        self.burn(id);
    }

    /// Ends every pairing's task; the invitations by link stay listed, the others have failed.
    pub(crate) async fn end_pairings(&self) {
        let (ended, mut tasks) = {
            let mut pairings = self.pairings();
            let ended: Vec<_> = pairings.drain().collect();
            (ended, self.inner.aside.take_asked())
        };
        // Awaited: one may be saving right now.
        tasks.shutdown().await;
        let kept = self.inner.store.load().unwrap_or_default().invitations;
        for (id, _) in ended {
            if !kept.iter().any(|i| i.id == id) {
                self.show(&id, PairingStep::Failed(PairFailure::Other));
            }
        }
    }

    fn pairings(&self) -> MutexGuard<'_, std::collections::HashMap<String, Running>> {
        let pairings = self.inner.pairings.lock();
        pairings.unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn home(&self) -> Home {
        Home {
            dir: self.inner.options.home.clone(),
            store: self.inner.store.clone(),
        }
    }

    fn show(&self, id: &str, step: PairingStep) {
        let id = id.to_owned();
        self.inner
            .options
            .events
            .on_event(Event::Pairing { id, step });
    }

    /// One pairing from its start to the stored pair; returns the peer's name.
    async fn pair(
        &self,
        id: &str,
        start: PairStart,
        grant: Option<Grant>,
        state: &State,
    ) -> Result<String, Error> {
        let local = card::local(state, state::now())?;
        let mut used = self.home().used();
        let person = start.person();
        // The peer is told of a folder only; what this side keeps says the inbox too.
        let mut stored = Stored {
            grant: None,
            label: String::new(),
            invitation: false,
            issued: local.send_token,
            card_told: local.card.seq,
        };
        if let PairStart::InvitePerson { name_hint, .. } = &start {
            let folder = grant.as_ref().map(|g| g.folder);
            stored.grant = Some(state::Grant { folder });
            stored.label.clone_from(name_hint);
        }
        let met = Box::pin(self.meet(id, start, grant, state, local, &mut used));
        let (mut ws, session) = met.await?;
        channel::wait_peer(&mut ws).await?;
        self.exchange(id, ws, session, used, person, stored).await
    }

    /// The pairing with the peer that is on `ws`, up to the stored pair; returns the peer's name.
    async fn exchange(
        &self,
        id: &str,
        ws: Ws,
        mut session: PairingSession,
        used: Used,
        person: bool,
        stored: Stored,
    ) -> Result<String, Error> {
        let step = session.peer_joined(state::now(), &used);
        let show = |step| self.show(id, step);
        let ask = |peer| self.question(id, peer, person);
        match session::pump(ws, &mut session, used, step, person, show, ask).await {
            Ok(outcome) => self.store_pair(id, &outcome, stored).await,
            Err(error) => {
                if let Some(outcome) = session.unanswered() {
                    self.keep_half(outcome, &stored).await;
                }
                Err(self.refusal(id, error))
            }
        }
    }

    /// The session and its open channel, after showing the link or code if this side makes it.
    async fn meet(
        &self,
        id: &str,
        start: PairStart,
        grant: Option<Grant>,
        state: &State,
        local: hf_pairing::Local,
        used: &mut impl UsedInvites,
    ) -> Result<(Ws, PairingSession), Error> {
        let now = state::now();
        Ok(match start {
            PairStart::InviteOwnQr => {
                let relay = relay_of(state)?.url;
                let by = Rendezvous::Invite { relay };
                let made = PairingSession::invite_own(local, by, now);
                self.show_link(id, state, made.map_err(Error::Pair)?.0)
                    .await?
            }
            PairStart::InviteOwnCode => {
                let (ws, by) = self.show_code(id, state).await?;
                let made = PairingSession::invite_own(local, by, now);
                (ws, made.map_err(Error::Pair)?.0)
            }
            PairStart::InvitePerson {
                by: InviteBy::Code, ..
            } => {
                let (ws, by) = self.show_code(id, state).await?;
                let made = PairingSession::invite_person(local, by, None, now);
                (ws, made.map_err(Error::Pair)?.0)
            }
            // A link is kept and has its own task: what is left is a QR code.
            PairStart::InvitePerson { .. } => {
                // Made here because `invite_person` gives a QR code the life of a link.
                let invite = Invite {
                    relay: relay_of(state)?.url,
                    nameplate: random::bytes()?,
                    psk: random::bytes()?,
                    expires: now + QR_LIFE,
                    kind: if grant.is_some() { 3 } else { 2 },
                    ..Invite::default()
                };
                let made = PairingSession::resume(local, invite, grant, now, used);
                self.show_link(id, state, made.map_err(Error::Pair)?.0)
                    .await?
            }
            PairStart::JoinLink { link, scanned } => {
                let input = Join::Link {
                    link: &link,
                    from_camera: scanned,
                };
                let (session, _) =
                    PairingSession::join(local, input, now, used).map_err(Error::Pair)?;
                let invite = Invite::from_link(&link)?;
                let path = format!("/v1/pair/{}", invite.channel());
                let relay = relay_for(state, &invite.relay);
                (channel::connect(&relay, &path).await?, session)
            }
            PairStart::JoinCode(code) => {
                join_code(&code, Relation::Own, state, local, used).await?
            }
            PairStart::JoinPersonCode(code) => {
                join_code(&code, Relation::Person, state, local, used).await?
            }
        })
    }

    /// Shows the link of the invite `session` made and opens its channel.
    async fn show_link(
        &self,
        id: &str,
        state: &State,
        session: PairingSession,
    ) -> Result<(Ws, PairingSession), Error> {
        let invite = session
            .invite_to_show()
            .ok_or_else(|| Error::Usage("no invitation to show".into()))?;
        self.show(id, PairingStep::ShowLink(invite.to_link()));
        let path = format!("/v1/pair/{}", invite.channel());
        Ok((channel::connect(&relay_of(state)?, &path).await?, session))
    }

    /// Opens a channel with a code and shows it.
    async fn show_code(&self, id: &str, state: &State) -> Result<(Ws, Rendezvous), Error> {
        let mut ws = channel::connect(&relay_of(state)?, "/v1/pair/code").await?;
        let code = new_code(&channel::allocated(&mut ws).await?)?;
        self.show(id, PairingStep::ShowCode(code.to_string()));
        Ok((ws, Rendezvous::Code(code)))
    }
}

/// The folder an invitation of a person gives.
fn grant_of(by: InviteBy, folder: Option<&str>, state: &State) -> Result<Option<Grant>, Error> {
    let Some(id) = folder else {
        return Ok(None);
    };
    if by == InviteBy::Code {
        return Err(Error::Usage("a code does not invite to a folder".into()));
    }
    let folder = state.folders.iter().find(|f| f.id == *id);
    let folder = folder.ok_or_else(|| Error::Usage(format!("no folder with id {id}")))?;
    let id = hex::decode(id)?.try_into();
    Ok(Some(Grant {
        folder: id.map_err(|_| Error::Usage("invalid folder id".into()))?,
        label: folder.label.clone(),
        ..Grant::default()
    }))
}

/// The session and its open channel of a typed code, whose user said what it pairs.
async fn join_code(
    code: &str,
    relation: Relation,
    state: &State,
    local: hf_pairing::Local,
    used: &mut impl UsedInvites,
) -> Result<(Ws, PairingSession), Error> {
    let input = Join::Code { code, relation };
    let made = PairingSession::join(local, input, state::now(), used);
    let (session, _) = made.map_err(Error::Pair)?;
    let path = format!("/v1/pair/{}", PairCode::parse(code)?.nameplate());
    Ok((channel::connect(&relay_of(state)?, &path).await?, session))
}

/// This device's relay, or the line that says which command makes one.
fn relay_of(state: &State) -> Result<Relay, Error> {
    state
        .relay
        .clone()
        .ok_or_else(|| Error::Usage("set a relay first: `hf-cli relay set <url>`".into()))
}

/// The relay an invite names, with this device's `dev` and pinned certificate.
fn relay_for(state: &State, url: &str) -> Relay {
    let own = state.relay.clone().unwrap_or_default();
    Relay {
        url: url.to_owned(),
        dev: own.dev,
        pin_cert: own.pin_cert,
    }
}
