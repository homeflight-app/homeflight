//! "Send with Homeflight" in the file manager of each system. What to write, and which files are
//! ours, is decided in code every system compiles; only the glue is per system.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub mod send_to;
pub mod service;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::{MARKER, SCRIPT};
#[cfg(target_os = "linux")]
pub use linux::{first_start, harden_autostart, nautilus_script, write_menus};
#[cfg(target_os = "macos")]
pub use macos::first_start;
#[cfg(windows)]
pub use windows::{first_start, shortcut, write_menus};
