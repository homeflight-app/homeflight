//! The sentences Rust itself shows, from the catalogues of `i18n/`.

use std::env;
use std::fs;
use std::path::Path;
use std::sync::RwLock;

use serde_json::Value;

/// Every catalogue of `i18n/`, by its code.
const CATALOGUES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/catalogues.rs"));

/// The page's language: the one chosen in Settings, or what the page found in the system.
static PAGE: RwLock<Option<&'static str>> = RwLock::new(None);
/// The file that keeps it, for what is said before the page has loaded.
const KEPT: &str = "language";

/// The catalogue of `code`, or English.
fn catalogue(code: &str) -> (&'static str, &'static str) {
    let find = |wanted: &str| CATALOGUES.iter().find(|(known, _)| *known == wanted);
    find(code)
        .or_else(|| find("en"))
        .copied()
        .unwrap_or(("en", "{}"))
}

/// The catalogue of a locale such as `pt-PT` or `gl_ES.UTF-8`, or English.
fn of_locale(locale: &str) -> &'static str {
    let code = locale.trim().split(['_', '-', '.', '@']).next();
    catalogue(code.unwrap_or_default()).0
}

/// The catalogue the locale variables ask for: the first locale set decides, and `LANGUAGE`, a
/// list of preferences, goes before it unless it is `C`.
pub fn language(var: impl Fn(&str) -> Option<String>) -> &'static str {
    let set = |name| var(name).filter(|value| !value.is_empty());
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(set)
        .unwrap_or_default();
    let list = match locale.split('.').next() {
        Some("C" | "POSIX") => None,
        _ => set("LANGUAGE"),
    };
    let shipped = |wanted: &&str| wanted.starts_with(of_locale(wanted));
    let preferred = list.as_deref().and_then(|l| l.split(':').find(shipped));
    of_locale(preferred.unwrap_or(&locale))
}

/// What the system speaks: on Linux its variables, elsewhere what it says itself.
fn system() -> &'static str {
    if cfg!(any(windows, target_os = "macos")) {
        of_locale(&sys_locale::get_locale().unwrap_or_default())
    } else {
        language(|name| env::var(name).ok())
    }
}

/// The page's language (chosen by hand, or what the page found), else the system's.
#[must_use]
pub fn pick(page: Option<&'static str>, system: &'static str) -> &'static str {
    page.unwrap_or(system)
}

fn choose(locale: &str) {
    if let Ok(mut page) = PAGE.write() {
        *page = Some(of_locale(locale));
    }
}

/// Speaks `locale` from now on. One chosen by hand is kept in `dir` for the next start; one that
/// follows the system is not, and what was kept is removed. Whether it is another one than before.
#[allow(clippy::must_use_candidate)] // Who only wants it kept does not ask.
pub fn keep(dir: &Path, locale: &str, chosen: bool) -> bool {
    let before = current();
    choose(locale);
    // On failure the next start speaks as before until the page loads.
    let file = dir.join(KEPT);
    let _ = if chosen {
        fs::write(file, locale)
    } else {
        fs::remove_file(file)
    };
    current() != before
}

/// Speaks what [`keep`] left in `dir`.
pub fn recall(dir: &Path) {
    if let Ok(locale) = fs::read_to_string(dir.join(KEPT)) {
        choose(&locale);
    }
}

/// The language of the user, a code of the catalogues.
#[must_use]
pub fn current() -> &'static str {
    pick(PAGE.read().ok().and_then(|page| *page), system())
}

/// The plural form of `count`: French counts 0 as one.
#[must_use]
pub fn form(lang: &str, count: usize) -> &'static str {
    if count == 1 || (count == 0 && lang == "fr") {
        "one"
    } else {
        "other"
    }
}

/// The text of `key` in `lang`, each `{name}` replaced once; one without a value is left out.
#[must_use]
pub fn fill(lang: &str, key: &str, params: &[(&str, &str)]) -> String {
    let all: Value = serde_json::from_str(catalogue(lang).1).unwrap_or_default();
    let mut rest = all[key].as_str().unwrap_or_default();
    let mut text = String::new();
    while let Some((before, after)) = rest.split_once('{')
        && let Some((name, after)) = after.split_once('}')
    {
        text.push_str(before);
        if let Some((_, value)) = params.iter().find(|(known, _)| *known == name) {
            text.push_str(value);
        }
        rest = after;
    }
    text.push_str(rest);
    text
}

/// [`fill`] in the user's language.
#[must_use]
pub fn t(key: &str, params: &[(&str, &str)]) -> String {
    fill(current(), key, params)
}

/// `bytes` in the user's language, with one decimal at most, as the page's `format.ts` says it.
#[must_use]
pub fn size(bytes: u64) -> String {
    size_in(current(), bytes)
}

/// [`size`] in `lang`.
#[must_use]
pub fn size_in(lang: &str, bytes: u64) -> String {
    let byte = match lang {
        "es" | "gl" => "B",
        "de" => "Byte",
        "pt" => "bytes",
        _ => "byte",
    };
    let units = [(1_000_000_000_000, "TB"), (1_000_000_000, "GB")];
    let units = units.into_iter().chain([(1_000_000, "MB"), (1_000, "kB")]);
    let (one, unit) = units
        .into_iter()
        .find(|(one, _)| bytes >= *one)
        .unwrap_or((1, byte));
    // In tenths, rounded to the nearest.
    let tenths = (u128::from(bytes) * 10 + u128::from(one) / 2) / u128::from(one);
    let (whole, tenth) = (tenths / 10, tenths % 10);
    let comma = if lang == "en" { '.' } else { ',' };
    let number = if tenth == 0 {
        whole.to_string()
    } else {
        format!("{whole}{comma}{tenth}")
    };
    if lang == "fr" {
        let unit = if one == 1 {
            "o".to_owned()
        } else {
            unit.replace('B', "o")
        };
        return format!("{number}\u{202f}{unit}");
    }
    format!("{number} {unit}")
}

/// The plural of `key` for `count`, which fills `{count}`.
#[must_use]
pub fn tn(key: &str, count: usize, params: &[(&str, &str)]) -> String {
    let lang = current();
    let form = form(lang, count);
    let count = count.to_string();
    let mut all = vec![("count", count.as_str())];
    all.extend_from_slice(params);
    fill(lang, &format!("{key}.{form}"), &all)
}
