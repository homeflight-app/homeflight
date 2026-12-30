//! Devices, an in-memory invite store and channel, a pump that runs two sessions, and a peer that plays
//! the other side with the invite's psk.

#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

use std::collections::{BTreeSet, VecDeque};

use hf_crypto::envelope::PrekeySecret;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_pairing::{
    Channel, Error, Event, Join, Local, Outcome, PairingSession, Relation, Rendezvous, Step,
    UsedInvites, new_code,
};
use hf_proto::common::Verified;
use hf_proto::identity::card::{Card, RelayEntry};
use hf_proto::identity::prekey::Prekey;
use hf_proto::pairing::{Grant, PairMsg};

mod fake;

#[allow(unused_imports)]
pub use fake::{Fake, inviter_with_fake, joiner_with_fake};

pub const NOW: u64 = 1_797_120_000;

/// `age.json` "pq-decrypt": one fixed prekey for every device.
const PREKEY: &str =
    "AGE-SECRET-KEY-PQ-15V3SWR34CATH7LTX0ZYZFK8LARYTLTXCC82GFYH7SPZ0YCL6MGVQ5URTE9";

pub fn key(i: usize) -> IdentityKey {
    let mut seed = [9u8; 32];
    seed[..8].copy_from_slice(&(i as u64).to_le_bytes());
    IdentityKey::from_seed(&seed)
}

pub fn card(i: usize) -> Verified<Card> {
    let key = key(i);
    let prekey = key.sign(Prekey {
        identity: key.public(),
        created: NOW,
        recipient: PrekeySecret::from_secret(PREKEY).unwrap().recipient(),
        ..Prekey::default()
    });
    let card = key.sign(Card {
        identity: key.public(),
        name: format!("device {i}"),
        platform: 1,
        prekey,
        relays: vec![RelayEntry {
            origin: "https://relay.example".into(),
            ..RelayEntry::default()
        }],
        ..Card::default()
    });
    // Through its encoding, as a peer receives it.
    let card = hf_proto::identity::card::SignedCard::decode(&card.encode()).unwrap();
    verify::card(card, NOW).unwrap()
}

/// Device `i` as it enters a pairing.
pub fn local(i: usize) -> Local {
    Local {
        identity: key(i),
        card: card(i),
        send_token: [u8::try_from(i).unwrap(); 16],
        wake_tokens: None,
    }
}

#[derive(Default)]
pub struct Mem(pub BTreeSet<[u8; 16]>);

impl UsedInvites for Mem {
    fn is_used(&self, nameplate: &[u8; 16]) -> bool {
        self.0.contains(nameplate)
    }

    fn mark_used(&mut self, nameplate: &[u8; 16]) -> Result<(), Error> {
        self.0.insert(*nameplate);
        Ok(())
    }
}

/// Messages on their way, through their encoding as on the relay.
#[derive(Default)]
pub struct Pipe(pub VecDeque<PairMsg>);

impl Channel for Pipe {
    fn send(&mut self, msg: &PairMsg) -> Result<(), Error> {
        self.0.push_back(PairMsg::decode(&msg.encode())?);
        Ok(())
    }
}

/// One side: its session, store, events and the user's answer.
pub struct Side {
    pub s: PairingSession,
    pub used: Mem,
    pub events: Vec<Event>,
    pub accept: bool,
    /// Whether the user answers [`Event::NeedConfirm`] at once; off for the tests of the deadlines.
    pub answer: bool,
    /// The clock this side reads, for the tests that move it.
    pub now: u64,
}

impl Side {
    pub fn new(s: PairingSession, used: Mem) -> Self {
        Side {
            s,
            used,
            events: Vec::new(),
            accept: true,
            answer: true,
            now: NOW,
        }
    }

    /// Sends the step, records its events and answers a confirmation at once.
    pub fn absorb(&mut self, step: Step, out: &mut Pipe) {
        let events = step.send_on(out).unwrap();
        for e in events {
            let ask = matches!(e, Event::NeedConfirm { .. });
            self.events.push(e);
            if ask && self.answer {
                let accept = self.accept;
                let now = self.now;
                self.confirm(accept, now, out);
            }
        }
    }

    /// The user's answer, through `out` as everywhere.
    pub fn confirm(&mut self, accepted: bool, now: u64, out: &mut Pipe) {
        self.now = now;
        let step = self.s.confirm(accepted, now);
        self.absorb(step, out);
    }

    /// The peer joined the channel (§9.3 rule 3): the clocks start and the first message goes out.
    pub fn joined(&mut self, now: u64, out: &mut Pipe) {
        self.now = now;
        let step = self.s.peer_joined(now, &self.used);
        self.absorb(step, out);
    }

