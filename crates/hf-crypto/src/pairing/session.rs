//! The state machine both sides share: SPAKE2 (code only), the three Noise messages with the commitment,
//! then transport messages (wire.md §9.3 to §9.6). Any failure ends the session for good: there is one
//! attempt (§9.3 rule 5).
//!
//! The inviter has key confirmation after message 3, where the psk is mixed in. The joiner, which sends
//! message 3, has it only once a transport message from the inviter decrypts: until then it holds no `h`.

use hf_proto::common::Hash32;
use hf_proto::limits::PAIRING_PLAINTEXT_MAX;
use hf_proto::pairing::{
    EMOJI_CONTEXT, EMOJIS, NOISE_PROTOCOL, PSK_CONTEXT, PairMsg, Role, SPAKE2_INVITER,
    SPAKE2_JOINER, emoji_indexes, prologue,
};
use snow::{HandshakeState, TransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use zeroize::Zeroizing;

use super::{Timeouts, commitment};
use crate::Error;
use crate::kdf::derive;

/// The largest Noise message (§9.3 rule 4).
const MESSAGE_MAX: usize = 65535;

enum Stage {
    Spake2(Box<Spake2<Ed25519Group>>),
    Handshake(Box<HandshakeState>),
    Transport(Box<TransportState>),
    Failed,
}

pub(crate) struct Session {
    role: Role,
    prologue: Vec<u8>,
    static_private: Zeroizing<Vec<u8>>,
    static_public: Vec<u8>,
    /// The inviter's copy of the joiner's commitment, from message 1.
    commitment: Option<Hash32>,
    h: Option<Hash32>,
    /// Whether the peer has shown it holds the same psk: message 3 on the inviter, the first transport
    /// message on the joiner.
    confirmed: bool,
    stage: Stage,
    timeouts: Timeouts,
    started: u64,
    last: u64,
}

fn rejected<E>(_: E) -> Error {
    Error::Rejected
}

fn params() -> Result<snow::params::NoiseParams, Error> {
    NOISE_PROTOCOL.parse().map_err(|_| Error::Internal)
}

/// One handshake message carrying `payload`.
fn write(hs: &mut HandshakeState, payload: &[u8]) -> Result<PairMsg, Error> {
    let mut out = vec![0; MESSAGE_MAX];
    let n = hs.write_message(payload, &mut out).map_err(rejected)?;
    out.truncate(n);
    Ok(PairMsg::Handshake(out))
}

impl Session {
    /// A session with a fresh static key for this pairing only (§9.4 rule 3).
    pub(crate) fn new(
        role: Role,
        channel: &str,
        now: u64,
        timeouts: Timeouts,
    ) -> Result<Self, Error> {
        let keys = snow::Builder::new(params()?)
            .generate_keypair()
            .map_err(|_| Error::Internal)?;
        Ok(Session {
            role,
            prologue: prologue(channel),
            static_private: Zeroizing::new(keys.private),
            static_public: keys.public,
            commitment: None,
            h: None,
            confirmed: false,
            stage: Stage::Failed,
            timeouts,
            started: now,
            last: now,
        })
    }

    /// Starts SPAKE2 with the 6 digits of a code (§9.3 rule 5) and returns this side's message.
    pub(crate) fn start_code(&mut self, password: &str) -> Result<PairMsg, Error> {
        let (pw, a, b) = (
            Password::new(password.as_bytes()),
            Identity::new(SPAKE2_JOINER.as_bytes()),
            Identity::new(SPAKE2_INVITER.as_bytes()),
        );
        let (state, msg) = match self.role {
            Role::Joiner => Spake2::<Ed25519Group>::start_a(&pw, &a, &b),
            Role::Inviter => Spake2::<Ed25519Group>::start_b(&pw, &a, &b),
        };
        self.stage = Stage::Spake2(Box::new(state));
        Ok(PairMsg::Spake2(
            msg.try_into().map_err(|_| Error::Internal)?,
        ))
    }

    /// Starts Noise with `psk`; the joiner returns message 1, whose payload is its commitment (§9.4).
    pub(crate) fn start_psk(&mut self, psk: &[u8; 32]) -> Result<Option<PairMsg>, Error> {
        let builder = snow::Builder::new(params()?)
            .prologue(&self.prologue)
            .and_then(|b| b.psk(3, psk))
            .and_then(|b| b.local_private_key(&self.static_private))
            .map_err(|_| Error::Internal)?;
        let mut hs = match self.role {
            Role::Joiner => builder.build_initiator(),
            Role::Inviter => builder.build_responder(),
        }
        .map_err(|_| Error::Internal)?;
        let first = match self.role {
            Role::Joiner => Some(write(&mut hs, &commitment(&self.static_public))?),
            Role::Inviter => None,
        };
        self.stage = Stage::Handshake(Box::new(hs));
        Ok(first)
    }

    /// The time by which the peer's next message must arrive: the channel's end, and during SPAKE2 and the
    /// handshake also one step after the last message (§9.7).
    pub(crate) fn deadline(&self) -> u64 {
        let channel = self.started.saturating_add(self.timeouts.channel);
        match self.stage {
            Stage::Transport(_) | Stage::Failed => channel,
            _ => channel.min(self.last.saturating_add(self.timeouts.step)),
        }
    }

    /// Runs `f` and ends the session for good if it fails or the deadline has passed.
    fn guard<T>(
        &mut self,
        now: u64,
        f: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let result = if matches!(self.stage, Stage::Failed) {
            Err(Error::Rejected)
        } else if now > self.deadline() {
            Err(Error::Expired)
        } else {
            f(self)
        };
        match result {
            Ok(v) => {
                self.last = now;
                Ok(v)
            }
            Err(e) => {
                self.stage = Stage::Failed;
                self.h = None;
                Err(e)
            }
        }
    }

    /// Takes a SPAKE2 or handshake message from the peer and returns the answer to send, if any.
    pub(crate) fn handle(&mut self, msg: &PairMsg, now: u64) -> Result<Option<PairMsg>, Error> {
        self.guard(now, |s| {
            match (core::mem::replace(&mut s.stage, Stage::Failed), msg) {
                (Stage::Spake2(state), PairMsg::Spake2(m)) => {
                    let key = Zeroizing::new(state.finish(m).map_err(rejected)?);
                    s.start_psk(&Zeroizing::new(derive(PSK_CONTEXT, &key)))
                }
                (Stage::Handshake(hs), PairMsg::Handshake(m)) => s.handshake(hs, m),
                _ => Err(Error::BadRequest),
            }
        })
    }

    fn handshake(
        &mut self,
        mut hs: Box<HandshakeState>,
        m: &[u8],
    ) -> Result<Option<PairMsg>, Error> {
        let mut payload = vec![0; MESSAGE_MAX];
        let n = hs.read_message(m, &mut payload).map_err(rejected)?;
        let payload = payload.get(..n).ok_or(Error::Internal)?;
        match (self.role, self.commitment) {
            // Message 2: empty payload; answer with message 3, also empty.
            (Role::Joiner, _) if payload.is_empty() => {
                let third = write(&mut hs, &[])?;
                self.finish(*hs)?;
                Ok(Some(third))
            }
            // Message 1: the commitment; answer with message 2.
            (Role::Inviter, None) => {
                self.commitment = Some(payload.try_into().map_err(rejected)?);
                let second = write(&mut hs, &[])?;
                self.stage = Stage::Handshake(hs);
                Ok(Some(second))
            }
            // Message 3: the joiner's static key must be the one it committed to.
            (Role::Inviter, Some(c)) if payload.is_empty() => {
                let remote = hs.get_remote_static().ok_or(Error::Rejected)?;
                if commitment(remote) != c {
                    return Err(Error::Rejected);
                }
                self.finish(*hs)?;
                self.confirmed = true;
                Ok(None)
            }
            _ => Err(Error::Rejected),
        }
    }

    fn finish(&mut self, hs: HandshakeState) -> Result<(), Error> {
        self.h = Some(
            hs.get_handshake_hash()
                .try_into()
                .map_err(|_| Error::Internal)?,
        );
        self.stage = Stage::Transport(Box::new(hs.into_transport_mode().map_err(rejected)?));
        Ok(())
    }

    /// The handshake hash `h` once the peer is confirmed: on the inviter after message 3 and the commitment
    /// check, on the joiner after the first transport message from the inviter has decrypted.
    pub(crate) fn handshake_hash(&self) -> Option<Hash32> {
        self.h.filter(|_| self.confirmed)
    }

    pub(crate) fn role(&self) -> Role {
        self.role
    }

    /// The four confirmation emojis from `h` (§9.6).
    pub(crate) fn emojis(&self) -> Option<[&'static str; 4]> {
        let e = derive(EMOJI_CONTEXT, &self.handshake_hash()?);
        Some(emoji_indexes(&e).map(|i| EMOJIS[i]))
    }

    fn transport(&mut self) -> Result<&mut TransportState, Error> {
        match &mut self.stage {
            Stage::Transport(t) => Ok(t),
            _ => Err(Error::BadRequest),
        }
    }

    /// `plaintext` as a transport message, at most 65519 bytes (§9.3 rule 4).
    pub(crate) fn encrypt(&mut self, plaintext: &[u8], now: u64) -> Result<PairMsg, Error> {
        self.guard(now, |s| {
            if plaintext.len() as u64 > PAIRING_PLAINTEXT_MAX {
                return Err(Error::TooLarge);
            }
            let mut out = vec![0; MESSAGE_MAX];
            let n = s
                .transport()?
                .write_message(plaintext, &mut out)
                .map_err(rejected)?;
            out.truncate(n);
            Ok(PairMsg::Transport(out))
        })
    }

    /// The plaintext of a transport message from the peer.
    pub(crate) fn decrypt(&mut self, msg: &PairMsg, now: u64) -> Result<Vec<u8>, Error> {
        self.guard(now, |s| {
            let PairMsg::Transport(m) = msg else {
                return Err(Error::BadRequest);
            };
            let mut out = vec![0; MESSAGE_MAX];
            let n = s.transport()?.read_message(m, &mut out).map_err(rejected)?;
            out.truncate(n);
            s.confirmed = true;
            Ok(out)
        })
    }
}
