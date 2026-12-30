//! The label of each menu entry and the texts Rust shows.
#![allow(clippy::unwrap_used)]

use homeflight_lib::commands::destinations::Destination;
use homeflight_lib::menus::entries;
use homeflight_lib::texts::{fill, form, keep, language, pick, recall, size_in, t};
use tempfile::TempDir;

fn destination(id: &str, name: &str) -> Destination {
    Destination {
        id: id.to_owned(),
        kind: "ownDevice",
        name: name.to_owned(),
        folder: None,
        platform: 0,
        last_used: 0,
        ended: false,
    }
}

#[test]
fn a_long_label_is_cut() {
    let long = entries(&[destination("12", &"ñ".repeat(60))]);
    assert_eq!(long[0].label, "ñ".repeat(40));
}

#[test]
fn an_id_that_is_not_hexadecimal_gets_no_entry() {
    assert!(entries(&[destination("$(id)", "a")]).is_empty());
}

#[test]
fn repeated_labels_get_numbers() {
    let all = ["1", "2", "3"].map(|id| destination(id, "Desk"));
    let labels: Vec<String> = entries(&all).into_iter().map(|e| e.label).collect();

    assert_eq!(labels, ["Desk", "Desk (2)", "Desk (3)"]);
}

fn locale(set: &[(&str, &str)]) -> &'static str {
    language(|name| {
        let found = set.iter().find(|(known, _)| *known == name);
        found.map(|(_, value)| (*value).to_owned())
    })
}

#[test]
fn spanish_when_lang_is_es() {
    assert_eq!(locale(&[("LANG", "es_ES.UTF-8")]), "es");
    assert_eq!(locale(&[("LC_ALL", ""), ("LC_MESSAGES", "es_MX")]), "es");
    let title = fill("es", "phone.sending_to", &[("name", "{name}")]);
    assert_eq!(title, "Enviando a {name}");
}

#[test]
fn english_otherwise() {
    assert_eq!(locale(&[]), "en");
    assert_eq!(locale(&[("LANG", "zz_ES.UTF-8")]), "en");
    assert_eq!(locale(&[("LC_ALL", "C"), ("LANG", "es_ES")]), "en");
    let body = fill("en", "thing.files.other", &[("count", "3")]);
    assert_eq!(body, "3 files");
}

#[test]
fn a_language_with_a_catalogue_is_used() {
    assert_eq!(locale(&[("LANG", "gl_ES.UTF-8")]), "gl");
    assert_eq!(locale(&[("LANG", "pt_PT.UTF-8")]), "pt");
    assert_eq!(fill("gl", "common.back", &[]), "Atrás");
}

#[test]
fn the_page_language_is_kept_for_the_next_start() {
    let dir = TempDir::new().unwrap();
    let home = || TempDir::new().unwrap();
    keep(dir.path(), "es", true);
    // The menus that are up are only made again for another one.
    assert!(keep(dir.path(), "pt-PT", true));
    assert!(!keep(dir.path(), "pt-PT", true));
    assert_eq!(t("common.back", &[]), "Voltar");
    keep(home().path(), "gl", true);
    recall(dir.path());
    assert_eq!(t("common.back", &[]), "Voltar");

    // Back to following the system: nothing is left for the next start.
    keep(dir.path(), "gl", false);
    keep(home().path(), "es", true);
    recall(dir.path());
    assert_eq!(t("common.back", &[]), "Atrás");
    assert!(!dir.path().join("language").exists());
}

#[test]
fn a_choice_by_hand_then_the_system_then_english() {
    let system = |lang| locale(&[("LANG", lang)]);
    assert_eq!(pick(Some("es"), system("gl_ES.UTF-8")), "es");
    assert_eq!(pick(None, system("gl_ES.UTF-8")), "gl");
    assert_eq!(pick(None, system("zz_ZZ")), "en");
    assert_eq!(
        locale(&[("LANG", "es_ES"), ("LANGUAGE", "zz:pt_PT:gl")]),
        "pt"
    );
    assert_eq!(locale(&[("LANG", "C"), ("LANGUAGE", "es")]), "en");
}

#[test]
fn french_counts_zero_as_one() {
    assert_eq!(form("fr", 0), "one");
    assert_eq!(form("es", 0), "other");
    assert_eq!(form("pt", 1), "one");
    assert_eq!(form("fr", 2), "other");
}

#[test]
fn a_missing_placeholder_is_left_out() {
    assert_eq!(fill("en", "phone.sending_to", &[]), "Sending to ");
}

/// What `Intl.NumberFormat` gives the page.
#[test]
fn a_size_is_said_as_on_the_page() {
    assert_eq!(size_in("en", 3_450_000), "3.5 MB");
    assert_eq!(size_in("en", 1_000_000), "1 MB");
    assert_eq!(size_in("es", 1_234), "1,2 kB");
    assert_eq!(size_in("gl", 500), "500 B");
    assert_eq!(size_in("de", 2_500_000_000), "2,5 GB");
    assert_eq!(size_in("pt", 0), "0 bytes");
    assert_eq!(size_in("fr", 3_450_000), "3,5\u{202f}Mo");
    assert_eq!(size_in("fr", 999), "999\u{202f}o");
}
