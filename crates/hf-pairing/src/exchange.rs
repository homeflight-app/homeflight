//! The exchange after the handshake (wire.md §9.5): `pair-payload` and `pair-done` both ways.

use hf_crypto::verify;
use hf_proto::pairing::{PairDone, PairPayload, PairTransport, Role};

use crate::session::{PairingSession, Phase};
use crate::{Event, Outcome, Peer, Reason, Relation, Step};

/// The peer's verified payload.
#[derive(Clone)]
pub(crate) struct Received {
    pub(crate) peer: Peer,
    grant: Option<hf_proto::pairing::Grant>,
}

fn relation_type(r: Relation) -> u64 {
    match r {
        Relation::Own => 1,
        Relation::Person => 2,
    }
}

impl PairingSession {
    pub(crate) fn send_payload(&mut self, now: u64, step: &mut Step) -> Result<(), Reason> {
        let payload = PairPayload {
            card: self.local.card.signed().clone(),
            binding: self.binding()?,
            relation_type: relation_type(self.relation),
            relation: self.relation_id,
            send_token: self.local.send_token,
            wake_tokens: self.local.wake_tokens.clone(),
            grant: self.grant.clone(),
            ..PairPayload::default()
        };
        self.send_item(&PairTransport::Payload(Box::new(payload)), now, step)
    }

    pub(crate) fn on_item(
        &mut self,
        item: PairTransport,
        now: u64,
        step: &mut Step,
    ) -> Result<(), Reason> {
        match item {
            PairTransport::Payload(p) if matches!(self.phase, Phase::Handshake) => {
                self.on_payload(*p, now, step)
            }
            PairTransport::Done(d) => self.on_done(&d, now, step),
            PairTransport::Payload(_) => Err(Reason::Peer),
        }
    }

    fn on_payload(&mut self, p: PairPayload, now: u64, step: &mut Step) -> Result<(), Reason> {
        let card = verify::card(p.card, now).map_err(|_| Reason::Peer)?;
        // The inviter grants a folder to a person and to nobody else: the grant is the inviter's, and it
        // goes with an invite of kind 3 (§9.2 rule 1).
        let grant_wrong = match self.role {
            Role::Joiner => p.grant.is_some() != (self.invite_kind() == 3),
            Role::Inviter => p.grant.is_some(),
        };
        if card.identity == self.local.card.identity
            || !self.peer_binding_ok(&card.identity, &p.binding)
            || grant_wrong
        {
            return Err(Reason::Peer);
        }
        // The relation id is the inviter's; the joiner repeats it, before it answers (rule 5).
        if self.role == Role::Joiner {
            self.relation_id = p.relation;
        } else if p.relation != self.relation_id {
            return Err(Reason::Peer);
        }
        let peer = Peer {
            card,
            relation: p.relation,
            send_token: p.send_token,
            wake_tokens: p.wake_tokens.unwrap_or_default(),
        };
        self.phase = Phase::Confirm {
            peer: Box::new(Received {
                peer,
                grant: p.grant,
            }),
            mine: None,
            theirs: false,
        };
        // The joiner answers before it applies its own checks, which need no peer content (rule 1), so
        // that both sides abort for the same reason (§9.5 rule 3).
        if self.role == Role::Joiner {
            self.send_payload(now, step)?;
        }
        if p.relation_type != relation_type(self.relation) {
            return Err(Reason::RelationMismatch);
        }
        let received = self.received_peer()?;
        step.events.push(Event::NeedConfirm {
            name: received.peer.card.name.clone(),
            platform: received.peer.card.shown_platform(),
        });
        Ok(())
    }

    fn received_peer(&self) -> Result<&Received, Reason> {
        match &self.phase {
            Phase::Confirm { peer, .. } => Ok(peer),
            _ => Err(Reason::Internal),
        }
    }

    pub(crate) fn answer(
        &mut self,
        accepted: bool,
        now: u64,
        step: &mut Step,
    ) -> Result<(), Reason> {
        let Phase::Confirm { mine, peer, .. } = &mut self.phase else {
            return Err(Reason::Internal);
        };
        *mine = Some(accepted);
        self.given = accepted.then(|| Outcome::Paired {
            peer: peer.peer.clone(),
            relation: self.relation,
            grant: peer.grant.clone(),
        });
        let done = PairDone {
            accepted,
            ..PairDone::default()
        };
        self.send_item(&PairTransport::Done(done), now, step)?;
        if !accepted {
            return Err(Reason::Declined);
        }
        self.proceed(step);
        Ok(())
    }

    fn on_done(&mut self, d: &PairDone, _now: u64, step: &mut Step) -> Result<(), Reason> {
        let Phase::Confirm { theirs, .. } = &mut self.phase else {
            return Err(Reason::Peer);
        };
        if *theirs {
            return Err(Reason::Peer);
        }
        if !d.accepted {
            return Err(Reason::PeerDeclined);
        }
        *theirs = true;
        self.proceed(step);
        Ok(())
    }

    /// After both `pair-done` say true, the pairing is complete.
    fn proceed(&mut self, step: &mut Step) {
        if !matches!(self.phase, Phase::Confirm { theirs: true, .. }) {
            return;
        }
        if let Some(outcome) = self.given.take() {
            step.events.push(Event::Done(Box::new(outcome)));
            self.phase = Phase::Over;
        }
    }
}
