//! `Core::forecast`: what will happen with a send, asked before it is made.

use std::time::Duration;

use futures_util::future::{join, join_all};
use hf_delivery::{
    GuardianState, PlanInput, Presence, Recipient, RelayCaps, SendState, SenderContext, SenderKind,
    TargetKind, WaitReason,
};
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::limits::RELATION_WAKE_TOKEN_LIFE;

use super::send::{destination, device_of};
use super::{Core, Phrase, Platform};
use crate::card::GUARDS;
use crate::error::Error;
use crate::guardian::{guardian_card, persons};
use crate::names;
use crate::peer::{self, Peer};
use crate::pipe;
use crate::push::registration;
use crate::state::{self, Device, State, Store};

/// The longest the connections and the relay are waited for, in all: a forecast is asked while the user watches.
const PRESENCE_WAIT: Duration = Duration::from_secs(3);

/// Features of a card (§3.3 key 5): files, and notifications shown in the background.
pub(super) const FILES: u64 = 1;
const BACKGROUND: u64 = 19;

/// One that may hold a send.
pub(crate) struct Guard {
    /// Its identity, hex.
    pub(crate) identity: String,
    pub(crate) peer: Peer,
    /// It is known to take what goes to the target: only then is it named.
    pub(crate) sure: bool,
}

/// What will happen with a send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forecast {
    /// The send cannot go ahead now; the first phrase says why.
    pub blocked: bool,
    /// The main phrase first, then what else the sender needs to know.
    pub phrases: Vec<Phrase>,
}

impl Core {
    /// What a send of `bytes` to the destination `to` would do, in at most 4 s. It writes nothing.
    ///
    /// # Errors
    /// `Usage` for an unknown destination; `Proto` for its card; `Io` and `Json` for the state.
    pub async fn forecast(&self, to: &str, bytes: u64) -> Result<Forecast, Error> {
        let state = self.inner.store.load()?;
        let input = self.plan_input(&state, destination(to).0, bytes).await?;
        let plan = hf_delivery::plan::plan(&input);
        let phrases = hf_delivery::forecast(&plan, &input);
        Ok(Forecast {
            blocked: plan.blocked.is_some(),
            phrases: phrases.into_iter().map(Phrase::from).collect(),
        })
    }

    /// What `plan()` needs to know of a send of `bytes` to `device`, as it is now.
    pub(crate) async fn plan_input(
        &self,
        state: &State,
        device: &str,
        bytes: u64,
    ) -> Result<PlanInput, Error> {
        let (mut input, guards) = self.plan_guarded(state, device, bytes).await?;
        let mut sure = guards.iter().map(|guard| guard.sure);
        input.guardians.retain(|_| sure.next() == Some(true));
        Ok(input)
    }

    /// [`Core::plan_input`] with every guardian, also those not sure to take it, and who each is, in
    /// their order.
    pub(crate) async fn plan_guarded(
        &self,
        state: &State,
        device: &str,
        bytes: u64,
    ) -> Result<(PlanInput, Vec<Guard>), Error> {
        let now = state::now();
        let peer = peer::find(state, device, now)?;
        let record = peer::resolve(&state.devices, device)?;
        let card = SignedCard::decode(&hex::decode(&record.card)?)?;
        let card = card.unverified();
        let name = record.shown_name().to_owned();
        let guardians = self.guardians(state, record, &peer, now);
        let asked = join(self.presence(state, &peer, card), guardians);
        let ((presence, mut relay), guarded) = asked.await;
        let (guards, guardians) = guarded.into_iter().unzip();
        let target = pipe::target(state, &peer.prekey.identity, peer.token);
        if matches!(presence, Presence::Offline | Presence::Asleep)
            && let Ok(to) = target
            && let Some(max) = self.mailbox_offer(state, &to.origin).await
        {
            relay.mailbox = true;
            relay.mailbox_max = max;
        }
        let own = state.trusted_device(&record.identity);
        let held = own.into_iter().flat_map(|d| &d.wake_tokens);
        let held = held.map(|t| t.expires);
        // A phone with a registration can be woken with no token: one is minted then.
        let mints = registration::usable(record, now);
        let mints = mints.map(|r| r.valid_until.min(now + RELATION_WAKE_TOKEN_LIFE));
        let input = PlanInput {
            sender: SenderContext {
                kind: sender_kind(self.inner.options.platform),
                now,
            },
            recipient: recipient(card, name, !record.is_own()),
            presence,
            wake_token_expires: held.chain(mints).max(),
            guardians,
            relay,
            prekey_created: peer.prekey.created,
            total_bytes: bytes,
            first_time_with_person: false,
            direct_likely: self.direct_likely(&record.identity, &peer),
            revoked: record.ended_by_peer,
            kind_supported: supports(card, FILES),
        };
        Ok((input, guards))
    }

