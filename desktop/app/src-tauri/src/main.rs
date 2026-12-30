//! Entry point of the Homeflight desktop app.

// No console window behind the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> tauri::Result<()> {
    // Before any other thread. Without it the app only holds more memory.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let _ = hf_malloc::give_back_large();
    homeflight_lib::run()
}
