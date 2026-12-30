//! The part of the tray that talks to Windows and macOS through Tauri.

#[cfg(windows)]
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use super::{Action, Entry, action, click_opens, shown};
#[cfg(target_os = "macos")]
use super::{Line, Standard, bar};
use crate::background;
use crate::state::AppState;
use crate::texts::t;

const TRAY: &str = "tray";

#[cfg(windows)]
const WHITE: [Image<'static>; 4] = [
    tauri::include_image!("icons/tray/white-16.png"),
    tauri::include_image!("icons/tray/white-20.png"),
    tauri::include_image!("icons/tray/white-24.png"),
    tauri::include_image!("icons/tray/white-32.png"),
];
#[cfg(windows)]
const BLACK: [Image<'static>; 4] = [
    tauri::include_image!("icons/tray/black-16.png"),
    tauri::include_image!("icons/tray/black-20.png"),
    tauri::include_image!("icons/tray/black-24.png"),
    tauri::include_image!("icons/tray/black-32.png"),
];

/// Puts the icon up. When the system refuses, a second start still opens the window.
pub fn make(app: &AppHandle) {
    // One listener for the tray's menu and the menu bar.
    app.on_menu_event(|app, event| chosen(app, event.id.as_ref()));
    // Refused, Tauri's bar stays, whose Quit still ends through the engine's stop.
    #[cfg(target_os = "macos")]
    let _ = own_bar(app);
    if build(app).is_err() {
        // On macOS the Dock icon stays then, as the way in.
        window_is(app, false);
    }
}

fn item(app: &AppHandle, entry: Entry, keys: Option<&str>) -> tauri::Result<MenuItem<tauri::Wry>> {
    let enabled = entry.action.is_some();
    MenuItem::with_id(app, entry.id, t(entry.key, &[]), enabled, keys)
}

/// Our menu bar in the place of Tauri's, which is in English, has no Settings and whose Quit ends
/// the process without asking anybody.
#[cfg(target_os = "macos")]
fn own_bar(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{PredefinedMenuItem, Submenu};

    let whole = Menu::new(app)?;
    for (title, lines) in bar() {
        let submenu = Submenu::new(app, t(title, &[]), true)?;
        for line in lines {
            match line {
                Line::Ours(entry, keys) => submenu.append(&item(app, entry, Some(keys))?)?,
                Line::System(standard, key) => {
                    let text = t(key, &[]);
                    let text = Some(text.as_str());
                    let made = match standard {
                        Standard::Hide => PredefinedMenuItem::hide(app, text),
                        Standard::HideOthers => PredefinedMenuItem::hide_others(app, text),
                        Standard::ShowAll => PredefinedMenuItem::show_all(app, text),
                        Standard::Undo => PredefinedMenuItem::undo(app, text),
                        Standard::Redo => PredefinedMenuItem::redo(app, text),
                        Standard::Cut => PredefinedMenuItem::cut(app, text),
                        Standard::Copy => PredefinedMenuItem::copy(app, text),
                        Standard::Paste => PredefinedMenuItem::paste(app, text),
                        Standard::SelectAll => PredefinedMenuItem::select_all(app, text),
                        Standard::Minimize => PredefinedMenuItem::minimize(app, text),
                        Standard::Close => PredefinedMenuItem::close_window(app, text),
                    };
                    submenu.append(&made?)?;
                }
                Line::Separator => submenu.append(&PredefinedMenuItem::separator(app)?)?,
            }
        }
        whole.append(&submenu)?;
    }
    app.set_menu(whole)?;
    Ok(())
}

/// Says the menus again, in the language of now. One that is refused keeps its words.
pub fn speak(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = own_bar(app);
    if let (Some(tray), Ok(lines)) = (app.tray_by_id(TRAY), lines(app)) {
        let _ = tray.set_menu(Some(lines));
    }
}