    /// Whether a send to `peer`, whose identity in hex is `to`, goes directly; `None` when it is not known, as
    /// before the first one. That it does not is known only while a send rests that tried it and then met the
    /// relay's limit: the queue goes on trying that one directly. A build with no direct path does not know
    /// either: it is an iPhone's extension, and the app sends directly what that leaves.
    fn direct_likely(&self, to: &str, peer: &Peer) -> Option<bool> {
        let (now, mut sent) = (state::now(), self.waiting().into_iter());
        let rests = |s: &SendState| matches!(s, SendState::Waiting(WaitReason::QuotaToday(until)) if now < *until);
        let met = sent.any(|r| device_of(&r.peer) == to && rests(&r.state));
        let straight = self.inner.moved.went_straight(&peer.prekey.identity);
        (met != straight).then_some(straight)
    }

    /// Who may hold a send to `record`, each asked whether it is connected, all at once. For an own
    /// device, the other own devices that hold for others: they hold only for own devices (§5.2 rule
    /// 1). For a person, the guardians they listed, asked and given to with the token they issued.
    async fn guardians(
        &self,
        state: &State,
        record: &Device,
        target: &Peer,
        now: u64,
    ) -> Vec<(Guard, GuardianState)> {
        let receivers = !record.is_own();
        let found: Vec<(String, Card, Peer, String)> = if receivers {
            let listed = persons::listed(state, &record.identity).into_iter();
            // One also paired here is no listed peer: its own token would be mixed with theirs.
            let listed = listed.filter(|(id, _)| state.devices.iter().all(|d| d.identity != *id));
            let found = listed.filter_map(|(id, signed)| {
                let peer = Peer::of_card(&signed, target.token, now).ok()?;
                let card = signed.unverified().clone();
                let name = names::shown(&card.name);
                Some((id, card, peer, name))
            });
            found.collect()
        } else {
            let found = state.own_devices().filter_map(|device| {
                let card = guardian_card(device)?;
                let peer = peer::find(state, &device.identity, now).ok()?;
                let name = device.shown_name().to_owned();
                Some((device.identity.clone(), card, peer, name))
            });
            found.collect()
        };
        let others = found.into_iter().filter_map(|(id, card, peer, name)| {
            let offer = card
                .guardian
                .clone()
                .filter(|_| card.features.contains(&GUARDS))?;
            // Nor one that declined: the plan would name it, and nothing is given to it.
            let refused = self.inner.queue.refused(&id, &record.identity, now);
            (peer.prekey.identity != target.prekey.identity && !refused)
                .then_some((id, card, offer, peer, name))
        });
        let asked = others.map(|(identity, card, offer, peer, name)| async move {
            let (presence, _) = self.presence(state, &peer, &card).await;
            let online = presence == Presence::Online;
            let guardian = GuardianState {
                name,
                online,
                max_bytes: offer.max_bytes,
                max_hold: offer.max_hold,
                receivers,
            };
            // A person lists the guardians that hold for them; an own one may not be paired with the target.
            let sure = receivers || (online && self.knows(state, &peer, target).await);
            let guard = Guard {
                identity,
                peer,
                sure,
            };
            (guard, guardian)
        });
        join_all(asked).await
    }

    /// Whether `peer` is connected, and what the relay offers for a send to it.
    async fn presence(&self, state: &State, peer: &Peer, card: &Card) -> (Presence, RelayCaps) {
        let mut caps = RelayCaps {
            mailbox: false,
            mailbox_max: 0,
            quota_left: None,
            quota_resets: 0,
        };
        let mut links = self.inner.links.subscribe();
        let asked = async {
            let to = pipe::target(state, &peer.prekey.identity, peer.token).ok()?;
            // Just after a start there are none yet.
            let open = links.wait_for(Option::is_some).await.ok()?.clone();
            let relay = open?.pipe_to(&to)?;
            relay.presence(&to.mailbox, &to.token).await.ok()
        };
        let presence = match tokio::time::timeout(PRESENCE_WAIT, asked).await {
            Ok(Some(Some(status))) => {
                caps.quota_left = Some(status.left);
                caps.quota_resets = status.resets;
                Presence::Online
            }
            Ok(Some(None)) if wakes(card) => Presence::Asleep,
            Ok(Some(None)) => Presence::Offline,
            Ok(None) | Err(_) => Presence::Unknown,
        };
        (presence, caps)
    }
}

fn sender_kind(platform: Platform) -> SenderKind {
    match platform {
        Platform::Linux | Platform::Windows | Platform::MacOs => SenderKind::Desktop,
        Platform::Ios | Platform::IpadOs => SenderKind::IosApp,
        Platform::Android | Platform::AndroidTablet => SenderKind::Android,
    }
}

fn recipient(card: &Card, name: String, person: bool) -> Recipient {
    Recipient {
        kind: match card.platform {
            4 | 5 => TargetKind::Ios,
            6 => TargetKind::Android,
            _ => TargetKind::Desktop,
        },
        person,
        background: card.features.contains(&BACKGROUND),
        wake: wakes(card),
        nse_budget: card.nse_budget,
        name,
    }
}

/// Whether the card takes a wake notification: APNs or FCM.
fn wakes(card: &Card) -> bool {
    matches!(card.wake, 1 | 2)
}

/// A card with no features was made before they were listed: it has files and controls.
pub(super) fn supports(card: &Card, feature: u64) -> bool {
    card.features.is_empty() || card.features.contains(&feature)
}
