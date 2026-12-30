//! The public half of the key that signs `hf-push` key lists (wire §11.1).

use hf_proto::common::PublicKey;

/// Its secret half is off the server. Another one needs a new version of every app.
pub(crate) const SIGNER: PublicKey = [
    0xce, 0x45, 0xb6, 0x08, 0xff, 0x27, 0xce, 0xfb, 0x2c, 0x2c, 0xc6, 0x45, 0x0d, 0x3e, 0xbd, 0xf4,
    0xd9, 0xd2, 0x21, 0x3e, 0x86, 0x24, 0xe3, 0x90, 0x0d, 0x97, 0xf3, 0xff, 0x67, 0x38, 0xd1, 0x2f,
];

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use hf_crypto::keys::{PushSigningKey, Signer};
    use hf_crypto::verify;
    use hf_proto::push::SignedPushKeys;

    use super::SIGNER;

    /// The list the project's relay publishes: public, in its capabilities.
    const LIST: &str = "825853a20181a3010102783e616765316b3364677970676b77763370717061356c77687677676e736b756d786d6c773079646c7a6d6c6737727666726e6d723266667173397135657330031a6d0cc345021a6b2b8fc558406a97943e30c8821506e7702832aa3841b75e22b9a6c92531bade501e21a2b6403cc91c4e9a983738f16f4cb12a5b8f248c01c29fa19e95f9ef6612ff9376230f";

    #[test]
    fn the_published_list_passes_with_this_key_and_not_with_the_development_one() {
        let list = || SignedPushKeys::decode(&hex::decode(LIST).unwrap()).unwrap();
        assert_eq!(verify::push_keys(list(), &SIGNER, 0).unwrap().keys.len(), 1);
        let dev = PushSigningKey::from_seed(&[0x1d; 32]).public();
        assert!(verify::push_keys(list(), &dev, 0).is_err());
    }
}
