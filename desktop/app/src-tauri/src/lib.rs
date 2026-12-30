//! Homeflight desktop shell: one Tauri process that holds the engine.

// Only `notices/mac.rs` and the Windows part of `firewall.rs` allow it, which are not compiled on the others.
#![cfg_attr(not(any(target_os = "macos", windows)), forbid(unsafe_code))]

pub mod background;
pub mod cli;
pub mod commands;
pub mod disk;
pub mod end;
pub mod events;
pub mod firewall;
pub mod follow;
pub mod inbox;
pub mod integration;
pub mod menus;
pub mod notices;
pub mod opening;
pub mod package;
pub mod pairings;
pub mod relay;
pub mod state;
pub mod surface;
pub mod texts;
pub mod theme;
pub mod tray;
pub mod vault;

use std::path::PathBuf;

use tauri::Manager;
use tauri_plugin_autostart::MacosLauncher;

/// Runs the app: its event loop, with or without a window.
///
/// # Errors
///
/// Returns an error when Tauri cannot start the application.
#[allow(clippy::too_many_lines)] // Most are the list of commands.
pub fn run() -> tauri::Result<()> {
    let app = with_plugins(tauri::Builder::default())
        .setup(setup)
        .on_window_event(commands::pairing::on_window_event)
        .invoke_handler(tauri::generate_handler![
            opening::open_again,
            opening::start_over,
            commands::device::device,
            commands::device::set_name,
            commands::device::set_relay,
            commands::destinations::destinations,
            commands::destinations::rename_destination,
            commands::destinations::remove_destination,
            commands::destinations::folders,
            commands::destinations::add_folder,
            commands::destinations::remove_folder,
            commands::pairing::pair_start,
            commands::pairing::pair_confirm,
            commands::pairing::pair_cancel,
            commands::pairing::invitations,
            commands::pairing::pair_news,
            commands::send::forecast,
            commands::send::send_files,
            commands::send::send_note,
            commands::send::transfers,
            commands::send::clear_history,
            commands::send::accept_first,
            commands::send::cancel,
            commands::send::retry,
            commands::settings::settings,
            commands::settings::set_settings,
            commands::settings::diagnostics,
            commands::files::pick_files,
            commands::files::pick_folder,
            commands::copied::copied_files,
            commands::files::open_folder,
            commands::files::open_sent,
            commands::files::picture,
            commands::arrival::open_link,
            commands::arrival::copy_text,
            commands::arrival::open_page,
            commands::inspect_paths,
            notices::system::new_device,
            notices::system::notify_failure,
            inbox::inbox,
            inbox::choose_inbox,
            follow::inbox_refused,
            firewall::firewall_state,
            firewall::open_firewall,
            background::autostart,
            background::set_autostart,
            background::set_language,
            theme::set_theme,
            background::take_pending_files,
            background::take_pending_settings,
            end::take_pending_quit,
            background::quit,
        ])
        .build(context())?;
    #[cfg(target_os = "macos")]
    let app = {
        let (args, cwd) = launch();
        let send = cli::parse_send(&args, &cwd);
        tray::system::before_launch(app, background::shows_window(&args, &send))
    };
    app.run(background::on_run_event);
    Ok(())
}

fn context() -> tauri::Context {
    let mut context = tauri::generate_context!();
    // `background::started` makes the window, so that a hidden start has none.
    for window in &mut context.config_mut().app.windows {
        window.create = false;
    }
    context
}

/// The arguments of this process and the directory it was started in.
fn launch() -> (Vec<String>, PathBuf) {
    let args = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    (args, std::env::current_dir().unwrap_or_default())
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(background::Quitting::default());
    // Before the engine starts: its first events may be told already.
    texts::recall(&app.path().app_data_dir()?);
    state::start(app.handle())?;
    background::first_run(app.handle())?;
    integration::first_start(app.handle());
    #[cfg(any(windows, target_os = "macos"))]
    tray::system::make(app.handle());
    #[cfg(target_os = "linux")]
    tauri::async_runtime::spawn(end::quit_when_asked(app.handle().clone()));
    // The state is there already, and the app has not finished launching.
    #[cfg(target_os = "macos")]
    notices::mac::listen(app.handle());
    let (args, cwd) = launch();
    background::started(app.handle(), &args, &cwd);
    if !app.state::<state::AppState>().runs() {
        let hidden = !background::wants_window(&args);
        tauri::async_runtime::spawn(opening::keep_opening(app.handle().clone(), hidden));
    }
    Ok(())
}

fn with_plugins(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let builder = builder
        .manage(background::Pending::default())
        .manage(end::Asked::default())
        // First, so that a second start ends before anything else runs.
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            background::started(app, &args, &PathBuf::from(cwd));
        }));
    // An MSIX package starts at login through its manifest's startup task, not the registry.
    let builder = if package::packaged() {
        builder
    } else {
        builder.plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![background::HIDDEN]),
        ))
    };
    // On macOS it would put its own delegate over ours, at a notice of the page.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.plugin(tauri_plugin_notification::init());
    builder
        .plugin(tauri_plugin_dialog::init())
        // Rust only: the page is given no permission for it.
        .plugin(tauri_plugin_clipboard_manager::init())
        // Only Rust opens things: no script in the page to catch links.
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
}
