//! Names that read as another: what is hidden in them, and an ending out of sight.
#![allow(clippy::unwrap_used)]

fn clean(name: &str) -> String {
    super::sanitise(name).unwrap()
}

/// `text` written with tag characters, which draw nothing.
fn tags(text: &str) -> String {
    let tag = |b: u8| char::from_u32(0xE0000 + u32::from(b)).unwrap();
    text.bytes().map(tag).collect()
}

#[test]
fn an_ending_in_braces_is_no_windows_object() {
    let panel = "{21EC2020-3AEA-1069-A2DD-08002B30309D}";
    let plain = "_21EC2020-3AEA-1069-A2DD-08002B30309D_";
    assert_eq!(clean(&format!("a.{panel}")), format!("a.{plain}"));
    assert_eq!(clean(&format!("a.txt.{panel}. ")), format!("a.txt.{plain}"));
    assert_eq!(clean(&format!(".{panel}")), format!("_.{plain}"));
    // Elsewhere they mean nothing.
    for name in ["{a}.txt", "{b}", "a.{b}.txt"] {
        assert_eq!(clean(name), name);
    }
    // The cut leaves the one before as the ending.
    let long = format!("{}.{{b}}.{}", "a".repeat(249), "x".repeat(300));
    assert_eq!(clean(&long), format!("{}._b_", "a".repeat(249)));
}

#[test]
fn a_run_of_spaces_does_not_push_the_ending_out_of_sight() {
    assert_eq!(clean("photo.jpg          .exe"), "photo.jpg .exe");
    assert_eq!(
        clean("a \u{a0}\u{2003}\u{3000}b\u{2800}\u{2800}c.txt"),
        "a b c.txt"
    );
    assert_eq!(clean("a \u{200b} b"), "a b");
    // One alone is how the name is written.
    for name in ["a b.txt", "n\u{ba}\u{a0}1", "山田\u{3000}花子.txt"] {
        assert_eq!(clean(name), name);
    }
    assert_eq!(super::sanitise("a \t b"), None);
}

#[test]
fn a_joiner_of_nothing_and_hidden_tags_go() {
    assert_eq!(clean("a\u{34f}b.txt"), "ab.txt");
    assert_eq!(clean(&format!("a{}.txt", tags("hidden words"))), "a.txt");
    assert_eq!(clean("a\u{e0001}\u{e007f}.txt"), "a.txt");
}

#[test]
fn the_flags_and_the_scripts_that_need_them_keep_their_characters() {
    for flag in ["gbeng", "gbsct", "gbwls"] {
        let name = format!("\u{1f3f4}{}\u{e007f} match.jpg", tags(flag));
        assert_eq!(clean(&name), name);
    }
    for name in [
        "می\u{200c}خواهم.txt",
        "क्\u{200d}ष.txt",
        "👩\u{200d}💻.png",
        "❤\u{fe0f}.png",
    ] {
        assert_eq!(clean(name), name);
    }
    // A flag that is none, and one cut by the length.
    assert_eq!(
        clean(&format!("\u{1f3f4}{}\u{e007f}.txt", tags("exe"))),
        "\u{1f3f4}.txt"
    );
    let long = format!("{}\u{1f3f4}{}\u{e007f}.jpg", "a".repeat(230), tags("gbeng"));
    let cut = clean(&long);
    assert_eq!(cut, format!("{}\u{1f3f4}.jpg", "a".repeat(230)));
    assert_eq!(clean(&cut), cut);
}
