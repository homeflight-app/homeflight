//! Ed25519 secret keys (wire.md §3.1, §8.1, §11.1). Each role has its own type, and each type signs
//! only the domains of its role (§14, §8.1 rule 1: mailbox keys are never the identity): signed types
//! through [`SignedBy`], the other domains through one method each (in [`crate::sign`]). There is no
//! public way to sign raw bytes. Secret types are neither `Clone` nor printed by `Debug`, and are zeroized
//! on drop.
//!
//! A key of the wrong role does not compile:
//!
//! ```compile_fail,E0277
//! use hf_crypto::keys::MailboxKey;
//! use hf_proto::identity::card::Card;
//! let mailbox = MailboxKey::from_seed(&[1; 32]);
//! let _ = mailbox.sign(Card::default());
//! ```
//!
//! nor does copying a secret key:
//!
//! ```compile_fail,E0599
//! use hf_crypto::keys::IdentityKey;
//! let key = IdentityKey::from_seed(&[1; 32]);
//! let _copy = key.clone();
//! ```

use ed25519_dalek::{Signer as _, SigningKey};
use hf_proto::common::{PublicKey, Signable, Signature, Signed};
use hf_proto::envelope::manifest::Manifest;
use hf_proto::holder::HoldInstructions;
use hf_proto::identity::card::Card;
use hf_proto::identity::prekey::Prekey;
use hf_proto::push::PushKeys;
use zeroize::Zeroizing;

use crate::Error;

pub(crate) mod sealed {
    use hf_proto::common::Signature;

    /// Only this crate's key and signed types.
    pub trait Sealed {}

    /// Pure Ed25519 over a message that already carries its domain. Unreachable outside the crate.
    pub trait SignRaw {
        fn sign_message(&self, message: &[u8]) -> Signature;
    }
}

/// An Ed25519 secret key of one of the roles below.
pub trait Signer: sealed::SignRaw {
    /// The public key.
    fn public(&self) -> PublicKey;
}

/// A signed type whose domain keys of role `K` sign (§14). Sealed: only this crate says which role signs
/// which type.
pub trait SignedBy<K>: Signable + sealed::Sealed {}

macro_rules! secret_key {
    ($($(#[$doc:meta])* $name:ident: $($signed:ty),*;)*) => {$(
        $(#[$doc])*
        pub struct $name(SigningKey);

        impl $name {
            /// A new key from the operating system's generator (§2.5).
            ///
            /// # Errors
            /// `Internal` when the generator fails.
            pub fn generate() -> Result<Self, Error> {
                let mut seed = Zeroizing::new([0; 32]);
                getrandom::fill(&mut *seed).map_err(|_| Error::Internal)?;
                Ok(Self(SigningKey::from_bytes(&seed)))
            }

            /// The key with this 32-byte seed (RFC 8032 secret key), as kept by the platform key store.
            #[must_use]
            pub fn from_seed(seed: &[u8; 32]) -> Self {
                Self(SigningKey::from_bytes(seed))
            }

            /// The 32-byte seed, for the platform key store only.
            #[must_use]
            pub fn to_seed(&self) -> Zeroizing<[u8; 32]> {
                Zeroizing::new(self.0.to_bytes())
            }

            /// Signs `value` with the domain of its type and wraps it as a `signed<T>`. Only the types
            /// this role signs compile.
            pub fn sign<T: SignedBy<Self>>(&self, value: T) -> Signed<T> {
                let sig = sealed::SignRaw::sign_message(self, &value.bytes_to_sign());
                Signed::new(value, sig)
            }
        }

        impl sealed::SignRaw for $name {
            fn sign_message(&self, message: &[u8]) -> Signature {
                self.0.sign(message).to_bytes()
            }
        }

        impl Signer for $name {
            fn public(&self) -> PublicKey {
                self.0.verifying_key().to_bytes()
            }
        }

        $(
            impl sealed::Sealed for $signed {}
            impl SignedBy<$name> for $signed {}
        )*

        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.public()).finish()
            }
        }
    )*};
}

secret_key! {
    /// A device's identity key: signs the card, prekeys, manifests, holder instructions and the pairing
    /// binding.
    IdentityKey: Prekey, Card, Manifest, HoldInstructions;
    /// A device's mailbox key on one relay: owner requests and live hello.
    MailboxKey: ;
    /// A device's iroh node key: the node proofs.
    NodeKey: ;
    /// The offline key that signs the `hf-push` key list.
    PushSigningKey: PushKeys;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{IdentityKey, MailboxKey, Signer};

    #[test]
    fn seed_round_trip_and_debug_shows_only_the_public_key() {
        let k = IdentityKey::generate().unwrap();
        let again = IdentityKey::from_seed(&k.to_seed());
        assert_eq!(k.public(), again.public());
        let shown = format!("{k:?}");
        assert_eq!(shown, format!("IdentityKey({:?})", k.public()));
        assert!(!shown.contains(&format!("{:?}", *k.to_seed())));
        assert_ne!(k.public(), MailboxKey::generate().unwrap().public());
    }
}
