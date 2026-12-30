//! What a notice on Windows carries: an address the system opens at a click, also from its notification
//! center and when the app is not running. No handler waits for it. Compiled everywhere to be tested.

use std::path::Path;

use super::Notice;

/// The scheme of the address, registered for the user by the app and its installer.
pub const SCHEME: &str = "homeflight-notice";

/// The address of a click: one fixed word, and another for the question of a first send.
const OPEN: &str = "homeflight-notice:open";
const ASK: &str = "homeflight-notice:ask";

/// Whether these arguments are a start by that address, and if so whether it asks again about a first send.
///
/// Any page of the web can call the address: whatever else it says is ignored, and so is every other
/// argument of such a start. All it can do is what a click on the tray does.
#[must_use]
pub fn opened(args: &[String]) -> Option<bool> {
    let ours = |arg: &String| {
        let start = arg.get(..=SCHEME.len());
        start.is_some_and(|s| s.eq_ignore_ascii_case("homeflight-notice:"))
    };
    let found = args.iter().skip(1).any(ours);
    found.then(|| matches!(args, [_, only] if only == ASK))
}

/// What the system runs for the address, with `exe` and the address each in quotes.
#[must_use]
pub fn command(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// The toast of `notice`. A toast plays a file only from a package's own files: the system's sound
/// stays, and Windows plays it, so its Do Not Disturb wins.
#[must_use]
pub fn xml(notice: &Notice, ask: bool) -> String {
    let launch = if ask { ASK } else { OPEN };
    let audio = if notice.sounds() {
        ""
    } else {
        "<audio silent=\"true\"/>"
    };
    format!(
        "<toast duration=\"short\" activationType=\"protocol\" launch=\"{launch}\">\
         <visual><binding template=\"ToastGeneric\">\
         <text id=\"1\">{}</text><text id=\"2\"></text><text id=\"3\">{}</text>\
         </binding></visual>{audio}</toast>",
        escaped(&notice.title),
        escaped(&notice.body),
    )
}

/// `text` as the content of an element; what XML cannot hold is left out.
fn escaped(text: &str) -> String {
    let held = |c: &char| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..);
    let text: String = text.chars().filter(held).collect();
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    text.replace('>', "&gt;")
}
