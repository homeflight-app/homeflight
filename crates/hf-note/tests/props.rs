//! Property tests: no input panics, cleaning is idempotent and only HTTPS may open alone.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_note::{Scheme, check_link, clean_text, first_url};
use proptest::prelude::*;

fn text_piece() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("://".to_owned()),
        Just("http".to_owned()),
        Just("é".to_owned()),
        Just("😀".to_owned()),
        Just(" ".to_owned()),
        Just("\u{200D}".to_owned()),
        Just("\u{200C}".to_owned()),
        Just("\u{FE0F}".to_owned()),
        Just("\u{0645}".to_owned()),
        Just("\u{1F3F4}".to_owned()),
        Just("\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}".to_owned()),
        Just("\u{E007F}".to_owned()),
        any::<char>().prop_map(|c| c.to_string()),
    ]
}

fn note_text() -> impl Strategy<Value = String> {
    prop::collection::vec(text_piece(), 0..24).prop_map(|pieces| pieces.concat())
}

proptest! {
    #[test]
    fn no_input_panics(text in note_text()) {
        let link = check_link(&text);
        let cleaned = clean_text(&text);
        prop_assert_eq!(clean_text(&cleaned), cleaned.clone());
        for hidden in ['\u{202A}', '\u{202B}', '\u{202E}', '\u{200B}', '\u{2066}', '\u{FEFF}'] {
            prop_assert!(!cleaned.contains(hidden));
        }
        if link.may_auto_open {
            prop_assert_eq!(link.scheme, Scheme::Https);
        }
        if let Some(found) = first_url(&text) {
            prop_assert!(!found.url.is_empty());
            prop_assert_ne!(found.scheme, Scheme::Other);
        }
    }
}
