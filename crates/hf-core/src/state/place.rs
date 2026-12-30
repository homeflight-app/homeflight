//! Where each system keeps the data of an application.

use std::path::PathBuf;

/// `%APPDATA%\homeflight-cli`.
#[cfg(windows)] // Windows keeps application data under APPDATA.
pub(super) fn default_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || PathBuf::from(".homeflight-cli"),
            |appdata| PathBuf::from(appdata).join("homeflight-cli"),
        )
}

/// `~/Library/Application Support/homeflight-cli`.
#[cfg(target_os = "macos")] // macOS keeps application data in its Library folder.
pub(super) fn default_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || PathBuf::from(".homeflight-cli"),
            |home| {
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("homeflight-cli")
            },
        )
}

/// `$XDG_DATA_HOME/homeflight-cli`, or `~/.local/share/homeflight-cli`.
#[cfg(not(any(windows, target_os = "macos")))] // Other systems follow the XDG base directory.
pub(super) fn default_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("homeflight-cli");
    }
    std::env::var_os("HOME").map_or_else(
        || PathBuf::from(".homeflight-cli"),
        |home| PathBuf::from(home).join(".local/share/homeflight-cli"),
    )
}
