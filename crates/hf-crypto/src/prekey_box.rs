//! The box of a fresh prekey answered to a card query: XChaCha20-Poly1305 under a key derived
//! from the send token the answering device issued to the asker, with the asker's device id as
//! associated data. The relay only sees the relay token of that send token and cannot derive the key.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hf_proto::common::{Id16, SendToken};
use hf_proto::identity::prekey::SignedPrekey;

use crate::Error;
use crate::kdf;
use crate::random;

/// Nonce length: the XChaCha20-Poly1305 nonce.
const NONCE: usize = 24;

/// The box of `prekey`: its 24 random nonce bytes followed by the XChaCha20-Poly1305 ciphertext, with
/// `asker` as associated data.
///
/// # Errors
/// `Internal` when the nonce cannot be generated or the cipher fails.
pub fn seal(send_token: &SendToken, asker: &Id16, prekey: &SignedPrekey) -> Result<Vec<u8>, Error> {
    let key = Key::from(kdf::derive(kdf::PREKEY_REPLY, send_token));
    let cipher = XChaCha20Poly1305::new(&key);
    let nonce = random::bytes::<NONCE>()?;
    let body = prekey.encode();
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &body,
                aad: asker,
            },
        )
        .map_err(|_| Error::Internal)?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// The signed prekey in `bytes`, opened with `send_token` and `asker`.
///
/// # Errors
/// `Rejected` for any failure: too short, a bad tag, a different token or asker, or bytes that are not
/// a signed prekey.
pub fn open(send_token: &SendToken, asker: &Id16, bytes: &[u8]) -> Result<SignedPrekey, Error> {
    let (nonce, sealed) = bytes.split_at_checked(NONCE).ok_or(Error::Rejected)?;
    if sealed.len() < 16 {
        return Err(Error::Rejected);
    }
    let key = Key::from(kdf::derive(kdf::PREKEY_REPLY, send_token));
    let cipher = XChaCha20Poly1305::new(&key);
    let nonce: [u8; NONCE] = nonce.try_into().map_err(|_| Error::Rejected)?;
    let plain = cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: sealed,
                aad: asker,
            },
        )
        .map_err(|_| Error::Rejected)?;
    SignedPrekey::decode(&plain).map_err(|_| Error::Rejected)
}
