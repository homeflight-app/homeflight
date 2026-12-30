//! The tray icon of Windows, and the menu bar item and menus of macOS. What they show and what a click
//! does is decided here, on every system; only [`system`], which hands it to Tauri, is built for those two.

#[cfg(any(windows, target_os = "macos"))]
pub mod system;

/// What a menu entry does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Brings the window up.
    Open,
    /// Ends the app, as the `quit` command does.
    Quit,
    /// Brings the window up on its Settings.
    Settings,
}

/// One line of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Its menu id.
    pub id: &'static str,
    /// The catalogue key of its text.
    pub key: &'static str,
    /// What choosing it does; a line without an action cannot be chosen.
    pub action: Option<Action>,
}

/// The menu, from top to bottom.
#[must_use]
pub fn menu() -> [Entry; 3] {
    let entry = |id, key, action| Entry { id, key, action };
    [
        entry("tray.open", "tray.open", Some(Action::Open)),
        entry("tray.receiving", "tray.receiving", None),
        entry("tray.quit", "settings.quit", Some(Action::Quit)),
    ]
}

/// The lines of [`menu`] that are true now: nothing says it receives while the engine is closed, nor while
/// the folder for what arrives is `refused`.
pub fn shown(receives: bool, refused: bool) -> impl Iterator<Item = Entry> {
    let lines = menu().into_iter();
    let lines = lines.filter(move |entry| receives || entry.id != "tray.receiving");
    lines.map(move |mut entry| {
        if refused && entry.id == "tray.receiving" {
            entry.key = "home.downloads_refused";
        }
        entry
    })
}

/// An entry that macOS itself carries out; only its text is ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standard {
    /// Hides the app.
    Hide,
    /// Hides every other app.
    HideOthers,
    /// Shows every app again.
    ShowAll,
    /// Undoes the last edit.
    Undo,
    /// Redoes it.
    Redo,
    /// Cuts the selection.
    Cut,
    /// Copies it.
    Copy,
    /// Pastes.
    Paste,
    /// Selects everything.
    SelectAll,
    /// Minimizes the window.
    Minimize,
    /// Closes it.
    Close,
}

/// One line of a menu of the macOS menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// One of the app's, with its keys.
    Ours(Entry, &'static str),
    /// One of the system's, with the catalogue key of its text.
    System(Standard, &'static str),
    /// A line between groups.
    Separator,
}

/// The macOS menu bar: the catalogue key of each menu's title and its lines. Without the second
/// menu, Cmd+C and Cmd+V do nothing in the page.
#[must_use]
pub fn bar() -> [(&'static str, Vec<Line>); 3] {
    use Line::{Ours, Separator, System};
    use Standard as S;

    let [_, _, quit] = menu();
    let settings = Entry {
        id: "menu.settings",
        key: "menu.settings",
        action: Some(Action::Settings),
    };
    [
        (
            "app.name",
            vec![
                Ours(settings, "CmdOrCtrl+,"),
                Separator,
                System(S::Hide, "menu.hide"),
                System(S::HideOthers, "menu.hide_others"),
                System(S::ShowAll, "menu.show_all"),
                Separator,
                Ours(quit, "CmdOrCtrl+Q"),
            ],
        ),
        (
            "menu.edit",
            vec![
                System(S::Undo, "menu.undo"),
                System(S::Redo, "menu.redo"),
                Separator,
                System(S::Cut, "menu.cut"),
                System(S::Copy, "received.copy"),
                System(S::Paste, "menu.paste"),
                System(S::SelectAll, "menu.select_all"),
            ],
        ),
        (
            "menu.window",
            vec![
                System(S::Minimize, "menu.minimize"),
                System(S::Close, "common.close"),
            ],
        ),
    ]
}

/// The action of the menu entry `id`, in the tray or in the menu bar.
#[must_use]
pub fn action(id: &str) -> Option<Action> {
    let bar = bar().into_iter().flat_map(|(_, lines)| lines);
    let ours = bar.filter_map(|line| match line {
        Line::Ours(entry, _) => Some(entry),
        _ => None,
    });
    menu()
        .into_iter()
        .chain(ours)
        .find(|entry| entry.id == id)?
        .action
}

/// Whether a click on the icon opens the window: the left button, once, when it is released.
#[must_use]
pub fn click_opens(left: bool, released: bool) -> bool {
    left && released
}

/// Which of the icons of 16, 20, 24 and 32 px fits a screen at `scale`: the first not smaller.
#[must_use]
pub fn icon_index(scale: f64) -> usize {
    let wanted = 16.0 * scale;
    let smaller = [16.0, 20.0, 24.0].into_iter().filter(|size| *size < wanted);
    smaller.count()
}

/// Whether macOS shows the Dock icon: with a window, and always when there is no menu bar item.
#[must_use]
pub fn in_dock(window: bool, menu_bar: bool) -> bool {
    window || !menu_bar
}
