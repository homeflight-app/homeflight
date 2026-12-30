//! A peer that holds the invite's psk: the other side of the channel, in a test's hands.

use hf_crypto::keys::IdentityKey;
use hf_crypto::pairing::{Inviter, Joiner, Timeouts};
use hf_proto::common::{Signature, Verified};
use hf_proto::identity::card::Card;
use hf_proto::pairing::{
    Grant, Invite, PairFragment, PairMsg, PairPayload, PairTransport, Reassembly,
};

use super::{Mem, NOW, Pipe, Side, card, key, local, relay};
use hf_pairing::{Join, PairingSession, Relation};

/// One `hf-crypto` side of a peer, so that a test can play it with the invite's psk (§9.4 rule 2).
enum Peer {
    Inviter(Inviter),
    Joiner(Joiner),
}

impl Peer {
    fn handle(&mut self, msg: &PairMsg, now: u64) -> Option<PairMsg> {
        match self {
            Peer::Inviter(s) => s.handle(msg, now).unwrap(),
            Peer::Joiner(s) => s.handle(msg, now).unwrap(),
        }
    }

    fn encrypt(&mut self, plain: &[u8], now: u64) -> PairMsg {
        match self {
            Peer::Inviter(s) => s.encrypt(plain, now).unwrap(),
            Peer::Joiner(s) => s.encrypt(plain, now).unwrap(),
        }
    }

    fn decrypt(&mut self, msg: &PairMsg, now: u64) -> Vec<u8> {
        match self {
            Peer::Inviter(s) => s.decrypt(msg, now).unwrap(),
            Peer::Joiner(s) => s.decrypt(msg, now).unwrap(),
        }
    }

    fn bind(&self, identity: &IdentityKey) -> Signature {
        match self {
            Peer::Inviter(s) => s.bind(identity).unwrap(),
            Peer::Joiner(s) => s.bind(identity).unwrap(),
        }
    }
}

/// A peer that holds the invite's psk: it runs the handshake with a real session and then sends whatever
/// item a test asks for. `inbox` holds the items the session sent it.
pub struct Fake {
    crypto: Peer,
    identity: IdentityKey,
    card: Verified<Card>,
    buf: Reassembly,
    pub inbox: Vec<PairTransport>,
}

impl Fake {
    /// The fake as the joiner of `side` (a real inviter), from message 1.
    pub fn joiner(side: &mut Side, invite: &Invite, now: u64) -> Self {
        let (c, first) = Joiner::with_invite(invite, now, Timeouts::default()).unwrap();
        let mut fake = Self::new(Peer::Joiner(c), 2);
        fake.pump(side, vec![first], now);
        fake
    }

    /// The fake as the inviter of `side` (a real joiner), whose message 1 is `first`.
    pub fn inviter(side: &mut Side, invite: &Invite, first: &PairMsg, now: u64) -> Self {
        let c = Inviter::with_invite(invite, false, now, Timeouts::default()).unwrap();
        let mut fake = Self::new(Peer::Inviter(c), 2);
        // Message 1 is for the fake, and its message 2 for the session.
        let second = fake.crypto.handle(first, now);
        fake.pump(side, second.into_iter().collect(), now);
        fake
    }

    fn new(crypto: Peer, device: usize) -> Self {
        Fake {
            crypto,
            identity: key(device),
            card: card(device),
            buf: Reassembly::default(),
            inbox: Vec::new(),
        }
    }

    /// Hands messages to the session and takes back everything it sends, as the channel would.
    fn pump(&mut self, side: &mut Side, mut to_side: Vec<PairMsg>, now: u64) {
        while !to_side.is_empty() {
            let msg = to_side.remove(0);
            let step = side.s.handle(&msg, now, &mut side.used);
            let mut sink = Pipe::default();
            side.absorb(step, &mut sink);
            while let Some(out) = sink.0.pop_front() {
                match out {
                    PairMsg::Transport(_) => self.receive(&out, now),
                    _ => {
                        if let Some(reply) = self.crypto.handle(&out, now) {
                            to_side.push(reply);
                        }
                    }
                }
            }
        }
    }

