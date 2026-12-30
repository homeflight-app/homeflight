//! The name a device gives itself in its card, as it is shown here.

use crate::partial::visible;

/// `name` in one line, without what draws nothing or reorders the rest; `?` when nothing is left to read. The wire
/// keeps it to 64 bytes, and this only takes away.
pub(crate) fn shown(name: &str) -> String {
    let line = hf_note::clean_text(name).replace(char::is_control, " ");
    let line = visible(&line);
    match line.trim_matches(|c: char| c.is_whitespace() || c == '\u{2800}') {
        "" => "?".to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn a_name_is_one_line_with_nothing_hidden() {
        for (name, want) in [
            ("Mum\u{200b}\u{2060}\u{200d}", "Mum"),
            ("\u{202e}muM\u{202c}", "muM"),
            ("Mum\n\t is here\u{1b}[2J", "Mum is here[2J"),
            ("  Mum \u{3000}\u{a0} PC ", "Mum PC"),
            ("M\u{34f}um\u{e0041}\u{e007f}", "Mum"),
            ("\u{200b}\u{2800} \u{3164}", "?"),
        ] {
            assert_eq!(shown(name), want, "{name:?}");
        }
    }

    #[test]
    fn an_ordinary_name_stays() {
        let scotland = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}";
        for name in [
            "Ana's PC / <1>",
            "Móvil",
            "山田",
            "👩\u{200d}💻",
            "می\u{200c}خواهم",
            scotland,
        ] {
            assert_eq!(shown(name), name);
        }
    }
}
