//! `Note::decode` and `ReceivePrefs::decode`: never panic, and every accepted input re-encodes to itself
//! and is a well-formed item.
#![no_main]

use hf_proto::common::check_item;
use hf_proto::control::ReceivePrefs;
use hf_proto::envelope::note::Note;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(note) = Note::decode(data) {
        assert_eq!(note.encode(), data);
        assert!(check_item(data).is_ok());
    }
    if let Ok(prefs) = ReceivePrefs::decode(data) {
        assert_eq!(prefs.encode(), data);
        assert!(check_item(data).is_ok());
    }
});