fn lines(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let state = app.try_state::<AppState>();
    let receives = state.as_ref().is_some_and(|state| state.runs());
    let refused = state.is_some_and(|state| state.is_refused());
    let lines = Menu::new(app)?;
    for entry in shown(receives, refused) {
        lines.append(&item(app, entry, None)?)?;
    }
    Ok(lines)
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let lines = lines(app)?;
    let mut icon = TrayIconBuilder::with_id(TRAY)
        .tooltip(t("app.name", &[]))
        .menu(&lines)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button,
                button_state,
                ..
            } = event
            {
                let left = button == MouseButton::Left;
                if click_opens(left, button_state == MouseButtonState::Up) {
                    background::open(tray.app_handle());
                }
            }
        });
    #[cfg(windows)]
    if let Some(image) = windows_bird(app) {
        icon = icon.icon(image);
    }
    // A template: macOS draws it in the colour of the menu bar.
    #[cfg(target_os = "macos")]
    {
        let bird = tauri::include_image!("icons/tray/template-36.png");
        icon = icon.icon(bird).icon_as_template(true);
    }
    icon.build(app)?;
    #[cfg(windows)]
    follow_taskbar(app.clone());
    Ok(())
}

/// Whether the taskbar, which has its own setting apart from the windows, is light.
#[cfg(windows)]
fn taskbar_is_light() -> Option<bool> {
    let path = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let key = windows_registry::CURRENT_USER.open(path).ok()?;
    Some(key.get_u32("SystemUsesLightTheme").ok()? != 0)
}

/// The bird, black on a light taskbar and white on a dark one; the app's colour icon when the
/// system does not say which it is.
#[cfg(windows)]
fn windows_bird(app: &AppHandle) -> Option<Image<'static>> {
    let Some(light) = taskbar_is_light() else {
        return app.default_window_icon().cloned().map(Image::to_owned);
    };
    let monitor = app.primary_monitor().ok().flatten();
    let index = super::icon_index(monitor.map_or(1.0, |m| m.scale_factor()));
    let birds = if light { BLACK } else { WHITE };
    birds.into_iter().nth(index)
}

/// Changes the bird when the taskbar changes colour; Windows tells a windowless app nothing.
#[cfg(windows)]
fn follow_taskbar(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut shown = taskbar_is_light();
        loop {
            tokio::time::sleep(std::time::Duration::from_mins(1)).await;
            let now = taskbar_is_light();
            if now != shown
                && let Some(tray) = app.tray_by_id(TRAY)
            {
                // A refusal leaves the old colour until the next change.
                let _ = tray.set_icon(windows_bird(&app));
                shown = now;
            }
        }
    });
}

fn chosen(app: &AppHandle, id: &str) {
    match action(id) {
        Some(Action::Open) => background::open(app),
        Some(Action::Settings) => background::open_settings(app),
        Some(Action::Quit) => {
            tauri::async_runtime::spawn(crate::end::ask_quit(app.clone()));
        }
        None => {}
    }
}

/// Tells macOS whether there is a window, which decides the Dock icon; nothing on Windows.
pub fn window_is(app: &AppHandle, open: bool) {
    #[cfg(target_os = "macos")]
    {
        use tauri::ActivationPolicy::{Accessory, Regular};
        let dock = super::in_dock(open, app.tray_by_id(TRAY).is_some());
        // A refusal leaves the Dock icon as it was, which changes nothing else.
        let _ = app.set_activation_policy(if dock { Regular } else { Accessory });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, open);
}

/// Held while a window is made: a click on a notice that starts the app comes together with the start's own
/// window, and Tauri would make both.
#[cfg(target_os = "macos")]
pub async fn one_window() -> tokio::sync::MutexGuard<'static, ()> {
    static MAKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    MAKING.lock().await
}

/// A start without a window has no Dock icon from the first moment.
#[cfg(target_os = "macos")]
#[must_use]
pub fn before_launch(mut app: tauri::App, shows_window: bool) -> tauri::App {
    if !shows_window {
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
    stay_awake();
    app
}

/// Without a window macOS would slow the app down (App Nap), and what is arriving with it. The computer
/// still sleeps when it wants to.
#[cfg(target_os = "macos")]
fn stay_awake() {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep;
    let reason = NSString::from_str("Receiving");
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason);
    // It lasts as long as what was given for it: until the process ends.
    std::mem::forget(activity);
}

/// What macOS tells the app about its windows, its Dock icon and its end.
#[cfg(target_os = "macos")]
pub fn run_event(app: &AppHandle, event: &tauri::RunEvent) {
    use tauri::{RunEvent, WindowEvent};

    match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::Destroyed,
            ..
        } if label == background::WINDOW => window_is(app, false),
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => background::open(app),
        // The Dock's Quit and logging out end here without asking anybody: stop the engine first.
        // One that hangs must not keep the computer from shutting down.
        RunEvent::Exit => tauri::async_runtime::block_on(crate::end::end_app(app, || {})),
        _ => {}
    }
}
