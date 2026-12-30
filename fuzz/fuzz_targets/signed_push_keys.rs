//! `SignedPushKeys::decode`: never panics, and every accepted input re-encodes to itself and is a well-formed item.
#![no_main]

use hf_proto::common::check_item;
use hf_proto::push::SignedPushKeys;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = SignedPushKeys::decode(data) {
        assert_eq!(v.encode(), data);
        assert!(check_item(data).is_ok());
        // Verification belongs to `hf-crypto`; a random input never has the pinned signature.
        let _ = hf_crypto::verify::push_keys(v, &[0; 32], 0);
    }
});
