//! Argon2id proof of work for mailbox registration (wire.md §8.5).
//!
//! The device searches nonces with [`solve`], which it can stop; the relay recomputes one Argon2id with
//! [`verify`]. Both refuse parameters above the client caps of rule 3 (`m = 65536`, `t = 3`, `p = 1`,
//! `bits = 12`): decoding `pow-params` already enforces them, and these checks also hold for parameters
//! built in code.

use argon2::{Algorithm, Argon2, AssociatedData, Block, ParamsBuilder, Version};
use hf_proto::common::{Ext, PublicKey};
use hf_proto::limits::{POW_BITS_MAX, POW_M_MAX, POW_M_MIN, POW_P, POW_T_MAX};
use hf_proto::relay::{
    POW_ASSOCIATED_DATA, PowParams, PowSolution, leading_zero_bits, pow_password,
};

use crate::Error;

/// Whether `params` are within the caps a device accepts to work on (§8.5 rule 3).
#[must_use]
pub fn within_caps(params: &PowParams) -> bool {
    (POW_M_MIN..=POW_M_MAX).contains(&params.memory_kib)
        && (1..=POW_T_MAX).contains(&params.iterations)
        && params.bits <= POW_BITS_MAX
}

/// The Argon2id instance of `params`, refused above the caps.
fn argon2(params: &PowParams) -> Result<Argon2<'static>, Error> {
    if !within_caps(params) {
        return Err(Error::TooLarge);
    }
    let m = u32::try_from(params.memory_kib).map_err(|_| Error::TooLarge)?;
    let t = u32::try_from(params.iterations).map_err(|_| Error::TooLarge)?;
    let p = u32::try_from(POW_P).map_err(|_| Error::TooLarge)?;
    let ad = AssociatedData::new(POW_ASSOCIATED_DATA.as_bytes()).map_err(|_| Error::Internal)?;
    let built = ParamsBuilder::new()
        .m_cost(m)
        .t_cost(t)
        .p_cost(p)
        .output_len(32)
        .data(ad)
        .build()
        .map_err(|_| Error::Internal)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, built))
}

fn output(
    argon: &Argon2<'_>,
    mailbox_key: &PublicKey,
    nonce: &[u8; 16],
    challenge: &[u8],
    memory: &mut [Block],
) -> Result<[u8; 32], Error> {
    let mut out = [0u8; 32];
    argon
        .hash_password_into_with_memory(
            &pow_password(mailbox_key, nonce),
            challenge,
            &mut out,
            memory,
        )
        .map_err(|_| Error::PowInvalid)?;
    Ok(out)
}

/// The memory of one Argon2id run, allocated once per solve or check.
fn memory(argon: &Argon2<'_>) -> Vec<Block> {
    vec![Block::default(); argon.params().block_count()]
}

/// The Argon2id output of `nonce` (§8.5 rule 2): `password = mailbox_pk || nonce`, `salt = challenge`,
/// associated data `homeflight/v1/pow`, 32 bytes.
///
/// # Errors
/// `TooLarge` above the caps, `PowInvalid` when Argon2id refuses the challenge as a salt.
pub fn argon2_output(
    params: &PowParams,
    mailbox_key: &PublicKey,
    nonce: &[u8; 16],
    challenge: &[u8],
) -> Result<[u8; 32], Error> {
    let argon = argon2(params)?;
    output(&argon, mailbox_key, nonce, challenge, &mut memory(&argon))
}

/// The first nonce, a 16-byte big-endian counter from 0, whose output starts with `params.bits` zero bits,
/// or `None` when `keep_going` says to stop. `keep_going` is asked before each Argon2id run with the number
/// of runs done so far: the caller stops when the challenge is about to expire (§8.5 rule 1), when the app
/// goes to the background, or to report progress.
///
/// # Errors
/// `TooLarge` when the relay asks above the caps: the device then treats the relay as unavailable.
/// `PowInvalid` when the challenge is not a valid salt.
pub fn solve(
    params: &PowParams,
    mailbox_key: &PublicKey,
    challenge: &[u8],
    mut keep_going: impl FnMut(u128) -> bool,
) -> Result<Option<PowSolution>, Error> {
    let argon = argon2(params)?;
    let mut memory = memory(&argon);
    for counter in 0..=u128::MAX {
        if !keep_going(counter) {
            return Ok(None);
        }
        let nonce = counter.to_be_bytes();
        let out = output(&argon, mailbox_key, &nonce, challenge, &mut memory)?;
        if u64::from(leading_zero_bits(&out)) >= params.bits {
            return Ok(Some(PowSolution {
                challenge: challenge.to_vec(),
                nonce,
                ext: Ext::default(),
            }));
        }
    }
    Err(Error::Internal)
}

/// The relay's check of a solution for `mailbox_key` under its own `params` (§8.5 rule 4).
/// `challenge_ok` is the relay's check of the challenge's MAC and age; it runs first, and Argon2id only
/// when it passes. The per-IP limit is the relay's and comes before this call.
///
/// # Errors
/// `TooLarge` for parameters above the caps; `PowInvalid` when `challenge_ok` refuses the challenge or the
/// output has fewer than `bits` leading zero bits.
pub fn verify(
    params: &PowParams,
    mailbox_key: &PublicKey,
    solution: &PowSolution,
    challenge_ok: impl FnOnce(&[u8]) -> bool,
) -> Result<(), Error> {
    if !within_caps(params) {
        return Err(Error::TooLarge);
    }
    if !challenge_ok(&solution.challenge) {
        return Err(Error::PowInvalid);
    }
    let out = argon2_output(params, mailbox_key, &solution.nonce, &solution.challenge)?;
    if u64::from(leading_zero_bits(&out)) >= params.bits {
        Ok(())
    } else {
        Err(Error::PowInvalid)
    }
}
