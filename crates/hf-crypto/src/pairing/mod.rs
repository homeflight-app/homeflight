//! Pairing (wire.md §9.3 to §9.7): SPAKE2 for a typed code, the Noise `XXpsk3` handshake with the joiner's
//! commitment, the binding signature over `h` and the confirmation emojis.
//!
//! [`Inviter`] and [`Joiner`] are sans-IO: they take the peer's `pair-msg` and return the one to send. The
//! emojis, `h` and the binding exist only once the peer has shown it holds the same psk: on the inviter
//! after message 3 and the commitment check, on the joiner after the inviter's first transport message
//! has decrypted (§9.3 rule 5). Any failure, a wrong code included, ends the session: there is no second
//! attempt. The exchange of `pair-payload` items and the order of the later steps are `hf-pairing`'s.
//!
//! Every `now` is the caller's clock and only ever compared with earlier values: use a monotonic source,
//! or a wall clock that jumps back extends the deadlines.

mod session;

use hf_proto::common::{Hash32, PublicKey, Signature};
use hf_proto::pairing::{Invite, PairCode, PairMsg, Role, binding_input};

use self::session::Session;
use crate::Error;
use crate::kdf::hash;
use crate::keys::IdentityKey;
use crate::sign::verify_message;

/// The waits of §9.7, in seconds: the channel's life and the longest wait for each step of SPAKE2 and the
/// handshake. The user's confirmation waits until the channel expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// The whole pairing, 600 s.
    pub channel: u64,
    /// One step of SPAKE2 or the handshake, 60 s.
    pub step: u64,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            channel: 600,
            step: 60,
        }
    }
}

/// The commitment the joiner sends in message 1: `BLAKE3` of its static public key, as sent (§9.4 rule 4).
#[must_use]
pub fn commitment(static_public: &[u8]) -> Hash32 {
    hash(static_public)
}

/// Whether `sig` is `identity`'s binding of `role` over `h` (§9.5 key 3). Callers use
/// `verify_peer_binding` of their session, which picks `h` and the role itself.
fn verify_binding(identity: &PublicKey, h: &Hash32, role: Role, sig: &Signature) -> bool {
    verify_message(identity, &binding_input(h, role), sig)
}

/// [`verify_binding`] with free arguments, for this crate's tests and vectors only.
#[cfg(feature = "test-util")]
#[doc(hidden)]
#[must_use]
pub fn verify_binding_raw(identity: &PublicKey, h: &Hash32, role: Role, sig: &Signature) -> bool {
    verify_binding(identity, h, role, sig)
}

fn peer(role: Role) -> Role {
    match role {
        Role::Inviter => Role::Joiner,
        Role::Joiner => Role::Inviter,
    }
}

