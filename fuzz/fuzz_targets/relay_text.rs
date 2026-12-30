//! Relay header values and paths: `Route::parse`, `OwnerAuth::parse`, `QuotaStatusHeader::parse`,
//! `parse_hash_header` never panics, and every accepted value formats back to itself.
#![no_main]

use hf_proto::relay::{
    OwnerAuth, QuotaStatusHeader, Route, format_hash_header, parse_hash_header,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(s) = core::str::from_utf8(data) else { return };
    if let Ok(r) = Route::parse(s) {
        assert_eq!(r.target(), s);
    }
    if let Ok(h) = QuotaStatusHeader::parse(s) {
        assert_eq!(h.format(), s);
    }
    if let Ok(h) = parse_hash_header(s) {
        assert_eq!(format_hash_header(&h), s);
    }
    let mut parts = s.splitn(3, '\n');
    if let (Some(k), Some(t), Some(g)) = (parts.next(), parts.next(), parts.next()) {
        if let Ok(a) = OwnerAuth::parse(k, t, g) {
            let [k2, t2, g2] = a.headers();
            assert_eq!((k2.1.as_str(), t2.1.as_str(), g2.1.as_str()), (k, t, g));
        }
    }
});
