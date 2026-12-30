//! `Invite::decode`: never panics, and every accepted input re-encodes to itself and is a well-formed item.
#![no_main]

use hf_proto::common::check_item;
use hf_proto::pairing::Invite;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = Invite::decode(data) {
        assert_eq!(v.encode(), data);
        assert!(check_item(data).is_ok());
    }
    if let Ok(s) = core::str::from_utf8(data) {
        if let Ok(v) = Invite::from_link(s) {
            assert_eq!(v.to_link(), s);
        }
    }
});
