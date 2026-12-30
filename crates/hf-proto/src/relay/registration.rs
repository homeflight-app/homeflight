//! Registration of a mailbox (wire.md §8.5): proof-of-work parameters and solution, and the inputs of
//! the Argon2id run. Argon2id itself runs in `hf-crypto`.

use crate::Error;
use crate::cbor::Reader;
use crate::common::{Ext, MapWriter, Message, PublicKey, codec, read_map, require};
use crate::limits::{
    POW_BITS_MAX, POW_M_MAX, POW_M_MIN, POW_P, POW_T_MAX, REG_CHALLENGE_MAX, REG_CHALLENGE_MIN,
    REGISTRATION_MAX, RELAY_SMALL_MAX,
};
use crate::pairing::enumerated;

/// Argon2id associated data of the proof of work (§8.5 rule 2).
pub const POW_ASSOCIATED_DATA: &str = "homeflight/v1/pow";

/// `pow-params = {1: 1 (Argon2id), 2: memory KiB, 3: iterations, 4: lanes, 5: bits}`
/// (`/v1/capabilities` key 3). Decoding enforces the caps of §8.5 rule 3: a client that cannot decode the
/// parameters treats the relay as unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowParams {
    /// Key 2: memory, KiB, 8 to 65536.
    pub memory_kib: u64,
    /// Key 3: iterations, 1 to 3.
    pub iterations: u64,
    /// Key 5: required leading zero bits, 0 to 12.
    pub bits: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Default for PowParams {
    /// The defaults of §8.5 rule 2.
    fn default() -> Self {
        PowParams {
            memory_kib: 4096,
            iterations: 1,
            bits: 7,
            ext: Ext::default(),
        }
    }
}

impl Message for PowParams {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (PowParams::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => _ = enumerated(r, 1..=1)?,
                2 => m.memory_kib = enumerated(r, POW_M_MIN..=POW_M_MAX)?,
                3 => m.iterations = enumerated(r, 1..=POW_T_MAX)?,
                4 => _ = enumerated(r, POW_P..=POW_P)?,
                5 => m.bits = enumerated(r, 0..=POW_BITS_MAX)?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b11_1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 1)
            .uint(2, self.memory_kib)
            .uint(3, self.iterations)
            .uint(4, POW_P)
            .uint(5, self.bits)
            .finish(&self.ext, out);
    }
}

codec!(PowParams, RELAY_SMALL_MAX);

/// `pow-solution = {1: registration challenge, 2: nonce}` (§8.5 rule 2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PowSolution {
    /// Key 1: the challenge of the connection's `challenge`, 16 to 64 bytes.
    pub challenge: Vec<u8>,
    /// Key 2: the nonce found.
    pub nonce: [u8; 16],
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PowSolution {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (PowSolution::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.challenge = r.bytes(REG_CHALLENGE_MIN, REG_CHALLENGE_MAX)?.to_vec(),
                2 => m.nonce = r.fixed()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.challenge)
            .bytes(2, &self.nonce)
            .finish(&self.ext, out);
    }
}

codec!(PowSolution, RELAY_SMALL_MAX);

/// The Argon2id password: `mailbox_pk || nonce` (§8.5 rule 2). The salt is the challenge.
#[must_use]
pub fn pow_password(mailbox_key: &PublicKey, nonce: &[u8; 16]) -> [u8; 48] {
    let mut out = [0u8; 48];
    out[..32].copy_from_slice(mailbox_key);
    out[32..].copy_from_slice(nonce);
    out
}

/// Leading zero bits of an Argon2id output, from bit 7 of byte 0 on (§8.5 rule 2).
#[must_use]
pub fn leading_zero_bits(output: &[u8]) -> u32 {
    let mut bits = 0;
    for b in output {
        bits += b.leading_zeros();
        if *b != 0 {
            break;
        }
    }
    bits
}

/// `registration = pow-solution` (`hello` key 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registration {
    /// A proof of work for a new registration.
    Pow(PowSolution),
}

impl Message for Registration {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        if r.at_map() {
            PowSolution::read(r).map(Registration::Pow)
        } else {
            Err(Error::BadRequest)
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Registration::Pow(p) => p.write(out),
        }
    }
}

codec!(Registration, REGISTRATION_MAX);
