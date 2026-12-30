//! `hf-note` text functions: never panic, cleaning is idempotent and only HTTPS may open alone.
#![no_main]

use hf_note::{Scheme, check_link, clean_text, first_url};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let link = check_link(&text);
    let cleaned = clean_text(&text);
    assert_eq!(clean_text(&cleaned), cleaned);
    for hidden in ['\u{202A}', '\u{202B}', '\u{202E}', '\u{200B}', '\u{2066}', '\u{FEFF}'] {
        assert!(!cleaned.contains(hidden));
    }
    if link.may_auto_open {
        assert_eq!(link.scheme, Scheme::Https);
    }
    if let Some(found) = first_url(&text) {
        assert!(!found.url.is_empty());
        assert_ne!(found.scheme, Scheme::Other);
    }
});
