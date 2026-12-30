//! The theme chosen on this device. The page holds the choice; what is kept here gives the window
//! its title bar, dialogs and background before the page has loaded.

use std::fs;
use std::path::Path;

use tauri::window::Color;
use tauri::{AppHandle, Manager, Theme, WebviewWindow, Window, WindowEvent};

use crate::background::WINDOW;

const KEPT: &str = "theme";

/// The theme called `name`; `None` follows the system.
#[must_use]
pub fn named(name: &str) -> Option<Theme> {
    match name {
        "light" => Some(Theme::Light),
        // Midnight blue is dark for the system too.
        "dark" | "night" => Some(Theme::Dark),
        _ => None,
    }
}

/// Keeps a theme chosen by hand in `dir` for the next start; "system" removes what was kept.
pub fn keep(dir: &Path, name: &str) {
    let file = dir.join(KEPT);
    // On failure the next window starts as before until the page loads.
    let _ = if named(name).is_some() {
        fs::write(file, name)
    } else {
        fs::remove_file(file)
    };
}

/// What [`keep`] left in `dir`.
#[must_use]
pub fn recall(dir: &Path) -> Option<Theme> {
    named(&kept(dir)?)
}

fn kept(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join(KEPT)).ok()
}

/// `--hf-paper` of a window that the system shows as `shown`, with what [`keep`] left in `dir`.
#[must_use]
pub fn paper(dir: Option<&Path>, shown: Theme) -> Color {
    if shown != Theme::Dark {
        Color(0xff, 0xff, 0xff, 0xff)
    } else if dir.and_then(kept).as_deref() == Some("night") {
        Color(0x0b, 0x12, 0x24, 0xff)
    } else {
        Color(0x11, 0x12, 0x14, 0xff)
    }
}

/// Gives the window's own background the colour of `--hf-paper`, so that nothing else flashes.
pub fn paint(window: &WebviewWindow) {
    let dir = window.path().app_data_dir().ok();
    // What was chosen, at once; with none, what the system shows.
    let chosen = dir.as_deref().and_then(recall);
    let shown = chosen.or_else(|| window.theme().ok());
    let color = paper(dir.as_deref(), shown.unwrap_or(Theme::Light));
    // The page paints the same over it.
    let _ = window.set_background_color(Some(color));
}

/// Automatic follows the system while the window is up: macOS shows this colour in its title bar.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if let WindowEvent::ThemeChanged(_) = event
        && let Some(window) = window.get_webview_window(window.label())
    {
        paint(&window);
    }
}

/// The page's choice.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri hands a command its arguments by value.
pub fn set_theme(app: AppHandle, theme: String) {
    if let Ok(dir) = app.path().app_data_dir() {
        keep(&dir, &theme);
    }
    if let Some(window) = app.get_webview_window(WINDOW) {
        // Not the app's: on Windows the theme a window was made with goes before it, also for what
        // `prefers-color-scheme` answers.
        let _ = window.set_theme(named(&theme));
        paint(&window);
    }
}
