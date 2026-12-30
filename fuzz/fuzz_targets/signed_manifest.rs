//! `SignedManifest::decode`, `decode_padded` and `open`: never panic; whatever is accepted re-encodes to itself.
#![no_main]

use hf_proto::common::check_item;
use hf_proto::envelope::chunk::chunk_count;
use hf_proto::envelope::header::EnvelopeHeader;
use hf_proto::envelope::manifest::{SignedManifest, open};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = SignedManifest::decode(data) {
        assert_eq!(v.encode(), data);
        assert!(check_item(data).is_ok());
    }
    if let Ok(v) = SignedManifest::decode_padded(data) {
        assert_eq!(v.encode_padded(), data);
        // Open it against a header made to agree with it, so that the checks of step 5 and 6 run.
        let m = v.unverified();
        let header = EnvelopeHeader {
            transfer_id: m.transfer_id,
            padded_size: m.padded_size.unwrap_or(0),
            prekey_created: m.prekey_created,
            chunk_count: chunk_count(m.padded_size.unwrap_or(0)).unwrap_or(0),
            ..EnvelopeHeader::default()
        };
        let _ = open(data, &header, &m.recipient, m.created);
    }
});
