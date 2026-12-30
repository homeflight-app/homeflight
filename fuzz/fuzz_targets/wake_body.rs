//! `WakeBody::decode`: never panics, and every accepted input re-encodes to itself and is a well-formed item.
#![no_main]

use hf_proto::common::check_item;
use hf_proto::push::WakeBody;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = WakeBody::decode(data) {
        assert_eq!(v.encode(), data);
        assert!(check_item(data).is_ok());
    }
    let _ = WakeBody::open(data, None, 1_800_000_000);
    let _ = WakeBody::open(data, Some(&[0; 16]), 1_800_000_000);
});
