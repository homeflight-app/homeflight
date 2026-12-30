//! Signature checks that turn each `Signed<T>` into a `Verified<T>`, with the domain of its type and the
//! key wire.md names for it, always over the body as received (§2.3), together with the checks that the
//! item's own fields, the clock and the expected key allow. This module is the only place that builds a
//! `Verified`. Checks that need stored state (pinning, `seq`, list membership) are the caller's.
//!
//! Errors: `rejected` for device items (§4.6 tells no reason) and `auth-failed` for relay authentication.

mod relay;

use std::str::FromStr;

use hf_proto::Error;
use hf_proto::common::{Signed, Verified, VerifyCap};
use hf_proto::envelope::manifest::{Manifest, SignedManifest};
use hf_proto::holder::{HoldInstructions, SignedHold};
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::identity::prekey::{Prekey, SignedPrekey};
use hf_proto::limits::CLOCK_SKEW_MANIFEST;

pub use relay::{live_hello, owner_request, pipe_get_request, push_keys};

use crate::sign::verify_signed;

/// `signed` as [`Verified`] when `ok` holds.
fn checked<T>(
    signed: Signed<T>,
    ok: impl FnOnce(&Signed<T>) -> bool,
) -> Result<Verified<T>, Error> {
    signed.verify_with(&VerifyCap::for_hf_crypto(), ok)
}

/// A prekey signed by the identity it names, created at most 48 hours after `now`, whose `recipient` is an
/// `age::pq` recipient (§3.2 rule 3).
///
/// # Errors
/// `Rejected` when the signature does not verify, the prekey is from the future or its recipient is not
/// an `age::pq` recipient.
pub fn prekey(signed: SignedPrekey, now: u64) -> Result<Verified<Prekey>, Error> {
    checked(signed, |p| prekey_ok(p, now))
}

fn prekey_ok(p: &Signed<Prekey>, now: u64) -> bool {
    let prekey = p.unverified();
    prekey.created <= now.saturating_add(CLOCK_SKEW_MANIFEST)
        && age::pq::Recipient::from_str(&prekey.recipient).is_ok()
        && verify_signed(&prekey.identity, p)
}

/// A card signed by its identity, carrying a prekey of the same identity that passes [`prekey`] (§3.3
/// rule 1). A `Verified<Card>` is self-consistent under the identity it names; it is not checked here
/// against a pinned identity, its `seq` against the last one seen, or its relays and features.
///
/// # Errors
/// `Rejected` when either signature fails, the prekey names another identity or is from the future.
pub fn card(signed: SignedCard, now: u64) -> Result<Verified<Card>, Error> {
    checked(signed, |c| card_ok(c, now))
}

fn card_ok(c: &Signed<Card>, now: u64) -> bool {
    let card = c.unverified();
    verify_signed(&card.identity, c)
        && card.prekey.unverified().identity == card.identity
        && prekey_ok(&card.prekey, now)
}

/// A manifest signed by its sender key (§4.3). The receiver then checks that the sender is the one of the
/// relation the sender tag matched (§4.2, §4.6).
///
/// # Errors
/// `Rejected` when the signature does not verify.
pub fn manifest(signed: SignedManifest) -> Result<Verified<Manifest>, Error> {
    checked(signed, |s| verify_signed(&s.unverified().sender, s))
}

/// Holder instructions signed by their sender, with a target card that passes [`card`] (§5.1).
///
/// # Errors
/// `Rejected` when either fails.
pub fn hold(signed: SignedHold, now: u64) -> Result<Verified<HoldInstructions>, Error> {
    checked(signed, |s| {
        let h = s.unverified();
        verify_signed(&h.sender, s) && card_ok(&h.target, now)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use hf_proto::Error;
    use hf_proto::identity::prekey::Prekey;

    use crate::envelope::PrekeySecret;
    use crate::keys::{IdentityKey, Signer};

    fn prekey(recipient: String) -> Result<(), Error> {
        let key = IdentityKey::generate().unwrap();
        let signed = key.sign(Prekey {
            identity: key.public(),
            created: 1,
            recipient,
            ..Prekey::default()
        });
        super::prekey(signed, 1).map(|_| ())
    }

    #[test]
    fn prekey_recipient_must_be_age_pq() {
        assert_eq!(prekey(PrekeySecret::generate().recipient()), Ok(()));
        let x25519 = "age1fjjnxj7wn4mq2qhewwe9g0flw3wz75yvs3wpf5xuj34lrs0ev5aq7a6vgn";
        for bad in ["age1pq1example", x25519, ""] {
            assert_eq!(prekey(bad.into()), Err(Error::Rejected), "{bad}");
        }
    }
}
