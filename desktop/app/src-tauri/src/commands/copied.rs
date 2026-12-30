//! The files copied in a file manager. The page is told that there are some, or nothing at all as in
//! `WebKitGTK`, but not where they are.

use std::path::PathBuf;

use tauri::{AppHandle, Url};

/// The files the clipboard holds; empty when it holds none, or one whose name the page cannot hold.
#[tauri::command]
#[must_use]
pub async fn copied_files(app: AppHandle) -> Vec<String> {
    names(system::ask(&app).await)
}

/// `paths` as the page gets them. All or none: a part is not sent as if it were everything.
#[must_use]
pub fn names(paths: Vec<PathBuf>) -> Vec<String> {
    let names = paths
        .into_iter()
        .map(|path| path.into_os_string().into_string().ok());
    names.collect::<Option<_>>().unwrap_or_default()
}

/// The files in what a file manager copies on Linux: an address in each line, after `copy` or `cut` in
/// GNOME's own kind. Empty unless all are files of this computer.
#[must_use]
pub fn listed(list: &[u8]) -> Vec<PathBuf> {
    let list = String::from_utf8_lossy(list);
    let lines = list.split(['\r', '\n', '\0']);
    lines
        .filter(|line| {
            !line.is_empty() && !line.starts_with('#') && !matches!(*line, "copy" | "cut")
        })
        .map(|line| {
            Url::parse(line)
                .ok()
                .filter(|url| url.scheme() == "file")?
                .to_file_path()
                .ok()
        })
        .collect::<Option<_>>()
        .unwrap_or_default()
}

/// GTK answers for X11 and for Wayland, on the main thread and without holding it. Not `arboard`: GNOME
/// on Wayland has not the protocol it reads the clipboard with.
#[cfg(target_os = "linux")]
mod system {
    use std::path::PathBuf;
    use std::time::Duration;

    use gtk::gdk::{Atom, SELECTION_CLIPBOARD};
    use gtk::{Clipboard, SelectionData};
    use tauri::AppHandle;
    use tokio::sync::oneshot;

    /// How long the program that copied has to answer: a paste that comes later is a surprise.
    const ANSWER: Duration = Duration::from_secs(3);

    pub(super) async fn ask(app: &AppHandle) -> Vec<PathBuf> {
        let (tell, told) = oneshot::channel();
        let asked = app.run_on_main_thread(move || {
            let clipboard = Clipboard::get(&SELECTION_CLIPBOARD);
            clipboard.request_contents(&Atom::intern("text/uri-list"), move |clipboard, list| {
                let found = held(list);
                if !found.is_empty() {
                    let _ = tell.send(found);
                    return;
                }
                let gnome = Atom::intern("x-special/gnome-copied-files");
                clipboard.request_contents(&gnome, move |_, list| {
                    let _ = tell.send(held(list));
                });
            });
        });
        if asked.is_err() {
            return Vec::new();
        }
        let answer = tokio::time::timeout(ANSWER, told).await;
        answer.ok().and_then(Result::ok).unwrap_or_default()
    }

    fn held(list: &SelectionData) -> Vec<PathBuf> {
        super::listed(&list.data())
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::path::PathBuf;

    use tauri::AppHandle;
    use tokio::sync::oneshot;

    /// On the main thread, the only one macOS lets touch its clipboard.
    pub(super) async fn ask(app: &AppHandle) -> Vec<PathBuf> {
        let (tell, told) = oneshot::channel();
        let asked = app.run_on_main_thread(move || {
            let _ = tell.send(super::held());
        });
        if asked.is_err() {
            return Vec::new();
        }
        told.await.unwrap_or_default()
    }
}

#[cfg(windows)]
mod system {
    use std::path::PathBuf;

    use tauri::AppHandle;
    use tauri::async_runtime::spawn_blocking;

    /// Not on the main thread: Windows may ask the program that copied, which may not answer.
    pub(super) async fn ask(_: &AppHandle) -> Vec<PathBuf> {
        spawn_blocking(super::held).await.unwrap_or_default()
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn held() -> Vec<PathBuf> {
    let found = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get().file_list());
    found.unwrap_or_default()
}
