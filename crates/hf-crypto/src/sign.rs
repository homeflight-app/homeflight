//! Signatures with domain separation (wire.md §2.3, §14): the signed message is `domain || 0x00 || body`,
//! pure Ed25519, checked with strict verification (rule 4). The signing methods below build the bytes of
//! each domain that is not a `signed<T>` from typed inputs, one method per row of §14, on the key type of
//! that row; signed types are signed with `sign` of their key type ([`crate::keys::SignedBy`]).

use ed25519_dalek::{Signature as DalekSignature, VerifyingKey};
use hf_proto::common::{Hash32, PublicKey, Signable, Signature, Signed, signing_input};
use hf_proto::pairing::{Role, binding_input};
use hf_proto::relay::{
    OwnerAuth, live_hello_input, live_hello_tbs, node_proof_input, owner_request_input,
    owner_request_tbs,
};

use crate::keys::sealed::SignRaw;
use crate::keys::{IdentityKey, MailboxKey, NodeKey, Signer};

impl IdentityKey {
    /// The pairing binding over `h || role` (§9.5).
    #[must_use]
    pub fn sign_pair_binding(&self, h: &Hash32, role: Role) -> Signature {
        self.sign_message(&binding_input(h, role))
    }
}

impl MailboxKey {
    /// The `HF-Key`, `HF-Time` and `HF-Sig` of an owner request (§8.3).
    #[must_use]
    pub fn sign_owner_request(
        &self,
        method: &str,
        path: &str,
        origin: &str,
        time: u64,
        body_hash: &Hash32,
    ) -> OwnerAuth {
        let tbs = owner_request_tbs(method, path, origin, time, body_hash);
        OwnerAuth {
            key: self.public(),
            time,
            sig: self.sign_message(&owner_request_input(&tbs)),
        }
    }

    /// `hello` key 2, over `live-hello-tbs` with this key (§8.4 rule 2).
    #[must_use]
    pub fn sign_live_hello(
        &self,
        nonce: &[u8; 32],
        origin: &str,
        node_id: &PublicKey,
    ) -> Signature {
        let tbs = live_hello_tbs(nonce, origin, &self.public(), node_id);
        self.sign_message(&live_hello_input(&tbs))
    }
}

impl NodeKey {
    /// `hello` key 7, over the same `live-hello-tbs` as the mailbox key's (§8.4 rule 2).
    #[must_use]
    pub fn sign_live_hello_proof(
        &self,
        nonce: &[u8; 32],
        origin: &str,
        mailbox_key: &PublicKey,
    ) -> Signature {
        let tbs = live_hello_tbs(nonce, origin, mailbox_key, &self.public());
        self.sign_message(&node_proof_input(&tbs))
    }
}

/// Signs any message with any key: for this crate's tests and vectors only.
#[cfg(feature = "test-util")]
#[doc(hidden)]
pub fn sign_raw(key: &impl Signer, domain: &str, body: &[u8]) -> Signature {
    key.sign_message(&signing_input(domain, body))
}

/// Whether `sig` is `public`'s signature over `domain || 0x00 || body`.
#[must_use]
pub fn verify(public: &PublicKey, domain: &str, body: &[u8], sig: &Signature) -> bool {
    verify_message(public, &signing_input(domain, body), sig)
}

/// The point of `bytes` when they are its canonical encoding and it is not of small order (§2.3 rule 4).
/// `VerifyingKey::from_bytes` alone accepts `y >= p`.
fn strict_point(bytes: &[u8; 32]) -> Option<VerifyingKey> {
    let key = VerifyingKey::from_bytes(bytes).ok()?;
    (key.to_edwards().compress().to_bytes() == *bytes && !key.is_weak()).then_some(key)
}

/// Whether `sig` is `public`'s signature over `message`, which already carries its domain (the `*_input`
/// functions of `hf-proto`). Strict: rejects a non-canonical `S`, a non-canonical or small-order key, and
/// a non-canonical or small-order `R`.
#[must_use]
pub fn verify_message(public: &PublicKey, message: &[u8], sig: &Signature) -> bool {
    let mut r = [0; 32];
    r.copy_from_slice(&sig[..32]);
    strict_point(&r).is_some()
        && strict_point(public).is_some_and(|key| {
            key.verify_strict(message, &DalekSignature::from_bytes(sig))
                .is_ok()
        })
}

/// Whether the signature of `signed` verifies under `public`, over the body as received.
#[must_use]
pub fn verify_signed<T: Signable>(public: &PublicKey, signed: &Signed<T>) -> bool {
    verify_message(public, &signed.signed_bytes(), signed.sig())
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::VerifyingKey;

    /// `y = p + 3`: `from_bytes` decodes it to a point that is not of small order; the check refuses it.
    #[test]
    fn non_canonical_key_is_refused() {
        let mut y = [0xff; 32];
        y[0] = 0xf0;
        y[31] = 0x7f;
        assert!(VerifyingKey::from_bytes(&y).is_ok_and(|k| !k.is_weak()));
        assert!(super::strict_point(&y).is_none());
        let mut canonical = [0; 32];
        canonical[0] = 3;
        assert!(super::strict_point(&canonical).is_some());
    }
}
