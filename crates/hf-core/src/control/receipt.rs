//! What a target signed to a guardian, passed on to the sender (wire.md §4.6, §5.2 rule 10).

use hf_crypto::ids::device_id;
use hf_crypto::verify;
use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::control::Control;
use hf_proto::envelope::manifest::{KIND_CONTROL, SignedManifest};

/// The longest receipt passed on or read: a signed `ack` takes some 300 bytes.
pub(crate) const RECEIPT_MAX: usize = 1024;

/// The transfer and the manifest hash that `receipt` acknowledges, when `target` signed it and addressed it
/// to `guardian`, the device that brings it. When it was signed does not matter: the hash is of one send.
pub(crate) fn read(
    receipt: &[u8],
    target: &PublicKey,
    guardian: &PublicKey,
) -> Option<(Id16, Hash32)> {
    if receipt.len() > RECEIPT_MAX {
        return None;
    }
    let signed = verify::manifest(SignedManifest::decode(receipt).ok()?).ok()?;
    let mine = signed.sender == *target && signed.recipient == device_id(guardian);
    if !mine || signed.kind != KIND_CONTROL {
        return None;
    }
    match Control::decode(signed.control.as_deref()?).ok()? {
        Control::Ack(ack) => Some((ack.transfer, ack.manifest_hash)),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use hf_crypto::keys::{IdentityKey, Signer};
    use hf_proto::common::Ext;
    use hf_proto::control::{Ack, Cancel};
    use hf_proto::envelope::manifest::Manifest;

    use super::*;

    const SENT: (Id16, Hash32) = ([1; 16], [2; 32]);

    fn signed(by: &IdentityKey, to: &PublicKey, control: Vec<u8>) -> Vec<u8> {
        let manifest = Manifest {
            transfer_id: [9; 16],
            kind: KIND_CONTROL,
            sender: by.public(),
            recipient: device_id(to),
            created: 1000,
            expires: 2000,
            prekey_created: 1000,
            control: Some(control),
            ..Manifest::default()
        };
        by.sign(manifest).encode()
    }

    fn ack() -> Vec<u8> {
        let ack = Ack {
            transfer: SENT.0,
            manifest_hash: SENT.1,
            received: 1000,
            receipt: None,
            ext: Ext::default(),
        };
        ack.encode()
    }

    #[test]
    fn only_what_the_target_signed_to_that_guardian_is_a_receipt() {
        let [target, guardian, other] = [3, 4, 5].map(|n| IdentityKey::from_seed(&[n; 32]));
        let (by, to) = (target.public(), guardian.public());
        let good = signed(&target, &to, ack());
        assert_eq!(read(&good, &by, &to), Some(SENT));
        for signer in [&guardian, &other] {
            assert_eq!(read(&signed(signer, &to, ack()), &by, &to), None);
        }
        let elsewhere = signed(&target, &other.public(), ack());
        assert_eq!(read(&elsewhere, &by, &to), None, "said to another");
        let cancel = Cancel {
            transfer: SENT.0,
            reason: 1,
            ext: Ext::default(),
        };
        let cancel = signed(&target, &to, cancel.encode());
        assert_eq!(read(&cancel, &by, &to), None, "not an ack");
        for cut in 0..good.len() {
            assert_eq!(read(&good[..cut], &by, &to), None, "cut at {cut}");
        }
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert_eq!(read(&bad, &by, &to), None, "changed at {at}");
        }
        let long = [good, vec![0; RECEIPT_MAX]].concat();
        assert_eq!(read(&long, &by, &to), None);
    }
}
