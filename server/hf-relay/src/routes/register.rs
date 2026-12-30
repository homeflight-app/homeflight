//! Registration and proof of work (§8.5): the stateless challenge and the checks of `hello` key 4.

use std::net::IpAddr;
use std::sync::Arc;

use hf_crypto::pow;
use hf_proto::Error;
use hf_proto::common::Ext;
use hf_proto::relay::{LiveHello, PowParams, PowSolution, Registration};

use crate::state::{CHALLENGE_LIFE, State};

/// `random(16) || issued (8, big endian) || MAC(16)`: 40 bytes, valid for 5 minutes.
///
/// # Errors
/// `Internal` when randomness fails.
pub fn new_challenge(state: &State) -> Result<Vec<u8>, Error> {
    let mut out = hf_crypto::random::bytes::<16>()
        .map_err(|_| Error::Internal)?
        .to_vec();
    out.extend_from_slice(&state.clock.now().to_be_bytes());
    out.extend_from_slice(&mac(state, &out));
    Ok(out)
}

fn mac(state: &State, body: &[u8]) -> [u8; 16] {
    let full = blake3::keyed_hash(&state.keys.challenge_mac, body);
    let mut out = [0; 16];
    out.copy_from_slice(&full.as_bytes()[..16]);
    out
}

/// The nonce and issue time of a challenge this relay made, less than 5 minutes old.
fn parse_challenge(state: &State, challenge: &[u8]) -> Option<([u8; 16], u64)> {
    let body: &[u8; 24] = challenge.get(..24)?.try_into().ok()?;
    let tag = challenge.get(24..)?;
    let issued = u64::from_be_bytes(body[16..].try_into().ok()?);
    let now = state.clock.now();
    let fresh = issued <= now && now - issued < CHALLENGE_LIFE;
    let genuine = tag.len() == 16 && blake3::Hash::from(pad(&mac(state, body))) == pad(tag);
    (fresh && genuine).then(|| (body[..16].try_into().unwrap_or_default(), issued))
}

fn pad(b: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out[..b.len()].copy_from_slice(b);
    out
}

/// Argon2id for `solution` on a blocking thread, at most `pow_concurrency` at once. The challenge is
/// only checked here; it is marked used by the caller once the proof holds.
async fn verify_pow(
    state: &Arc<State>,
    hello: &LiveHello,
    solution: PowSolution,
) -> Result<([u8; 16], u64), Error> {
    let permit = state
        .pow_permits
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| Error::Internal)?;
    let (state, key) = (state.clone(), hello.mailbox_key);
    let work = tokio::task::spawn_blocking(move || {
        // Held until it ends, also when its connection is gone before.
        let _permit = permit;
        let params = PowParams {
            memory_kib: state.config.pow.memory_kib,
            iterations: state.config.pow.iterations,
            bits: state.config.pow.bits,
            ext: Ext::default(),
        };
        let (mut found, mut replayed) = (None, false);
        let check = |challenge: &[u8]| match parse_challenge(&state, challenge) {
            Some((nonce, _)) if state.challenge_used(&nonce) => {
                replayed = true;
                false
            }
            Some(parsed) => {
                found = Some(parsed);
                true
            }
            None => false,
        };
        let result = pow::verify(&params, &key, &solution, check);
        if replayed {
            return Err(Error::Replay);
        }
        result.map_err(|_| Error::PowInvalid)?;
        found.ok_or(Error::PowInvalid)
    });
    work.await.map_err(|_| Error::Internal)?
}

/// Registers the mailbox of `hello` when the relay does not have it yet, with a proof of work.
///
/// # Errors
/// `PowRequired` without key 4, `RateLimited` over the per-IP registration limit (checked before any
/// Argon2id), `PowInvalid` for a stale or wrong proof, `Replay` for a challenge used before.
pub async fn registration(state: &Arc<State>, ip: IpAddr, hello: &LiveHello) -> Result<(), Error> {
    let id = hf_crypto::ids::mailbox_id(&hello.mailbox_key);
    if state.is_registered(&id) {
        return Ok(());
    }
    let reg = hello.registration.as_ref().ok_or(Error::PowRequired)?;
    let now = state.clock.now();
    let Registration::Pow(solution) = reg;
    state.limits.check_registration(ip, now)?;
    let (nonce, issued) = verify_pow(state, hello, solution.clone()).await?;
    state.use_challenge(nonce, issued)?;
    state.register(id, hello.mailbox_key)?;
    Ok(())
}
