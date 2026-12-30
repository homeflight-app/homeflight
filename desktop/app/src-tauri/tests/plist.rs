//! What the macOS app says of itself: the reasons the system shows when it asks the user.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use homeflight_lib::texts::fill;
use plist::{Dictionary, Value};

const LANGUAGES: [&str; 7] = ["de", "en", "es", "fr", "gl", "it", "pt"];
const NETWORK: &str = "NSLocalNetworkUsageDescription";

fn info() -> Dictionary {
    let info: Value = plist::from_file("Info.plist").unwrap();
    info.into_dictionary().unwrap()
}

/// The reasons in `Info.plist`, by key.
fn reasons() -> BTreeMap<String, String> {
    let all = info().into_iter();
    let reasons = all.filter(|(key, _)| key.ends_with("UsageDescription"));
    reasons
        .map(|(key, text)| (key, text.into_string().unwrap()))
        .collect()
}

/// The lines `"key" = "text";` of a language.
fn strings(language: &str) -> BTreeMap<String, String> {
    let file = format!("macos/{language}.lproj/InfoPlist.strings");
    let text = fs::read_to_string(file).unwrap();
    let pair = |line: &str| {
        let line = line.strip_prefix('"').unwrap().strip_suffix("\";").unwrap();
        let (key, text) = line.split_once("\" = \"").unwrap();
        assert!(!text.is_empty() && !text.contains(['"', '\\']), "{line}");
        (key.to_owned(), text.to_owned())
    };
    text.lines().map(pair).collect()
}

#[test]
fn every_folder_the_system_guards_has_its_reason() {
    let reasons = reasons();
    for folder in [
        "NSDownloadsFolderUsageDescription",
        "NSDocumentsFolderUsageDescription",
        "NSDesktopFolderUsageDescription",
        "NSRemovableVolumesUsageDescription",
        "NSNetworkVolumesUsageDescription",
    ] {
        assert!(reasons.contains_key(folder), "{folder}");
    }
}

#[test]
fn the_reasons_are_told_in_every_language_and_go_in_the_app() {
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("tauri.conf.json").unwrap()).unwrap();
    let english = reasons();
    for language in LANGUAGES {
        let told = strings(language);
        assert!(told.keys().eq(english.keys()), "{language}");
        assert_eq!(
            told[NETWORK],
            fill(language, "phone.local_network_why", &[])
        );
        let file = format!("{language}.lproj/InfoPlist.strings");
        let from = &config["bundle"]["macOS"]["files"][format!("Resources/{file}")];
        assert_eq!(*from, format!("macos/{file}"));
        assert!(Path::new(from.as_str().unwrap()).is_file());
    }
    assert_eq!(strings("en"), english);
}
