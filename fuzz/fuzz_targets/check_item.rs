//! `check_item`: never panics on any input.
#![no_main]

use hf_proto::common::check_item;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = check_item(data);
});
