//! Text of notes: invisible characters out, and the first URL of a text through [`check_link`].

use crate::{Link, Scheme, check_link};

/// Format characters that draw nothing: bidi controls, zero widths and the like, used to hide text
/// (a word inside another, a whole URL written right to left). And the control characters, which a terminal
/// obeys (ESC, backspace, NUL), but for the line feed and the tab.
fn is_invisible(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c,
        '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{180E}'
            | '\u{3164}' | '\u{FEFF}' | '\u{FFA0}'
            | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}')
}

/// Removes from a text the control characters but line feed and tab, and the invisible format characters.
/// Those that an emoji or a word is written with stay ([`written`]), but not in a link.
#[must_use]
pub fn clean_text(text: &str) -> String {
    let seen = |c: &char| !is_invisible(*c) || is_joiner(*c) || is_tag(*c);
    let chars: Vec<char> = text.chars().filter(seen).collect();
    let mut clean = String::with_capacity(text.len());
    for word in chars.split_inclusive(|c| c.is_whitespace()) {
        let bare: String = word.iter().filter(|c| !is_invisible(**c)).collect();
        if bare.contains("://") {
            clean.push_str(&bare);
        } else {
            written(&flags(word), &mut clean);
        }
    }
    clean
}

/// The zero width joiner and non-joiner.
fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
}

fn is_tag(c: char) -> bool {
    matches!(c, '\u{E0000}'..='\u{E007F}')
}

/// The flags written with tags after a black flag: England, Scotland and Wales.
const FLAGS: [&str; 3] = ["gbeng", "gbsct", "gbwls"];

/// `word` without the tags that write none of the three flags that take them.
#[must_use]
pub fn flags(word: &[char]) -> Vec<char> {
    let tags = |flag: &str| -> Vec<char> {
        let letters = flag.bytes().map(|b| 0xE0000 + u32::from(b));
        letters
            .chain([0xE007F])
            .filter_map(char::from_u32)
            .collect()
    };
    let mut kept = Vec::with_capacity(word.len());
    for (at, c) in word.iter().enumerate().filter(|(_, c)| !is_tag(**c)) {
        kept.push(*c);
        if *c == '\u{1F3F4}' {
            let mut all = FLAGS.iter().map(|flag| tags(flag));
            kept.extend(
                all.find(|t| word[at + 1..].starts_with(t))
                    .unwrap_or_default(),
            );
        }
    }
    kept
}

/// What a joiner has on both sides when it is part of the writing.
#[derive(Clone, Copy, PartialEq)]
enum Joined {
    Emoji,
    Arabic,
    Indic,
}

fn joined(c: char) -> Option<Joined> {
    match c {
        '\u{2190}'..='\u{21FF}'
        | '\u{2300}'..='\u{23FF}'
        | '\u{2600}'..='\u{27BF}'
        | '\u{2B00}'..='\u{2BFF}'
        | '\u{1F300}'..='\u{1FAFF}' => Some(Joined::Emoji),
        '\u{0600}'..='\u{06FF}'
        | '\u{0750}'..='\u{077F}'
        | '\u{0870}'..='\u{08FF}'
        | '\u{FB50}'..='\u{FDFF}'
        | '\u{FE70}'..='\u{FEFC}'
            if c.is_alphabetic() =>
        {
            Some(Joined::Arabic)
        }
        // The viramas and the nuktas, which are no letters, are where most joiners go.
        '\u{0900}'..='\u{0DFF}'
            if c.is_alphabetic()
                || matches!(u32::from(c) % 0x80, 0x3C | 0x4D)
                || c == '\u{0DCA}' =>
        {
            Some(Joined::Indic)
        }
        _ => None,
    }
}

/// Adds `word` to `clean` without the joiners that join nothing: one stays between two emoji (U+200D only) or
/// two letters of a script that uses it.
fn written(word: &[char], clean: &mut String) {
    // The last one kept; the U+FE0F of an emoji is part of it.
    let mut last = None;
    for (at, &c) in word.iter().enumerate() {
        if is_joiner(c) {
            let next = word.get(at + 1).and_then(|next| joined(*next));
            if next.is_none() || next != last || (next == Some(Joined::Emoji) && c == '\u{200C}') {
                continue;
            }
        }
        if c != '\u{FE0F}' || last != Some(Joined::Emoji) {
            last = joined(c);
        }
        clean.push(c);
    }
}

/// How many `://` candidates [`first_url`] parses before giving up: a text full of near-links cannot
/// make it work slowly.
const MAX_CANDIDATES: usize = 64;

/// The first URL inside a text, passed through [`check_link`]: «Your bank: https://…».
#[must_use]
pub fn first_url(text: &str) -> Option<Link> {
    let mut from = 0;
    let mut candidates = 0;
    while let Some(start) = scheme_start(&text[from..]).map(|at| at + from) {
        candidates += 1;
        if candidates > MAX_CANDIDATES {
            return None;
        }
        let rest = &text[start..];
        let link = check_link(&rest[..trim_end(rest)]);
        if link.scheme != Scheme::Other {
            return Some(link);
        }
        from = start + text[start..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Byte offset where a URL scheme starts: the run of scheme characters right before the next `://`.
fn scheme_start(text: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(sep) = text[from..].find("://").map(|at| from + at) {
        let start = text[..sep]
            .char_indices()
            .rev()
            .find(|&(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(0, |(at, c)| at + c.len_utf8());
        if sep - start >= 2 && text[start..sep].starts_with(|c: char| c.is_ascii_alphabetic()) {
            return Some(start);
        }
        from = sep + 1;
    }
    None
}

/// End of the URL that starts the text: up to whitespace or a delimiter, without trailing punctuation.
fn trim_end(text: &str) -> usize {
    let end = text
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>'))
        .unwrap_or(text.len());
    text[..end]
        .trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"', ')', ']', '}'])
        .len()
}
