//! The relay's keys and the `capabilities` body. Keys the configuration does not give are made at start
//! (development setup): a restart then changes them, which clients handle (§8.4 rule 4).

use hf_crypto::keys::{PushSigningKey, Signer};
use hf_proto::Error;
use hf_proto::limits::PUSH_KEY_MAX_LIFE;
use hf_proto::push::{PushKey, PushKeys, SignedPushKeys};
use hf_proto::relay::{Capabilities, Limits, PowParams};

use crate::config::Config;

/// The seed of the development signer; production refuses key lists signed with it.
pub const DEV_SIGNER_SEED: [u8; 32] = [0x1d; 32];
/// The development recipient: 32 bytes all equal to 1.
const DEV_RECIPIENT: &str = "age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq";

fn dev_signer() -> PushSigningKey {
    PushSigningKey::from_seed(&DEV_SIGNER_SEED)
}

/// Secrets and public data derived from the configuration.
pub struct Keys {
    /// Key of the MAC of registration challenges.
    pub challenge_mac: [u8; 32],
    /// The encoded `capabilities` body.
    pub capabilities: Vec<u8>,
}

impl Keys {
    /// Builds the keys and the `capabilities` body at time `now`.
    ///
    /// # Errors
    /// `BadRequest` for malformed hex or push keys, `Internal` when randomness fails.
    pub fn new(config: &Config, now: u64) -> Result<Keys, Error> {
        let capabilities = Capabilities {
            versions: vec![1],
            mailbox: config.mailbox.enabled,
            pow: PowParams {
                memory_kib: config.pow.memory_kib,
                iterations: config.pow.iterations,
                bits: config.pow.bits,
                ext: hf_proto::common::Ext::default(),
            },
            push_keys: push_keys(config, now)?,
            limits: Limits {
                pipe_wait: config.limits.pipe_wait_secs,
                free_quota: config.limits.free_quota,
                mailbox_transfer_max: config
                    .mailbox
                    .enabled
                    .then_some(config.mailbox.transfer_max),
                ext: hf_proto::common::Ext::default(),
            },
            iroh_relay: config.iroh_relay.clone(),
            ext: hf_proto::common::Ext::default(),
        };
        Ok(Keys {
            challenge_mac: hf_crypto::random::bytes()?,
            capabilities: capabilities.encode(),
        })
    }
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    (0..hex.len())
        .step_by(2)
        .map(|i| {
            hex.get(i..i + 2)
                .and_then(|p| u8::from_str_radix(p, 16).ok())
        })
        .collect()
}

/// The 32 bytes of an `age1...` recipient, without checking its checksum.
fn recipient_bytes(recipient: &str) -> Option<[u8; 32]> {
    const CHARS: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
    let data = recipient.strip_prefix("age1")?;
    let groups: Vec<u8> = data
        .bytes()
        .map(|c| {
            CHARS
                .iter()
                .position(|&x| x == c)
                .and_then(|i| u8::try_from(i).ok())
        })
        .collect::<Option<_>>()?;
    if groups.len() < 6 {
        return None;
    }
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0u32);
    for g in &groups[..groups.len() - 6] {
        acc = (acc << 5) | u32::from(*g);
        bits += 5;
        while bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
        }
    }
    out.try_into().ok()
}

fn is_development_key(recipient: &str) -> bool {
    recipient_bytes(recipient).is_some_and(|b| b.iter().all(|x| *x == b[0]))
}

/// Checks a production `push_keys_hex` at time `now`: it decodes to a signed list with at least one
/// key, not every key expired, no development key recipient, and not signed by the development signer.
///
/// # Errors
/// A message naming the problem, never the key or signature.
pub(crate) fn check_push_keys(hex: &str, now: u64) -> Result<(), String> {
    let bytes = decode_hex(hex).ok_or("push_keys_hex is not hex")?;
    let signed = SignedPushKeys::decode(&bytes).map_err(|_| "push_keys_hex does not decode")?;
    let keys = signed.unverified();
    if keys.keys.is_empty() {
        return Err("push_keys_hex has no key".into());
    }
    if keys.keys.iter().all(|k| k.not_after <= now) {
        return Err("push_keys_hex has no unexpired key".into());
    }
    if keys.keys.iter().any(|k| is_development_key(&k.recipient)) {
        return Err("push_keys_hex holds a development key".into());
    }
    if hf_crypto::sign::verify_signed(&dev_signer().public(), &signed) {
        return Err("push_keys_hex is signed by the development signer".into());
    }
    Ok(())
}

fn push_keys(config: &Config, now: u64) -> Result<SignedPushKeys, Error> {
    if let Some(hex) = &config.push_keys_hex {
        let bytes = decode_hex(hex).ok_or(Error::BadRequest)?;
        return SignedPushKeys::decode(&bytes);
    }
    let list = PushKeys {
        keys: vec![PushKey {
            key_id: 1,
            recipient: DEV_RECIPIENT.to_owned(),
            not_after: now + PUSH_KEY_MAX_LIFE,
            ext: hf_proto::common::Ext::default(),
        }],
        issued: now,
        ext: hf_proto::common::Ext::default(),
    };
    Ok(dev_signer().sign(list))
}
