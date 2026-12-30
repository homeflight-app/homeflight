//! Sealing the hold instructions (wire.md §5.1, §5.2 rule 1): one age object to the guardian's prekey
//! whose plaintext is `signed-hold`, signed by the sender's identity with domain `homeflight/v1/hold`.

use hf_proto::common::Id16;
use hf_proto::holder::{HoldInstructions, SignedHold};
use hf_proto::identity::prekey::SignedPrekey;
use hf_proto::limits::HOLD_MAX;

use super::PrekeySecret;
use super::age_io;
use crate::Error;
use crate::keys::IdentityKey;
use crate::verify;

/// Seals `instructions` for a guardian: signed with domain `homeflight/v1/hold` by `sender`, encoded and
/// encrypted as one age object to `guardian_prekey`, with no padding (§5.1).
///
/// # Errors
/// `Rejected` when the guardian's prekey recipient does not parse; `Internal` when age fails.
pub fn seal_hold(
    instructions: &HoldInstructions,
    sender: &IdentityKey,
    guardian_prekey: &SignedPrekey,
) -> Result<Vec<u8>, Error> {
    let signed = sender.sign(instructions.clone());
    let to = age_io::recipient(&guardian_prekey.unverified().recipient)?;
    age_io::seal(&to, &signed.encode())
}

/// Opens the hold instructions in `bytes` with the guardian's `prekeys`: tries each prekey in turn,
/// verifies the signature against key 2 and the target card, and refuses the instructions when key 9 is
/// not `own_device` or `hold_until` is not after `now`. The holder checks keys 1, 7 and 8 against the
/// hold head with `HoldInstructions::check` (§5.2 rule 2).
///
/// # Errors
/// `Rejected` when no prekey opens the object, the signature or target card fails, or keys 6 or 9 fail;
/// `BadRequest` when the plaintext is not a `signed-hold`.
pub fn open_hold(
    bytes: &[u8],
    prekeys: &[(u64, PrekeySecret)],
    own_device: &Id16,
    now: u64,
) -> Result<HoldInstructions, Error> {
    let plaintext = prekeys
        .iter()
        .find_map(|(_, secret)| age_io::open(&secret.0, bytes, HOLD_MAX).ok())
        .ok_or(Error::Rejected)?;
    let signed = SignedHold::decode(&plaintext)?;
    let verified = verify::hold(signed, now)?;
    let instructions = verified.into_signed().unverified().clone();
    if instructions.holder != *own_device || instructions.hold_until <= now {
        return Err(Error::Rejected);
    }
    Ok(instructions)
}
