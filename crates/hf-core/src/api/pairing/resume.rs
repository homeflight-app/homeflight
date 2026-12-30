//! The task of a link invitation: it holds the invite's channel until its person comes, reconnecting by
//! itself (wire §9.2 rule 6), and takes it up again after a restart.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::pin::{Pin, pin};
use std::time::{Duration, Instant};

use hf_pairing::{PairingSession, Reason};
use hf_proto::pairing::Invite;
use tokio::sync::futures::Notified;

use super::{Core, InviteBy, PairFailure, PairingStep, Running, Stored, grant_of};
use crate::card;
use crate::channel::LONE;
use crate::error::Error;
use crate::invitations::StoredInvitation;
use crate::state::{self, Store};

const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_mins(5);
/// A connection that lasted this long was not failing: the next one starts over from [`RETRY_MIN`].
const HELD: Duration = Duration::from_mins(1);
/// How long a connection that was open when a notice came has to show that the person is there.
const HEARD: Duration = Duration::from_secs(3);
/// The most the pair watch delays the link; one that takes longer is posted again after it.
const WATCH_FIRST: Duration = Duration::from_secs(2);
/// The most a later post of the pair watch delays the channel.
const WATCH_AGAIN: Duration = Duration::from_secs(15);

impl Core {
    /// Takes up every invitation that still waits; drops and tells of those that ended.
    pub(crate) async fn keep_inviting(&self) {
        let gone = {
            let _changes = self.inner.changes.lock().await;
            let Ok(mut state) = self.inner.store.load() else {
                return;
            };
            let before = state.invitations.len();
            let gone = self.prune(&mut state);
            if state.invitations.len() < before && self.inner.store.save(&state).is_err() {
                return;
            }
            let mut pairings = self.pairings();
            for invitation in state.invitations {
                self.spawn_invitation(&mut pairings, invitation.id, false);
            }
            gone
        };
        self.tell_gone(gone);
    }

    /// Starts the task of the invitation `id` unless it has one; `fresh` for one whose link is not shown.
    pub(super) fn spawn_invitation(
        &self,
        pairings: &mut HashMap<String, Running>,
        id: String,
        fresh: bool,
    ) {
        let Entry::Vacant(free) = pairings.entry(id.clone()) else {
            return;
        };
        let core = self.clone();
        let task = self.inner.aside.asked(async move {
            let ended = Box::pin(core.invite(&id, fresh)).await;
            core.pairings().remove(&id);
            let step = match ended {
                None => return,
                Some(Ok(name)) => PairingStep::Paired { name },
                Some(Err(error)) => PairingStep::Failed(PairFailure::from(&error)),
            };
            core.show(&id, step);
        });
        free.insert(Running {
            confirm: None,
            peer: None,
            task,
        });
    }

    /// How the invitation ended; `None` when it is no longer listed.
    async fn invite(&self, id: &str, fresh: bool) -> Option<Result<String, Error>> {
        let mut posted = false;
        if fresh {
            match self.show_invitation(id).await {
                Ok(watched) => posted = watched,
                Err(error) => {
                    self.drop_invitation(id).await;
                    return Some(Err(error));
                }
            }
        }
        let mut wait = RETRY_MIN;
        loop {
            // Made before anything is awaited, so that a notice that comes meanwhile is not lost.
            let mut woken = pin!(self.inner.invited.notified());
            let state = self.inner.store.load();
            let invitations = state.map(|s| s.invitations).unwrap_or_default();
            let kept = invitations.into_iter().find(|i| i.id == id)?;
            let used = self.home().used();
            let invite = kept.invite();
            let Some(invite) = invite.filter(|_| !kept.used(&used)) else {
                self.drop_invitation(id).await;
                return Some(Err(Error::Pair(Reason::InviteUsed)));
            };
            let left = kept.expires.saturating_sub(state::now());
            if left == 0 {
                self.drop_invitation(id).await;
                return Some(Err(Error::Pair(Reason::InviteExpired)));
            }
            if !posted {
                self.watch_invitation(&kept, &invite, WATCH_AGAIN).await;
            }
            let started = Instant::now();
            let met = self.meet_invited(&kept, invite.clone(), woken.as_mut());
            match Box::pin(met).await {
                Ok(Some(name)) => return Some(Ok(name)),
                // A notice said the link was opened: connect again at once.
                Ok(None) => {
                    (posted, wait) = (true, RETRY_MIN);
                    continue;
                }
                // The invite was answered, so it is dead. Anything before that leaves it good.
                Err(error) if kept.used(&used) => {
                    self.drop_invitation(id).await;
                    return Some(Err(error));
                }
                // The relay drops the watch once a second participant connects.
                Err(_) => posted = self.watch_invitation(&kept, &invite, WATCH_AGAIN).await,
            }
            if started.elapsed() >= HELD {
                wait = RETRY_MIN;
            }
            tokio::select! {
                () = tokio::time::sleep(wait.min(Duration::from_secs(left))) => {
                    wait = (wait * 2).min(RETRY_MAX);
                }
                () = woken => wait = RETRY_MIN,
            }
        }
    }

