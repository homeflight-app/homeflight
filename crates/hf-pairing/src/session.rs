//! The session: starting as inviter or joiner, driving the handshake, cutting `pair-transport` items into
//! fragments and joining them, and the deadlines of §9.7.

use hf_crypto::pairing::{Inviter, Joiner, Timeouts};
use hf_proto::common::Id16;
use hf_proto::pairing::{
    Grant, Invite, PairCode, PairFragment, PairMsg, PairTransport, Reassembly, Role,
};

use crate::exchange::Received;
use crate::{Error, Event, Local, Outcome, Reason, Relation, Step, UsedInvites};

pub(crate) enum Crypto {
    Inviter(Inviter),
    Joiner(Joiner),
}

/// How the peer is met, until it joins the channel (§9.3 rule 3).
pub(crate) enum Pending {
    /// A typed code: SPAKE2 runs here, so its first message waits for the peer too.
    Code(PairCode),
    /// A scanned or opened invite, or one this side made.
    Invite(Invite),
}

impl Pending {
    fn invite(&self) -> Option<Invite> {
        match self {
            Pending::Invite(i) => Some(i.clone()),
            Pending::Code(_) => None,
        }
    }
}

/// Where the exchange is (§9.5).
pub(crate) enum Phase {
    /// Before the peer joins: nothing is sent and no step clock runs (§9.3 rule 3).
    Waiting(Pending),
    Handshake,
    /// The two `pair-payload` are in; waiting for the users' `pair-done` (§9.5 rule 4).
    Confirm {
        peer: Box<Received>,
        mine: Option<bool>,
        theirs: bool,
    },
    Over,
}

macro_rules! both {
    ($c:expr, $s:ident => $e:expr) => {
        match $c {
            Crypto::Inviter($s) => $e,
            Crypto::Joiner($s) => $e,
        }
    };
}

/// One pairing, on either side. See the crate documentation.
///
/// Every `now` is Unix time: the invite's expiry, the card's prekey and the add's `at` are compared with
/// it, and so are the deadlines, which a clock set back lengthens.
pub struct PairingSession {
    pub(crate) local: Local,
    pub(crate) relation: Relation,
    pub(crate) role: Role,
    /// Made when the peer joins, so that its own step clock starts there.
    crypto: Option<Crypto>,
    /// The invite of a QR code or link: made here on the inviter, opened on the joiner.
    pub(crate) invite: Option<Invite>,
    /// The inviter's folder grant (kind 3).
    pub(crate) grant: Option<Grant>,
    /// Chosen by the inviter at the start; taken from the inviter's payload on the joiner.
    pub(crate) relation_id: Id16,
    reassembly: Reassembly,
    emojis_shown: bool,
    pub(crate) phase: Phase,
    started: u64,
    last: u64,
    /// What this side's user said yes to, until the peer answers.
    pub(crate) given: Option<Outcome>,
}

pub(crate) fn internal<E>(_: E) -> Reason {
    Reason::Internal
}

/// Stores `invite` as used, once: what follows is its one message 2 or message 3 (§9.2 rule 4).
fn use_up(invite: &Invite, used: &mut impl UsedInvites) -> Result<(), Reason> {
    if used.is_used(&invite.nameplate) {
        return Err(Reason::InviteUsed);
    }
    used.mark_used(&invite.nameplate).map_err(internal)
}

impl PairingSession {
    pub(crate) fn new(
        local: Local,
        relation: Relation,
        role: Role,
        pending: Pending,
        now: u64,
    ) -> Self {
        let invite = pending.invite();
        PairingSession {
            local,
            relation,
            role,
            crypto: None,
            invite,
            grant: None,
            relation_id: Id16::default(),
            reassembly: Reassembly::default(),
            emojis_shown: false,
            phase: Phase::Waiting(pending),
            started: now,
            last: now,
            given: None,
        }
    }

    /// The peer has joined the channel: the relay's `[2, {}]` frame (§9.3 rule 3). The step clocks start
    /// here, and so does this side's first message, which is not sent into a channel that does not forward
    /// yet. It does not spend a joiner's invite: the inviter may be asleep, its channel still open.
    pub fn peer_joined(&mut self, now: u64, used: &impl UsedInvites) -> Step {
        let Phase::Waiting(pending) = &self.phase else {
            return Step::default();
        };
        self.started = now;
        self.last = now;
        let spent = |i: &Invite| self.role == Role::Joiner && used.is_used(&i.nameplate);
        let started = if self.invite.as_ref().is_some_and(spent) {
            Err(Reason::InviteUsed)
        } else {
            Self::start(self.role, pending, now)
        };
        match started {
            Ok((crypto, first)) => {
                self.crypto = Some(crypto);
                self.phase = Phase::Handshake;
                Step {
                    send: first.into_iter().collect(),
                    events: Vec::new(),
                }
            }
            Err(reason) => self.end(Err(reason), Step::default()),
        }
    }

