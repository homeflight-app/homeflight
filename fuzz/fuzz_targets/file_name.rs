//! `partial::sanitise`: never panics, and every name it returns is one safe file name on every system, which
//! a second pass leaves alone.
#![no_main]

use hf_core::partial::sanitise;
use libfuzzer_sys::fuzz_target;

fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|port| {
            stem.strip_prefix(port)
                .is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n))
        })
}

fuzz_target!(|name: &str| {
    if let Some(out) = sanitise(name) {
        assert!(!out.is_empty() && !out.starts_with('.') && !out.ends_with(['.', ' ']));
        assert!(out.len() <= 255 && out.encode_utf16().count() <= 255);
        assert!(!out.contains(['/', '\\', '<', '>', ':', '"', '|', '?', '*']));
        assert!(!out.chars().any(char::is_control));
        let invisible = |c| {
            matches!(c,
                '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}')
        };
        assert!(!out.chars().any(invisible));
        assert!(!out.contains("  "));
        assert!(!out.rsplit_once('.').is_some_and(|(_, end)| end.contains(['{', '}'])));
        assert!(!reserved(&out));
        assert_eq!(sanitise(&out).as_deref(), Some(out.as_str()));
    }
});
