//! Table tests of `clean_text` and `first_url`.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::time::{Duration, Instant};

use hf_note::{Scheme, clean_text, first_url};

#[test]
fn invisible_format_characters_go() {
    let dirty = "a\u{202E}b\u{202C}c\u{2066}d\u{2069}e\u{200B}f\u{00AD}g\u{FEFF}h";
    assert_eq!(clean_text(dirty), "abcdefgh");
    assert_eq!(clean_text("\u{202A}bidi\u{202C}"), "bidi");
}

#[test]
fn first_url_after_a_multibyte_character() {
    assert_eq!(
        first_url("éhttp://x.example").expect("a URL").url,
        "http://x.example/"
    );
    assert_eq!(first_url("¡http://a.b").expect("a URL").url, "http://a.b/");
}

#[test]
fn ordinary_text_is_left_alone() {
    let text = "Factura de año nuevo:\n\t¿la pagas?\u{301}";
    assert_eq!(clean_text(text), text);
}

#[test]
fn the_first_url_of_a_text_is_found() {
    let link =
        first_url("Your bank: https://bank.example/account?x=1 and click there").expect("a URL");
    assert_eq!(link.url, "https://bank.example/account?x=1");
    assert_eq!(link.display_host, "bank.example");
    assert_eq!(link.scheme, Scheme::Https);
    assert!(link.may_auto_open);
}

#[test]
fn punctuation_around_a_url_is_not_part_of_it() {
    assert_eq!(
        first_url("look (https://bank.example).")
            .expect("a URL")
            .url,
        "https://bank.example/"
    );
    assert_eq!(
        first_url("here: https://bank.example/x. And nothing more")
            .expect("a URL")
            .url,
        "https://bank.example/x"
    );
}

#[test]
fn an_http_url_inside_a_text_keeps_its_warning() {
    let link = first_url("link http://bank.example/").expect("a URL");
    assert_eq!(link.scheme, Scheme::Http);
    assert!(!link.may_auto_open);
}

#[test]
fn text_without_a_url_has_none() {
    assert_eq!(first_url("Hola, ¿qué tal?"), None);
    assert_eq!(first_url("javascript: alert(1)"), None);
    assert_eq!(first_url(""), None);
    assert_eq!(first_url("https://"), None);
}

#[test]
fn the_new_invisible_characters_go() {
    let dirty = "a\u{034F}b\u{115F}c\u{1160}d\u{3164}e\u{FFA0}f\u{E0001}g\u{E007F}h\u{E0100}i";
    assert_eq!(clean_text(dirty), "abcdefgh\u{E0100}i");
}

#[test]
fn one_huge_candidate_does_not_hang() {
    // `x://` is no candidate at all; `xy://` is one, and the old shrink-and-reparse loop parsed it
    // 65 536 times. One parse of a 64 KiB host costs about 80 ms in debug inside the url crate, so
    // the bound for it is loose on purpose.
    for (scheme, limit_ms) in [("x", 50), ("xy", 500)] {
        let text = format!("{scheme}://{}", "a".repeat(64 * 1024));
        let started = Instant::now();
        assert_eq!(first_url(&text), None);
        assert!(
            started.elapsed() < Duration::from_millis(limit_ms),
            "{scheme}:// took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn at_most_sixty_four_candidates_are_parsed() {
    let junk = |count: usize| format!("{}https://bank.example/", "xy://a ".repeat(count));
    assert_eq!(
        first_url(&junk(63)).expect("a URL").display_host,
        "bank.example"
    );
    assert_eq!(first_url(&junk(64)), None);
}

#[test]
fn control_characters_go_but_line_feed_and_tab() {
    assert_eq!(clean_text("a\u{1b}[2Jb\u{8}c\0"), "a[2Jbc");
    assert_eq!(clean_text("a\u{7f}b\u{85}c\u{9b}2Jd"), "abc2Jd");
    assert_eq!(clean_text("one\r\n\ttwo\n"), "one\n\ttwo\n");
    assert_eq!(clean_text("a\u{206A}b\u{FFF9}c"), "abc");
    for text in ["👍🏽 ❤️ 🇪🇸", "שלום עולם", "مرحبا بالعالم"] {
        assert_eq!(clean_text(text), text);
    }
}

#[test]
fn emoji_and_words_written_with_invisible_characters_arrive_as_written() {
    for text in [
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}", // family
        "\u{1F3C3}\u{1F3FD}\u{200D}\u{2640}\u{FE0F}",                   // runner with a tone
        "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",                           // rainbow flag
        "\u{1F469}\u{200D}\u{2764}\u{FE0F}\u{200D}\u{1F468}",           // couple
        "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}", // Scotland
        "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}", // Persian: I want
        "\u{0915}\u{094D}\u{200D}\u{0937}",                             // Hindi: half ka
    ] {
        assert_eq!(clean_text(text), text);
        let among = format!("a {text}, b\n{text}");
        assert_eq!(clean_text(&among), among);
    }
}

#[test]
fn invisible_characters_that_write_nothing_go() {
    for (dirty, clean) in [
        ("pay\u{200B}\u{200D}pal\u{200C}", "paypal"),
        ("pay\u{E0067}\u{E007F}pal", "paypal"),
        ("\u{1F600}\u{200D}a\u{200D}\u{1F600}", "\u{1F600}a\u{1F600}"),
        ("1\u{FE0F}\u{200D}\u{1F600}", "1\u{FE0F}\u{1F600}"),
        ("\u{0645}\u{200C} \u{200C}\u{0645}", "\u{0645} \u{0645}"),
        ("\u{0645}\u{200C}\u{0915}", "\u{0645}\u{0915}"),
        ("\u{1F600}\u{200C}\u{1F600}", "\u{1F600}\u{1F600}"),
        // Many in a row hide as much as elsewhere: one is left.
        (
            "\u{1F468}\u{200D}\u{200C}\u{200D}\u{1F469}",
            "\u{1F468}\u{200D}\u{1F469}",
        ),
        // Tags with no end, of no flag, and with no black flag before.
        ("\u{1F3F4}\u{E0067}\u{E0062}", "\u{1F3F4}"),
        ("\u{1F3F4}\u{E0068}\u{E0069}\u{E007F}", "\u{1F3F4}"),
        (
            "\u{1F600}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
            "\u{1F600}",
        ),
        // The direction controls, also between such letters.
        ("\u{0645}\u{202E}\u{200F}\u{0645}", "\u{0645}\u{0645}"),
    ] {
        assert_eq!(clean_text(dirty), clean, "{dirty:?}");
    }
}

#[test]
fn a_link_keeps_no_joiner() {
    let link = "https://ba\u{200D}nk.example/\u{0645}\u{200C}\u{0645}/\u{1F468}\u{200D}\u{1F469}";
    let clean = "https://bank.example/\u{0645}\u{0645}/\u{1F468}\u{1F469}";
    assert_eq!(clean_text(link), clean);
    assert_eq!(
        clean_text("ht\u{200D}tps:\u{200C}//bank.example"),
        "https://bank.example"
    );
    let around = format!("\u{1F468}\u{200D}\u{1F469} {link}");
    let seen = clean_text(&around);
    assert_eq!(seen, format!("\u{1F468}\u{200D}\u{1F469} {clean}"));
    assert_eq!(first_url(&seen), first_url(clean));
    assert_eq!(
        first_url(&seen).expect("a URL").display_host,
        "bank.example"
    );
}