    pub fn emojis(&self) -> Option<[&'static str; 4]> {
        self.events.iter().find_map(|e| match e {
            Event::ShowEmojis(e) => Some(*e),
            _ => None,
        })
    }

    pub fn outcome(&self) -> Option<&Outcome> {
        self.events.iter().find_map(|e| match e {
            Event::Done(o) => Some(&**o),
            _ => None,
        })
    }

    pub fn failed(&self) -> Option<hf_pairing::Reason> {
        self.events.iter().find_map(|e| match e {
            Event::Failed(r) => Some(*r),
            _ => None,
        })
    }
}

/// Delivers messages both ways until none is left. Returns how many went each way.
pub fn run(
    inviter: &mut Side,
    joiner: &mut Side,
    to_i: &mut Pipe,
    to_j: &mut Pipe,
) -> (usize, usize) {
    run_at(inviter, joiner, to_i, to_j, NOW)
}

/// [`run`] with the caller's clock, for the tests that move it.
pub fn run_at(
    inviter: &mut Side,
    joiner: &mut Side,
    to_i: &mut Pipe,
    to_j: &mut Pipe,
    now: u64,
) -> (usize, usize) {
    inviter.now = now;
    joiner.now = now;
    let mut n = (0, 0);
    loop {
        if let Some(m) = to_i.0.pop_front() {
            n.0 += 1;
            let step = inviter.s.handle(&m, now, &mut inviter.used);
            inviter.absorb(step, to_j);
        } else if let Some(m) = to_j.0.pop_front() {
            n.1 += 1;
            let step = joiner.s.handle(&m, now, &mut joiner.used);
            joiner.absorb(step, to_i);
        } else {
            return n;
        }
    }
}

pub fn relay() -> Rendezvous {
    Rendezvous::Invite {
        relay: "https://relay.example".into(),
    }
}

/// An inviter and a joiner by QR or link, with message 1 on its way.
pub fn by_invite(
    inv: Local,
    joi: Local,
    relation: Relation,
    grant: Option<Grant>,
) -> (Side, Side, Pipe, Pipe) {
    by_invite_at(0, inv, joi, relation, grant)
}

/// [`by_invite`] with the joiner scanning `delay` seconds after the inviter showed the invite; both sides
/// learn the peer joined at that moment (§9.3 rule 3).
pub fn by_invite_at(
    delay: u64,
    inv: Local,
    joi: Local,
    relation: Relation,
    grant: Option<Grant>,
) -> (Side, Side, Pipe, Pipe) {
    let (s, step) = match relation {
        Relation::Own => PairingSession::invite_own(inv, relay(), NOW),
        Relation::Person => PairingSession::invite_person(inv, relay(), grant, NOW),
    }
    .unwrap();
    let link = s.invite_to_show().unwrap().to_link();
    let (mut to_i, mut to_j) = (Pipe::default(), Pipe::default());
    let mut i = Side::new(s, Mem::default());
    i.absorb(step, &mut to_j);
    let at = NOW + delay;
    let mut used = Mem::default();
    let input = Join::Link {
        link: &link,
        from_camera: true,
    };
    let (s, step) = PairingSession::join(joi, input, at, &mut used).unwrap();
    let mut j = Side::new(s, used);
    j.absorb(step, &mut to_i);
    j.joined(at, &mut to_i);
    i.joined(at, &mut to_j);
    (i, j, to_i, to_j)
}

/// An inviter and a joiner by code; the joiner types `typed`, or the code shown.
pub fn by_code(
    inv: Local,
    joi: Local,
    relation: (Relation, Relation),
    typed: Option<&str>,
) -> (Side, Side, Pipe, Pipe) {
    let code = new_code("042").unwrap();
    let (s, step) = match relation.0 {
        Relation::Own => PairingSession::invite_own(inv, Rendezvous::Code(code), NOW),
        Relation::Person => PairingSession::invite_person(inv, Rendezvous::Code(code), None, NOW),
    }
    .unwrap();
    assert!(s.invite_to_show().is_none());
    let (mut to_i, mut to_j) = (Pipe::default(), Pipe::default());
    let mut i = Side::new(s, Mem::default());
    i.absorb(step, &mut to_j);
    let shown = code.to_string();
    let input = Join::Code {
        code: typed.unwrap_or(&shown),
        relation: relation.1,
    };
    let mut used = Mem::default();
    let (s, step) = PairingSession::join(joi, input, NOW, &mut used).unwrap();
    let mut j = Side::new(s, used);
    j.absorb(step, &mut to_i);
    j.joined(NOW, &mut to_i);
    i.joined(NOW, &mut to_j);
    (i, j, to_i, to_j)
}
