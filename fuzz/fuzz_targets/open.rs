//! `Opener::open` on mutated vector heads, as B with the prekeys of `manifest-kind1` and
//! `resent-manifest`: never panics; a head that opens has passed every check of §4.6 steps 3 to 6.
#![no_main]

use hf_crypto::envelope::{Opener, PrekeySecret, TagKey};
use hf_crypto::ids::device_id;
use hf_proto::envelope::header::Head;
use libfuzzer_sys::fuzz_target;

const PREKEYS: [&str; 2] = [
    "AGE-SECRET-KEY-PQ-15V3SWR34CATH7LTX0ZYZFK8LARYTLTXCC82GFYH7SPZ0YCL6MGVQ5URTE9",
    "AGE-SECRET-KEY-PQ-1QWS4PS6HCAV50WSG8NS465YMGZEGGWR2LZZYZ4PL0SY23V8AZMJSX3NDWT",
];
const BOB: [u8; 32] = [
    0x91, 0x1d, 0xbd, 0xfc, 0xdf, 0x37, 0x69, 0x15, 0x9a, 0x35, 0x66, 0x28, 0x16, 0xbf, 0x7c, 0xed,
    0x4a, 0x6f, 0x8e, 0xf6, 0x88, 0x32, 0xeb, 0x66, 0x0d, 0xe9, 0x6e, 0x09, 0x24, 0xe4, 0x4c, 0xf1,
];
const ALICE: [u8; 32] = [
    0x4e, 0xed, 0xd8, 0xbc, 0xf2, 0x41, 0xb8, 0xaa, 0xe4, 0x3c, 0xc7, 0x2e, 0x77, 0x66, 0xf3, 0xdc,
    0x50, 0x14, 0x0d, 0x42, 0x4a, 0x7b, 0x25, 0x5f, 0x56, 0x27, 0x78, 0x21, 0xcd, 0x0d, 0xd9, 0x13,
];
const TOKEN: [u8; 16] = [
    0xee, 0x69, 0x86, 0x55, 0x81, 0xd9, 0xa4, 0x82, 0xc7, 0x17, 0x47, 0x07, 0x10, 0x85, 0x41, 0x73,
];
const NOW: u64 = 1_797_123_600;

fuzz_target!(|data: &[u8]| {
    let Ok(head) = Head::receive(data) else {
        return;
    };
    let own = device_id(&BOB);
    for secret in PREKEYS {
        let Ok(prekey) = PrekeySecret::from_secret(secret) else {
            return;
        };
        if let Ok(opener) = Opener::open(&head, &prekey, &own, NOW, |m| {
            (m.sender == ALICE).then_some(TagKey::Token(TOKEN))
        }) {
            assert_eq!(opener.manifest().transfer_id, head.header.transfer_id);
        }
    }
});
