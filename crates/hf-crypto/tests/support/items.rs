//! Verifying a signed item of any type by its CDDL rule name.

use hf_crypto::{Error, verify};
use hf_proto::common::{PublicKey, Signable, Signed};
use hf_proto::envelope::manifest::SignedManifest;
use hf_proto::holder::SignedHold;
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::prekey::SignedPrekey;
use hf_proto::push::SignedPushKeys;

/// The relay origin of every vector.
pub const ORIGIN: &str = "https://relay.example.org";
/// The "now" of every vector unless it says otherwise.
pub const NOW: u64 = 1_797_120_000;

/// The keys of the relay and of `hf-push` that items under test may be signed by.
pub struct Authorities {
    /// Push-key signing key.
    pub push: PublicKey,
}

fn decoded<T: Signable>(bytes: &[u8]) -> Result<Signed<T>, Error> {
    Signed::<T>::decode(bytes)
}

/// Decodes `bytes` as `rule` and verifies it; `None` when `rule` is not a signed type.
pub fn verify_item(
    rule: &str,
    bytes: &[u8],
    keys: &Authorities,
    now: u64,
) -> Option<Result<(), Error>> {
    let result = match rule {
        "signed-prekey" => {
            decoded::<_>(bytes).and_then(|s: SignedPrekey| verify::prekey(s, now).map(drop))
        }
        "signed-card" => decoded(bytes).and_then(|s: SignedCard| verify::card(s, now).map(drop)),
        "signed-manifest" => {
            decoded(bytes).and_then(|s: SignedManifest| verify::manifest(s).map(drop))
        }
        "signed-hold" => decoded(bytes).and_then(|s: SignedHold| verify::hold(s, now).map(drop)),
        "signed-push-keys" => decoded(bytes)
            .and_then(|s: SignedPushKeys| verify::push_keys(s, &keys.push, 0).map(drop)),
        _ => return None,
    };
    Some(result)
}

/// The relay and push keys of `signatures.json`.
pub fn authorities() -> Authorities {
    let public =
        |name: &str| super::arr(&super::find("signatures", name)["outputs"]["signer_public_key"]);
    Authorities {
        push: public("push-keys"),
    }
}