    /// Posts the pair watch, waiting at most `limit`; whether it is posted. A watch is an extra: a
    /// device that posts none, or a relay that does not take it, changes nothing else.
    async fn watch_invitation(
        &self,
        kept: &StoredInvitation,
        invite: &Invite,
        limit: Duration,
    ) -> bool {
        let posting = Box::pin(self.post_pair_watch(kept, invite));
        let posted = tokio::time::timeout(limit, posting).await;
        matches!(posted, Ok(Ok(())))
    }

    /// Posts the watch, marks the entry as shown, on the disk first, and shows the link; returns
    /// whether the watch is posted.
    async fn show_invitation(&self, id: &str) -> Result<bool, Error> {
        let state = self.inner.store.load()?;
        let kept = state.invitations.iter().find(|i| i.id == id);
        let posted = match kept.and_then(|k| Some((k, k.invite()?))) {
            // Before the link is shown: the first watch of a nameplate wins.
            Some((kept, invite)) => self.watch_invitation(kept, &invite, WATCH_FIRST).await,
            None => false,
        };
        let link = {
            let _changes = self.inner.changes.lock().await;
            let mut state = self.inner.store.load()?;
            let kept = state.invitations.iter_mut().find(|i| i.id == id);
            let kept = kept.ok_or_else(|| Error::Usage("the invitation is gone".into()))?;
            kept.shown = true;
            let link = kept.link.to_string();
            self.inner.store.save(&state)?;
            link
        };
        self.show(id, PairingStep::ShowLink(link));
        Ok(posted)
    }

    /// One connection to the invite's channel, to the stored pair if the person comes; `None` when
    /// `woken` ends the wait for them. The relay closes the channel for good when one of two leaves, so a
    /// connection that may be the second is not dropped: not while it is made, nor as soon as it is.
    async fn meet_invited<'a>(
        &'a self,
        kept: &StoredInvitation,
        invite: Invite,
        mut woken: Pin<&mut Notified<'a>>,
    ) -> Result<Option<String>, Error> {
        let state = {
            let _changes = self.inner.changes.lock().await;
            self.home().prepare()?
        };
        let local = card::local(&state, state::now())?;
        let (issued, card_told) = (local.send_token, local.card.seq);
        let grant = grant_of(InviteBy::Link, kept.folder.as_deref(), &state)?;
        let given = state::Grant {
            folder: grant.as_ref().map(|g| g.folder),
        };
        let used = self.home().used();
        let target = invite.clone();
        let now = state::now();
        let made = PairingSession::resume(local, invite, grant, now, &used);
        let session = made.map_err(Error::Pair)?.0;
        let lone = Duration::from_secs(kept.expires.saturating_sub(now).min(LONE.as_secs()));
        let met = tokio::time::timeout(lone, async {
            let mut ws = self.invite_channel(&state, kept, &target).await?;
            // A notice older than the connection says nothing about it.
            woken.set(self.inner.invited.notified());
            let dead = async {
                woken.await;
                tokio::time::sleep(HEARD).await;
            };
            tokio::select! {
                there = crate::channel::wait_peer(&mut ws) => there.map(|()| Some(ws)),
                () = dead => Ok(None),
            }
        });
        let empty = |_| Error::Ws("the channel stayed empty".into());
        let Some(ws) = met.await.map_err(empty)?? else {
            return Ok(None);
        };
        let stored = Stored {
            grant: Some(given),
            label: kept.name_hint.to_string(),
            invitation: true,
            issued,
            card_told,
        };
        let name = self.exchange(&kept.id, ws, session, used, true, stored);
        name.await.map(Some)
    }
}
