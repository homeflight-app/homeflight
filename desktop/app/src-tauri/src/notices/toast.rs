//! A notice on Windows. Not by the plugin: to hear a click it holds a thread for each toast until the user
//! touches it. Here the toast carries an address (`link`), and nothing of the app waits for it.

use std::env;

use tauri::AppHandle;
use tauri::async_runtime::spawn_blocking;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::core::HSTRING;

use super::{Notice, link};

/// Who a program run from the build folder goes out as: Windows knows no name of its own for it.
pub const POWERSHELL: &str =
    "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

/// Shows `notice`. What it says is on Home too, whether the system shows it or not.
pub fn show(app: &AppHandle, notice: &Notice) {
    let (app, xml) = (app.clone(), link::xml(notice, notice.first_send));
    spawn_blocking(move || send(sender(&app), &xml));
}

/// Hands the toast `xml` to the system, in the name of `app_id`.
///
/// # Errors
/// When the system does not take it.
pub fn send(app_id: &str, xml: &str) -> windows::core::Result<()> {
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    // The Store package has its own name in Windows, and may take no other.
    let notifier = if crate::package::packaged() {
        ToastNotificationManager::CreateToastNotifier()
    } else {
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))
    };
    notifier?.Show(&toast)
}

/// Who Windows says it is from: it knows the installed app by its identifier.
fn sender(app: &AppHandle) -> &str {
    let built = env::current_exe().is_ok_and(|exe| {
        exe.parent()
            .is_some_and(|dir| dir.ends_with("target/debug") || dir.ends_with("target/release"))
    });
    if built {
        POWERSHELL
    } else {
        &app.config().identifier
    }
}
