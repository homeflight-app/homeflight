//! Pairing (wire.md §9): the invite of a QR code or link, the typed code, the frames of the rendezvous
//! channel, the items exchanged after the handshake, and the bytes the handshake and the confirmation
//! emojis are computed from.
//!
//! Byte layouts only. SPAKE2, Noise, BLAKE3 and `derive_key` run in `hf-crypto` over the inputs given
//! here; verifying cards, bindings and lists, and the order of the steps, are decided outside this crate.

mod frames;
mod invite;
mod transport;

pub use frames::{PairFragment, PairMsg, PairRelayFrame, Reassembly};
pub use invite::{INVITE_URL_PREFIX, Invite, PairCode, base64url, from_base64url};
pub use transport::{Grant, PairDone, PairPayload, PairTransport};

use crate::Error;
use crate::cbor::Reader;
use crate::common::{Hash32, signing_input};

/// `derive_key` context of the psk after SPAKE2 (§9.3 rule 5).
pub const PSK_CONTEXT: &str = "homeflight 2026-12-13 pair psk";
/// `derive_key` context of the confirmation emojis (§9.6).
pub const EMOJI_CONTEXT: &str = "homeflight 2026-12-13 pair emoji";
/// SPAKE2 identity of the joiner, side A (§9.3 rule 5).
pub const SPAKE2_JOINER: &str = "homeflight joiner";
/// SPAKE2 identity of the inviter, side B (§9.3 rule 5).
pub const SPAKE2_INVITER: &str = "homeflight inviter";
/// Noise protocol name (§9.4 rule 1).
pub const NOISE_PROTOCOL: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
/// Domain of the binding signature (§9.5 key 3).
pub const BINDING_DOMAIN: &str = "homeflight/v1/pair-bind";

/// The confirmation emojis, index 0 first (§9.6).
pub const EMOJIS: [&str; 64] = [
    "🐶", "🐱", "🐭", "🐹", "🐰", "🦊", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸", "🐵", "🐔",
    "🐧", "🐦", "🦆", "🦉", "🐴", "🦄", "🐝", "🐛", "🦋", "🐌", "🐞", "🐢", "🐍", "🐙", "🦀", "🐠",
    "🐬", "🐳", "🌵", "🌲", "🌻", "🍄", "🌙", "⭐", "🔥", "🌈", "❄️", "🍎", "🍋", "🍌", "🍉", "🍇",
    "🍓", "🥕", "🌽", "🥐", "🧀", "🍕", "🎂", "⚽", "🎸", "🎈", "🚲", "🚗", "✈️", "🚀", "⛵", "🔑",
];

/// The side of a pairing (§9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Shows the QR, makes the link or reads out the code; Noise responder, SPAKE2 side B.
    Inviter,
    /// Scans, opens the link or types the code; Noise initiator, SPAKE2 side A.
    Joiner,
}

/// The Noise prologue: `homeflight/v1/pair`, a zero byte and the nameplate as in the channel path, as
/// ASCII (§9.4 rule 2): [`Invite::channel`] or [`PairCode::nameplate`].
#[must_use]
pub fn prologue(channel_nameplate: &str) -> Vec<u8> {
    signing_input("homeflight/v1/pair", channel_nameplate.as_bytes())
}

/// The bytes the binding signature of `role` signs: `homeflight/v1/pair-bind || 0x00 || h || role`, role
/// 0x01 inviter and 0x02 joiner (§9.5 key 3).
#[must_use]
pub fn binding_input(h: &Hash32, role: Role) -> Vec<u8> {
    let mut body = h.to_vec();
    body.push(match role {
        Role::Inviter => 1,
        Role::Joiner => 2,
    });
    signing_input(BINDING_DOMAIN, &body)
}

/// The four emoji indexes from `e = derive_key(EMOJI_CONTEXT, h)`: the first 24 bits, big-endian, as four
/// 6-bit indexes into [`EMOJIS`] (§9.6).
#[must_use]
pub fn emoji_indexes(e: &[u8; 32]) -> [usize; 4] {
    let bits = (usize::from(e[0]) << 16) | (usize::from(e[1]) << 8) | usize::from(e[2]);
    [18, 12, 6, 0].map(|shift| (bits >> shift) & 63)
}

/// A required enumerated field (§2.2 rule 4): an unknown value makes the message invalid.
pub(crate) fn enumerated(
    r: &mut Reader<'_>,
    allowed: core::ops::RangeInclusive<u64>,
) -> Result<u64, Error> {
    let v = r.uint()?;
    if allowed.contains(&v) {
        Ok(v)
    } else {
        Err(Error::BadRequest)
    }
}

/// A `bool` (`false` or `true`).
pub(crate) fn read_bool(r: &mut Reader<'_>) -> Result<bool, Error> {
    match r.skip()? {
        [0xf4] => Ok(false),
        [0xf5] => Ok(true),
        _ => Err(Error::BadRequest),
    }
}

pub(crate) fn write_bool(out: &mut Vec<u8>, v: bool) {
    out.push(if v { 0xf5 } else { 0xf4 });
}
