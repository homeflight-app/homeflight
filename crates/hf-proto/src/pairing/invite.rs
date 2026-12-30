//! The invite of a QR code or link and the typed code (wire.md §9.2, §9.3), with the base64url they use.

use core::fmt;

use crate::Error;
use crate::cbor::{Reader, write_text};
use crate::common::{Ext, MapWriter, Message, codec, read_map, require};
use crate::limits::{INVITE_MAX, RELAY_ORIGIN_MAX};

/// The page a link or QR code opens; the encoded invite follows in the fragment.
pub const INVITE_URL_PREFIX: &str = "https://homeflight.app/i#";

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// base64url without padding (RFC 4648 §5).
#[must_use]
pub fn base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(char::from(B64[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    out
}

fn sextet(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// Decodes base64url without padding. Only the canonical form is accepted (unused bits zero), so that
/// every accepted string is the encoding of what it decodes to.
///
/// # Errors
/// `BadRequest` on padding, any other character, a length of 1 mod 4, or non-zero unused bits.
pub fn from_base64url(s: &str) -> Result<Vec<u8>, Error> {
    if s.len() % 4 == 1 {
        return Err(Error::BadRequest);
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 2);
    for chunk in s.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= sextet(*c).ok_or(Error::BadRequest)? << (18 - 6 * i);
        }
        let len = chunk.len() - 1;
        if n & ((1 << (8 * (3 - len))) - 1) != 0 {
            return Err(Error::BadRequest);
        }
        out.extend_from_slice(&n.to_be_bytes()[1..=len]);
    }
    Ok(out)
}

/// `invite = {1: relay origin, 2: nameplate, 3: psk, 4: expires, 5: kind}` (§9.2 rule 1).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Invite {
    /// Key 1: relay origin of the rendezvous channel, 1 to 256 bytes.
    pub relay: String,
    /// Key 2: random nameplate.
    pub nameplate: [u8; 16],
    /// Key 3: psk for Noise `XXpsk3`.
    pub psk: [u8; 32],
    /// Key 4: expires.
    pub expires: u64,
    /// Key 5: 1 own device (QR only), 2 person, 3 folder.
    pub kind: u64,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

impl Message for Invite {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = Invite::default();
        let (mut seen, mut ext) = (0u64, Ext::default());
        read_map(r, Some(&[1, 2, 3, 4, 5]), &mut ext, |key, r| {
            match key {
                1 => r.text(1, RELAY_ORIGIN_MAX)?.clone_into(&mut m.relay),
                2 => m.nameplate = r.fixed()?,
                3 => m.psk = r.fixed()?,
                4 => m.expires = r.time()?,
                5 => m.kind = super::enumerated(r, 1..=3)?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        m.ext = ext;
        require(seen, 0b11_1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .field(1, |o| write_text(o, &self.relay))
            .bytes(2, &self.nameplate)
            .bytes(3, &self.psk)
            .uint(4, self.expires)
            .uint(5, self.kind)
            .finish(&self.ext, out);
    }
}

codec!(Invite, INVITE_MAX);

impl Invite {
    /// The link and QR text: [`INVITE_URL_PREFIX`] and base64url of the encoded invite (§9.2 rule 3).
    #[must_use]
    pub fn to_link(&self) -> String {
        format!("{INVITE_URL_PREFIX}{}", base64url(&self.encode()))
    }

    /// Decodes a link or QR text made by [`Invite::to_link`].
    ///
    /// # Errors
    /// `BadRequest` for another prefix, bad base64url or a bad invite.
    pub fn from_link(link: &str) -> Result<Self, Error> {
        let b64 = link
            .strip_prefix(INVITE_URL_PREFIX)
            .ok_or(Error::BadRequest)?;
        // Four characters per three bytes: refuse a long fragment before decoding it.
        if b64.len() as u64 > INVITE_MAX.div_ceil(3) * 4 {
            return Err(Error::BadRequest);
        }
        Self::decode(&from_base64url(b64)?)
    }

    /// The nameplate as it appears in the channel path and the Noise prologue: 22 base64url characters
    /// (§9.2 rule 5, §9.4 rule 2).
    #[must_use]
    pub fn channel(&self) -> String {
        base64url(&self.nameplate)
    }
}

/// A typed code `NNN NNN NNN`: a 3-digit nameplate, then the 6-digit SPAKE2 password (§9.3 rule 1).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairCode {
    digits: [u8; 9],
}

impl PairCode {
    /// A code from its 9 digits.
    ///
    /// # Errors
    /// `BadRequest` when a value is not a digit `0..=9`.
    pub fn new(digits: [u8; 9]) -> Result<Self, Error> {
        if digits.iter().all(|d| *d <= 9) {
            Ok(PairCode { digits })
        } else {
            Err(Error::BadRequest)
        }
    }

    /// Parses 9 ASCII digits, with any ASCII spaces between them (as shown or as typed).
    ///
    /// # Errors
    /// `BadRequest` on any other character or another number of digits.
    pub fn parse(s: &str) -> Result<Self, Error> {
        let mut digits = [0u8; 9];
        let mut n = 0;
        for c in s.bytes().filter(|c| *c != b' ') {
            let slot = digits.get_mut(n).ok_or(Error::BadRequest)?;
            if !c.is_ascii_digit() {
                return Err(Error::BadRequest);
            }
            *slot = c - b'0';
            n += 1;
        }
        if n == 9 {
            Ok(PairCode { digits })
        } else {
            Err(Error::BadRequest)
        }
    }

    fn ascii(&self, range: core::ops::Range<usize>) -> String {
        self.digits[range]
            .iter()
            .map(|d| char::from(b'0' + d))
            .collect()
    }

    /// The nameplate: the first 3 digits, as in the channel path `/v1/pair/{NNN}` and the prologue.
    #[must_use]
    pub fn nameplate(&self) -> String {
        self.ascii(0..3)
    }

    /// The SPAKE2 password: the last 6 digits as ASCII (§9.3 rule 5).
    #[must_use]
    pub fn password(&self) -> String {
        self.ascii(3..9)
    }
}

impl fmt::Display for PairCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} {}",
            self.ascii(0..3),
            self.ascii(3..6),
            self.ascii(6..9)
        )
    }
}

/// Without the psk or the nameplate: logs outlive the invite.
impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invite")
            .field("relay", &self.relay)
            .field("expires", &self.expires)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Without the digits: logs outlive the code.
impl fmt::Debug for PairCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairCode(..)")
    }
}
