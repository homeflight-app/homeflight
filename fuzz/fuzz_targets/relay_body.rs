//! The other relay bodies, chosen by the first byte: `relay-error`, `token-update`, `pow-params`,
//! `registration`, `watch-request`, `watch-created`, `wake-request`, `mailbox-list`. Never panics, and every
//! accepted input re-encodes to itself and is a well-formed item.
#![no_main]

use hf_proto::common::check_item;
use hf_proto::relay::{
    MailboxList, PowParams, Registration, RelayError, TokenUpdate, WakeRequest, WatchCreated,
    WatchRequest,
};
use libfuzzer_sys::fuzz_target;

fn round_trip<T>(data: &[u8], decode: fn(&[u8]) -> Result<T, hf_proto::Error>, encode: fn(&T) -> Vec<u8>) {
    if let Ok(v) = decode(data) {
        assert_eq!(encode(&v), data);
        assert!(check_item(data).is_ok());
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((which, data)) = data.split_first() else { return };
    match which % 8 {
        0 => round_trip(data, RelayError::decode, RelayError::encode),
        1 => round_trip(data, TokenUpdate::decode, TokenUpdate::encode),
        2 => round_trip(data, PowParams::decode, PowParams::encode),
        3 => round_trip(data, Registration::decode, Registration::encode),
        4 => round_trip(data, WatchRequest::decode, WatchRequest::encode),
        5 => round_trip(data, WatchCreated::decode, WatchCreated::encode),
        6 => round_trip(data, WakeRequest::decode, WakeRequest::encode),
        _ => round_trip(data, MailboxList::decode, MailboxList::encode),
    }
});