    fn start(role: Role, pending: &Pending, now: u64) -> Result<(Crypto, Option<PairMsg>), Reason> {
        let t = Timeouts::default();
        match (role, pending) {
            (Role::Inviter, Pending::Code(code)) => {
                let (c, first) = Inviter::with_code(code, now, t).map_err(internal)?;
                Ok((Crypto::Inviter(c), Some(first)))
            }
            (Role::Joiner, Pending::Code(code)) => {
                let (c, first) = Joiner::with_code(code, now, t).map_err(internal)?;
                Ok((Crypto::Joiner(c), Some(first)))
            }
            (Role::Inviter, Pending::Invite(invite)) => {
                let c = Inviter::with_invite(invite, false, now, t).map_err(internal)?;
                Ok((Crypto::Inviter(c), None))
            }
            (Role::Joiner, Pending::Invite(invite)) => {
                let (c, first) = Joiner::with_invite(invite, now, t).map_err(internal)?;
                Ok((Crypto::Joiner(c), Some(first)))
            }
        }
    }

    /// Takes a `pair-msg` from the peer. Ignored until [`Self::peer_joined`].
    pub fn handle(&mut self, msg: &PairMsg, now: u64, used: &mut impl UsedInvites) -> Step {
        if self.over() || self.crypto.is_none() {
            return Step::default();
        }
        if now > self.deadline() {
            return self.end(Err(Reason::Timeout), Step::default());
        }
        let mut step = Step::default();
        let result = self.receive(msg, now, used, &mut step);
        self.last = now;
        self.end(result, step)
    }

    /// The user's answer to [`Event::NeedConfirm`]. Ignored before that event or once answered.
    pub fn confirm(&mut self, accepted: bool, now: u64) -> Step {
        let Phase::Confirm { mine, .. } = &self.phase else {
            return Step::default();
        };
        if mine.is_some() {
            return Step::default();
        }
        if now > self.deadline() {
            return self.end(Err(Reason::Timeout), Step::default());
        }
        let mut step = Step::default();
        let result = self.answer(accepted, now, &mut step);
        self.last = now;
        self.end(result, step)
    }

    /// The identity key of the peer, from [`Event::NeedConfirm`] until the pairing is over.
    #[must_use]
    pub fn peer(&self) -> Option<hf_proto::common::PublicKey> {
        match &self.phase {
            Phase::Confirm { peer, .. } => Some(peer.peer.card.identity),
            _ => None,
        }
    }

    /// The pair this side's user said yes to, once the session failed with no answer of the peer. It may have
    /// it: its yes may be what was lost (§9.5 rule 4).
    #[must_use]
    pub fn unanswered(&self) -> Option<&Outcome> {
        self.given.as_ref()
    }

    /// When nothing came by [`Self::deadline`]: the session fails.
    pub fn tick(&mut self, now: u64) -> Step {
        if self.over() || now <= self.deadline() {
            return Step::default();
        }
        self.end(Err(Reason::Timeout), Step::default())
    }

    /// The channel closed: the relay's `[4, …]` frame or the WebSocket close. As if the peer had stopped
    /// answering.
    pub fn closed(&mut self, now: u64) -> Step {
        if self.over() {
            return Step::default();
        }
        self.last = now;
        self.end(Err(Reason::Timeout), Step::default())
    }

    /// The time by which the peer's next message must arrive: the invite's expiry before the peer joins
    /// (the relay closes a channel that never had two participants, §9.3 rule 3), then one step of 60 s
    /// after the last message within the channel's 10 minutes from the joining, and while either user has
    /// yet to confirm the channel's end (§9.7).
    #[must_use]
    pub fn deadline(&self) -> u64 {
        let t = Timeouts::default();
        match &self.phase {
            Phase::Waiting(_) => self.invite.as_ref().map_or(u64::MAX, |i| i.expires),
            Phase::Confirm { .. } => self.started.saturating_add(t.channel),
            _ => self
                .started
                .saturating_add(t.channel)
                .min(self.last.saturating_add(t.step)),
        }
    }

