//! The theme kept for the next start.
#![allow(clippy::unwrap_used)]

use homeflight_lib::theme::{keep, named, paper, recall};
use tauri::Theme;
use tauri::window::Color;

#[test]
fn only_a_choice_by_hand_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(recall(dir.path()), None);
    keep(dir.path(), "dark");
    assert_eq!(recall(dir.path()), Some(Theme::Dark));
    keep(dir.path(), "system");
    assert_eq!(recall(dir.path()), None);
    assert!(!dir.path().join("theme").exists());
    assert_eq!(named("light"), Some(Theme::Light));
}

#[test]
fn midnight_blue_is_a_dark_window_with_its_own_paper() {
    let dir = tempfile::tempdir().unwrap();
    let grey = Color(0x11, 0x12, 0x14, 0xff);
    let dark = |dir| paper(Some(dir), Theme::Dark);
    assert_eq!(dark(dir.path()), grey);
    keep(dir.path(), "night");
    assert_eq!(recall(dir.path()), Some(Theme::Dark));
    assert_eq!(dark(dir.path()), Color(0x0b, 0x12, 0x24, 0xff));
    keep(dir.path(), "dark");
    assert_eq!(dark(dir.path()), grey);
}

/// macOS draws the title bar grey unless it is transparent, over the colour [`paper`] gives.
#[test]
fn the_title_bar_of_macos_shows_the_windows_colour() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    assert_eq!(config["app"]["windows"][0]["titleBarStyle"], "Transparent");
}
