//! How the desktop app is being used, asked when something arrives.

use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use hf_core::api::SurfaceState;
use tauri::{AppHandle, Manager};

/// Where `loginctl` is looked for; `PATH` is not read.
const LOGINCTL: [&str; 2] = ["/usr/bin/loginctl", "/bin/loginctl"];

/// How long `loginctl` has to answer.
const ANSWER: Duration = Duration::from_millis(500);

/// The desktop app and its session.
pub struct AppSurface(pub AppHandle);

impl SurfaceState for AppSurface {
    fn locked(&self) -> bool {
        let session = std::env::var("XDG_SESSION_ID").ok();
        // Not every desktop gives it to what it starts: then the session the user is in front of.
        locked_by(&LOGINCTL, session.as_deref().or(Some("auto")))
    }

    fn focused(&self) -> bool {
        let window = self.0.get_webview_window("main");
        window.is_some_and(|w| w.is_focused().unwrap_or(false))
    }

    fn phone(&self) -> bool {
        false
    }
}

/// Whether `session` is locked, asked to the first of `programs` that starts. Only a clear "no" is
/// unlocked: with no session, no answer or a late one it counts as locked. So does a session that is not
/// in front: some desktops lock by showing the login screen, and mark nothing.
#[must_use]
pub fn locked_by(programs: &[&str], session: Option<&str>) -> bool {
    let named = |s: &&str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric());
    let Some(session) = session.filter(named) else {
        return true;
    };
    let said = said_of(programs, session).unwrap_or_default();
    let says = |line| said.lines().any(|said| said.trim() == line);
    !(says("LockedHint=no") && says("Active=yes"))
}

fn said_of(programs: &[&str], session: &str) -> Option<String> {
    let args = ["show-session", session, "-p", "LockedHint", "-p", "Active"];
    let mut child = programs.iter().find_map(|program| {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        command.spawn().ok()
    })?;
    let deadline = Instant::now() + ANSWER;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            _ => {
                // Nothing to tell: it counts as locked either way.
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut said = String::new();
    child.stdout.take()?.read_to_string(&mut said).ok()?;
    status.success().then_some(said)
}