macro_rules! side {
    ($name:ident, $role:expr, $doc:literal) => {
        #[doc = $doc]
        pub struct $name(Session);

        impl $name {
            /// Starts a code pairing (§9.3): the channel is the code's nameplate, and the returned SPAKE2
            /// message is sent first.
            ///
            /// # Errors
            /// `Internal` when no key can be drawn.
            pub fn with_code(
                code: &PairCode,
                now: u64,
                timeouts: Timeouts,
            ) -> Result<(Self, PairMsg), Error> {
                let mut s = Session::new($role, &code.nameplate(), now, timeouts)?;
                let first = s.start_code(&code.password())?;
                Ok(($name(s), first))
            }

            /// Takes the peer's SPAKE2 or handshake message and returns the one to send, if any.
            ///
            /// # Errors
            /// `Rejected` when SPAKE2, Noise or the commitment fails (a wrong code fails at message 3),
            /// `BadRequest` for a message out of turn, `Expired` past [`Self::deadline`]. The session is
            /// over after any error, a transport message passed here included.
            pub fn handle(&mut self, msg: &PairMsg, now: u64) -> Result<Option<PairMsg>, Error> {
                self.0.handle(msg, now)
            }

            /// The time by which the peer's next message must arrive (§9.7).
            #[must_use]
            pub fn deadline(&self) -> u64 {
                self.0.deadline()
            }

            /// The handshake hash `h`, once the peer is confirmed (see the module).
            #[must_use]
            pub fn handshake_hash(&self) -> Option<Hash32> {
                self.0.handshake_hash()
            }

            /// The four confirmation emojis (§9.6), once the peer is confirmed (see the module).
            #[must_use]
            pub fn emojis(&self) -> Option<[&'static str; 4]> {
                self.0.emojis()
            }

            /// This side's binding (§9.5 key 3): `identity` signs `h` and this side's role, once the peer
            /// is confirmed.
            #[must_use]
            pub fn bind(&self, identity: &IdentityKey) -> Option<Signature> {
                let h = self.0.handshake_hash()?;
                Some(identity.sign_pair_binding(&h, self.0.role()))
            }

            /// Whether `sig` is the peer's binding by `identity`: over `h` and the peer's role, so a
            /// binding of this side sent back is refused. False before the peer is confirmed.
            #[must_use]
            pub fn verify_peer_binding(&self, identity: &PublicKey, sig: &Signature) -> bool {
                self.0
                    .handshake_hash()
                    .is_some_and(|h| verify_binding(identity, &h, peer(self.0.role()), sig))
            }

            /// `plaintext` (a `pair-fragment`) as a transport message.
            ///
            /// # Errors
            /// `TooLarge` above 65519 bytes, `BadRequest` before the handshake is complete. The joiner
            /// may encrypt before it is confirmed; what it sends is unreadable without its psk.
            pub fn encrypt(&mut self, plaintext: &[u8], now: u64) -> Result<PairMsg, Error> {
                self.0.encrypt(plaintext, now)
            }

            /// The plaintext of the peer's transport message. On the joiner the first one to decrypt
            /// confirms the inviter.
            ///
            /// # Errors
            /// `Rejected` when it does not decrypt, is replayed or comes out of order, `BadRequest` for
            /// another kind of message. The session is over after any error, a handshake message passed
            /// here included.
            pub fn decrypt(&mut self, msg: &PairMsg, now: u64) -> Result<Vec<u8>, Error> {
                self.0.decrypt(msg, now)
            }
        }
    };
}

side!(
    Inviter,
    Role::Inviter,
    "The side that shows the QR, makes the link or reads out the code: Noise responder, SPAKE2 side B."
);
side!(
    Joiner,
    Role::Joiner,
    "The side that scans, opens the link or types the code: Noise initiator, SPAKE2 side A."
);

impl Inviter {
    /// Starts the pairing of an invite this side made (§9.2): it waits for the joiner's message 1.
    ///
    /// An invite gives an attacker who holds its psk one try at the emojis per session, so it must give
    /// one session: once an inviter has answered a message 1 for it, the invite is dead on this side,
    /// whatever the relay says (§9.2 rule 4). The caller stores the invite as used when
    /// [`Self::handle`] returns message 2, before sending it, and passes `used` from that store here.
    ///
    /// # Errors
    /// `NameplateUsed` when `used`; `Internal` when no key can be drawn.
    pub fn with_invite(
        invite: &Invite,
        used: bool,
        now: u64,
        timeouts: Timeouts,
    ) -> Result<Self, Error> {
        if used {
            return Err(Error::NameplateUsed);
        }
        let mut s = Session::new(Role::Inviter, &invite.channel(), now, timeouts)?;
        s.start_psk(&invite.psk)?;
        Ok(Inviter(s))
    }
}

impl Joiner {
    /// Starts the pairing of a scanned or opened invite (§9.2) and returns message 1. Refusing an expired
    /// invite, or one of kind 1 that did not come from the camera, is the caller's, as is sending message 1
    /// once per invite.
    ///
    /// # Errors
    /// `Internal` when no key can be drawn.
    pub fn with_invite(
        invite: &Invite,
        now: u64,
        timeouts: Timeouts,
    ) -> Result<(Self, PairMsg), Error> {
        let mut s = Session::new(Role::Joiner, &invite.channel(), now, timeouts)?;
        let first = s.start_psk(&invite.psk)?.ok_or(Error::Internal)?;
        Ok((Joiner(s), first))
    }
}
