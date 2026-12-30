//! Pairing flows (`spec/wire.md` §9): an own device or a person, by QR or link or by a typed code.
//!
//! Sans-IO: a [`PairingSession`] takes the peer's `pair-msg` items, the relay's "the peer joined"
//! ([`PairingSession::peer_joined`]), the user's answer and the clock, and returns a [`Step`]: the messages
//! to send on the rendezvous channel and the [`Event`]s to show. The handshake is `hf-crypto`'s; this crate
//! runs the exchange of §9.5 over it, keeps invites single use through [`UsedInvites`], and ends in an
//! [`Outcome`] the caller applies: a paired own device or a new person relation.
//!
//! Nothing is sent before the relay's `[2, {}]` frame (§9.3 rule 3) and no step clock runs before it either:
//! the codes, the 10-minute channel and the 24-hour links then work however long the second person takes
//! to scan or to be woken.

mod exchange;
mod session;
mod start;

pub use hf_proto::Error;
pub use session::PairingSession;
pub use start::new_code;

use hf_crypto::keys::IdentityKey;
use hf_proto::common::{Id16, SendToken, Verified};
use hf_proto::identity::card::Card;
use hf_proto::pairing::{Grant, PairCode, PairMsg};
use hf_proto::push::WakeToken;

/// What this device brings to a pairing.
#[derive(Debug)]
pub struct Local {
    /// The identity key: signs the binding.
    pub identity: IdentityKey,
    /// This device's card.
    pub card: Verified<Card>,
    /// The token the peer will use to send to this device.
    pub send_token: SendToken,
    /// The first wake tokens for the peer, 1 to 4.
    pub wake_tokens: Option<Vec<WakeToken>>,
}

/// What the user chose to pair with (§9.5 key 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    /// One of the user's own devices (1).
    Own,
    /// Another person (2).
    Person,
}

/// How the inviter meets the joiner.
#[derive(Debug, Clone)]
pub enum Rendezvous {
    /// A QR code (own device) or a link (person) on this relay origin: the session makes the invite.
    Invite {
        /// The relay origin the invite names.
        relay: String,
    },
    /// A code whose nameplate the relay allocated, made with [`new_code`].
    Code(PairCode),
}

/// What the joiner scanned, opened or typed.
#[derive(Debug, Clone, Copy)]
pub enum Join<'a> {
    /// A QR code or link: the relation is the invite's kind.
    Link {
        /// The URL.
        link: &'a str,
        /// Whether it came from this app's camera: an own-device invite is refused otherwise (§9.2 rule 2).
        from_camera: bool,
    },
    /// A typed code, with what the user chose before typing it.
    Code {
        /// The 9 digits, spaces allowed.
        code: &'a str,
        /// Own device or person.
        relation: Relation,
    },
}

/// Why a pairing ended without an outcome. Both sides close the channel; there is no second attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// This side already used the invite (§9.2 rule 4).
    InviteUsed,
    /// The invite expired.
    InviteExpired,
    /// An own-device invite that did not come from the camera: scan it from the app (`pair.scan_from_app`).
    ScanFromApp,
    /// The code or link could not be read.
    BadInput,
    /// SPAKE2, Noise or the commitment failed: a wrong code, or someone in the middle.
    Handshake,
    /// The peer did not answer in time (§9.7).
    Timeout,
    /// The peer sent something invalid: a card, a binding, an item out of order.
    Peer,
    /// The two users chose different relations (§9.5 key 4).
    RelationMismatch,
    /// This side's user rejected the pairing.
    Declined,
    /// The peer's user rejected the pairing.
    PeerDeclined,
    /// The invite store or the key generator failed.
    Internal,
}

/// The peer as its `pair-payload` described it, verified.
#[derive(Debug, Clone)]
pub struct Peer {
    /// Its card, verified under its own identity.
    pub card: Verified<Card>,
    /// The relation id.
    pub relation: Id16,
    /// The token this device uses to send to the peer.
    pub send_token: SendToken,
    /// The peer's first wake tokens.
    pub wake_tokens: Vec<WakeToken>,
}

/// What a completed pairing gives the caller to apply.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// An own device or person, once both `pair-done` say true (§9.5 rule 5).
    Paired {
        /// The peer's device.
        peer: Peer,
        /// The relation both sides chose.
        relation: Relation,
        /// The folder this device may write to, for a folder invite received.
        grant: Option<Grant>,
    },
}

/// Something to show or apply.
#[derive(Debug, Clone)]
pub enum Event {
    /// The four confirmation emojis (§9.6), once the peer holds the same psk.
    ShowEmojis([&'static str; 4]),
    /// The peer's name and platform are known: ask the user to confirm with [`PairingSession::confirm`].
    NeedConfirm {
        /// The peer device's name.
        name: String,
        /// Its platform.
        platform: u64,
    },
    /// The pairing completed.
    Done(Box<Outcome>),
    /// The pairing failed; close the channel.
    Failed(Reason),
}

/// The result of one input: messages to send, in order, and events to show.
#[derive(Debug, Default)]
pub struct Step {
    /// `pair-msg` items for the peer.
    pub send: Vec<PairMsg>,
    /// Events, in order.
    pub events: Vec<Event>,
}

/// The rendezvous channel (`WS /v1/pair/...`), whose frames the relay does not read.
pub trait Channel {
    /// Sends one `pair-msg` to the peer.
    ///
    /// # Errors
    /// The channel's error; the caller abandons the session.
    fn send(&mut self, msg: &PairMsg) -> Result<(), Error>;
}

impl Step {
    /// Sends the messages on `channel` and returns the events.
    ///
    /// # Errors
    /// The first error of the channel.
    pub fn send_on(self, channel: &mut impl Channel) -> Result<Vec<Event>, Error> {
        for msg in &self.send {
            channel.send(msg)?;
        }
        Ok(self.events)
    }
}

/// The invites this device has used, kept across restarts (§9.2 rule 4): an inviter answers one message 1
/// per invite, a joiner one message 2. Both mark it when that answer is made, not before.
pub trait UsedInvites {
    /// Whether the invite with this nameplate was used.
    fn is_used(&self, nameplate: &[u8; 16]) -> bool;

    /// Stores the invite as used before the answer leaves.
    ///
    /// # Errors
    /// The store's error: the message is not sent.
    fn mark_used(&mut self, nameplate: &[u8; 16]) -> Result<(), Error>;
}