    fn over(&self) -> bool {
        matches!(self.phase, Phase::Over)
    }

    pub(crate) fn crypto(&mut self) -> Result<&mut Crypto, Reason> {
        self.crypto.as_mut().ok_or(Reason::Internal)
    }

    fn end(&mut self, result: Result<(), Reason>, mut step: Step) -> Step {
        let Err(reason) = result else {
            return step;
        };
        // The reasons both users must learn about keep what is queued: the joiner's payload, which carries
        // its own view of the relation, and the `pair-done` false that says why (§9.5 rules 1 to 4).
        let shared = matches!(reason, Reason::Declined | Reason::RelationMismatch);
        if !shared {
            step.send.clear();
        }
        if reason != Reason::Timeout {
            self.given = None;
        }
        self.phase = Phase::Over;
        step.events.push(Event::Failed(reason));
        step
    }

    fn receive(
        &mut self,
        msg: &PairMsg,
        now: u64,
        used: &mut impl UsedInvites,
        step: &mut Step,
    ) -> Result<(), Reason> {
        let crypto_failed = |e: Error| match e {
            Error::Expired => Reason::Timeout,
            _ => Reason::Handshake,
        };
        if let PairMsg::Transport(_) = msg {
            let mut crypto = self.crypto.take().ok_or(Reason::Internal)?;
            let plain = both!(&mut crypto, c => c.decrypt(msg, now)).map_err(crypto_failed)?;
            self.crypto = Some(crypto);
            self.confirmed(now, step)?;
            let piece = PairFragment::decode(&plain).map_err(|_| Reason::Peer)?;
            return match self.reassembly.push(&piece).map_err(|_| Reason::Peer)? {
                Some(item) => {
                    let item = PairTransport::decode(&item).map_err(|_| Reason::Peer)?;
                    self.on_item(item, now, step)
                }
                None => Ok(()),
            };
        }
        let mut crypto = self.crypto.take().ok_or(Reason::Internal)?;
        let reply = both!(&mut crypto, c => c.handle(msg, now)).map_err(crypto_failed)?;
        self.crypto = Some(crypto);
        if let Some(reply) = reply {
            // Message 2 of an invite, or the joiner's message 3: it is dead on this side before it leaves
            // (§9.2 rule 4). Nobody learns the pictures from less, so each side shows them once per invite.
            if let (Some(invite), PairMsg::Handshake(_)) = (&self.invite, &reply) {
                use_up(invite, used)?;
            }
            step.send.push(reply);
        }
        self.confirmed(now, step)
    }

    /// Once the peer is confirmed: the emojis, and the inviter's payload (§9.5 rule 1).
    fn confirmed(&mut self, now: u64, step: &mut Step) -> Result<(), Reason> {
        if self.emojis_shown {
            return Ok(());
        }
        let emojis = both!(self.crypto()?, c => c.emojis());
        let Some(emojis) = emojis else {
            return Ok(());
        };
        self.emojis_shown = true;
        step.events.push(Event::ShowEmojis(emojis));
        if self.role == Role::Inviter {
            self.send_payload(now, step)?;
        }
        Ok(())
    }

    /// `item` encoded, cut into fragments, each in a transport message (§9.5 rule 7).
    pub(crate) fn send_item(
        &mut self,
        item: &PairTransport,
        now: u64,
        step: &mut Step,
    ) -> Result<(), Reason> {
        for piece in PairFragment::split(&item.encode()) {
            let msg = both!(self.crypto()?, c => c.encrypt(&piece.encode(), now));
            step.send.push(msg.map_err(internal)?);
        }
        Ok(())
    }

    pub(crate) fn binding(&mut self) -> Result<hf_proto::common::Signature, Reason> {
        let Self { local, crypto, .. } = self;
        let crypto = crypto.as_mut().ok_or(Reason::Internal)?;
        both!(crypto, c => c.bind(&local.identity)).ok_or(Reason::Internal)
    }

    pub(crate) fn peer_binding_ok(
        &mut self,
        identity: &hf_proto::common::PublicKey,
        sig: &hf_proto::common::Signature,
    ) -> bool {
        self.crypto
            .as_mut()
            .is_some_and(|crypto| both!(crypto, c => c.verify_peer_binding(identity, sig)))
    }
}