    fn receive(&mut self, msg: &PairMsg, now: u64) {
        let plain = self.crypto.decrypt(msg, now);
        let piece = PairFragment::decode(&plain).unwrap();
        if let Some(item) = self.buf.push(&piece).unwrap() {
            self.inbox.push(PairTransport::decode(&item).unwrap());
        }
    }

    /// Sends `item` to the session, cut into fragments as §9.5 rule 7 says.
    pub fn send(&mut self, side: &mut Side, item: &PairTransport, now: u64) {
        let pieces = PairFragment::split(&item.encode());
        self.send_pieces(side, &pieces, now);
    }

    /// Takes the messages a session queued on `pipe`, as the channel would.
    pub fn deliver_from(&mut self, pipe: &mut Pipe, now: u64) {
        while let Some(m) = pipe.0.pop_front() {
            match m {
                PairMsg::Transport(_) => self.receive(&m, now),
                other => {
                    self.crypto.handle(&other, now);
                }
            }
        }
    }

    /// Sends pieces of one item, which a test may take past the 1 MiB of §9.5 rule 7.
    pub fn send_pieces(&mut self, side: &mut Side, pieces: &[PairFragment], now: u64) {
        for piece in pieces {
            let msg = self.crypto.encrypt(&piece.encode(), now);
            self.pump(side, vec![msg], now);
        }
    }

    /// A person payload from this fake's card and identity, for a test to alter.
    pub fn payload(&self) -> PairPayload {
        PairPayload {
            card: self.card.signed().clone(),
            binding: self.crypto.bind(&self.identity),
            relation_type: 2,
            relation: self.relation().unwrap_or_default(),
            send_token: [8; 16],
            ..PairPayload::default()
        }
    }

    /// An own-device payload.
    pub fn own_payload(&self) -> PairPayload {
        let mut payload = self.payload();
        payload.relation_type = 1;
        payload
    }

    /// The relation id of the payload the session sent, which a fake joining side must repeat.
    pub fn relation(&self) -> Option<hf_proto::common::Id16> {
        self.inbox.iter().find_map(|item| match item {
            PairTransport::Payload(p) => Some(p.relation),
            PairTransport::Done(_) => None,
        })
    }
}

/// An inviter of `relation` whose invite `device` shows, with a fake peer that has just joined.
pub fn inviter_with_fake(relation: Relation) -> (Side, Fake) {
    let (s, step) = match relation {
        Relation::Own => PairingSession::invite_own(local(0), relay(), NOW),
        Relation::Person => PairingSession::invite_person(local(0), relay(), None, NOW),
    }
    .unwrap();
    let invite = s.invite_to_show().unwrap().clone();
    let mut side = Side::new(s, Mem::default());
    side.absorb(step, &mut Pipe::default());
    let mut joined = Pipe::default();
    side.joined(NOW, &mut joined);
    let fake = Fake::joiner(&mut side, &invite, NOW);
    (side, fake)
}

/// A joining device with a fake inviter that holds the psk in its place.
pub fn joiner_with_fake(relation: Relation, grant: Option<Grant>) -> (Side, Fake) {
    let (s, _) = match relation {
        Relation::Own => PairingSession::invite_own(local(0), relay(), NOW),
        Relation::Person => PairingSession::invite_person(local(0), relay(), grant, NOW),
    }
    .unwrap();
    let invite = s.invite_to_show().unwrap().clone();
    let link = invite.to_link();
    let input = Join::Link {
        link: &link,
        from_camera: true,
    };
    let mut used = Mem::default();
    let (s, step) = PairingSession::join(local(1), input, NOW, &mut used).unwrap();
    let mut side = Side::new(s, used);
    let mut first = Pipe::default();
    side.absorb(step, &mut first);
    side.joined(NOW, &mut first);
    let first = first.0.pop_front().unwrap();
    let fake = Fake::inviter(&mut side, &invite, &first, NOW);
    (side, fake)
}
