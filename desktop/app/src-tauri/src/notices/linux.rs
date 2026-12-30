//! Linux: the notices are sent here, not by the plugin, which cannot say the app's name or its desktop
//! entry: elementary titled a notice with no second line `homeflight`, and listed all under "Others".
//! One connection and one thread that listens serve all of them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tauri::AppHandle;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

use super::{Notice, system};

/// The name of the theme's sound the deb installs.
const ARRIVAL: &str = "homeflight-arrival";
const BUS: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

struct Sender {
    server: Proxy<'static>,
    /// The notices on screen or in the list: whether a click asks about the first sends.
    shown: Arc<Mutex<HashMap<u32, bool>>>,
}

impl Sender {
    fn new(connection: &Connection, click: impl Fn(bool) + Send + 'static) -> zbus::Result<Self> {
        let server: Proxy<'static> = Proxy::new(connection, BUS, PATH, BUS)?;
        let shown = Arc::<Mutex<HashMap<u32, bool>>>::default();
        // Listening before anything is sent.
        let signals = server.receive_all_signals()?;
        let heard = Arc::clone(&shown);
        std::thread::spawn(move || {
            for signal in signals {
                let member = signal.header().member().map(ToString::to_string);
                let mut heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
                if member.as_deref() == Some("NotificationClosed") {
                    if let Ok((id, _)) = signal.body().deserialize::<(u32, u32)>() {
                        heard.remove(&id);
                    }
                } else if let Ok((id, action)) = signal.body().deserialize::<(u32, String)>()
                    && action == "default"
                    // Other apps' notices are told here too.
                    && let Some(&ask) = heard.get(&id)
                {
                    drop(heard);
                    click(ask);
                }
            }
        });
        Ok(Self { server, shown })
    }

    fn send(&self, notice: &Notice) -> zbus::Result<()> {
        // The `.desktop` file of the deb.
        let mut hints = HashMap::from([("desktop-entry", Value::from("Homeflight"))]);
        if notice.sounds() {
            hints.insert("sound-name", Value::from(ARRIVAL));
        }
        // Held across the call: a click cannot be heard before the notice is known.
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        // A click on the notice itself is reported only when it offers this action.
        let what = (
            "Homeflight",
            0_u32,
            "homeflight",
            notice.title.as_str(),
            notice.body.as_str(),
            ["default", ""].as_slice(),
            hints,
            -1_i32,
        );
        let id: u32 = self.server.call("Notify", &what)?;
        shown.insert(id, notice.first_send);
        Ok(())
    }
}

/// What is in `slot`, made if it is not there. What could not be made is tried again the next time: at login
/// the app may start before the bus.
fn kept<T>(slot: &Mutex<Option<Arc<T>>>, make: impl FnOnce() -> Option<T>) -> Option<Arc<T>> {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_none() {
        *slot = make().map(Arc::new);
    }
    slot.clone()
}

/// Shows it. The call goes on a thread that ends with it: `zbus` cannot block inside the runtime.
pub(super) fn show(app: &AppHandle, notice: &Notice) {
    static SENDER: Mutex<Option<Arc<Sender>>> = Mutex::new(None);
    let (app, notice) = (app.clone(), notice.clone());
    std::thread::spawn(move || {
        let sender = kept(&SENDER, || {
            let connection = Connection::session().ok()?;
            Sender::new(&connection, move |ask| system::clicked(&app, ask)).ok()
        });
        // What it says is on Home too, whether the system shows it or not.
        if let Some(sender) = sender {
            let _ = sender.send(&notice);
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
// The signature is the one the bus calls.
#[allow(clippy::needless_pass_by_value, clippy::used_underscore_binding)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    use zbus::blocking::connection::Builder;
    use zbus::message::Header;
    use zbus::zvariant::OwnedValue;

    use super::super::About;
    use super::*;

    /// Who sent, the app's name and the desktop entry of each notice.
    type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

    struct Server(Seen);

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Server {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            app: String,
            _replaces: u32,
            _icon: String,
            _summary: String,
            _body: String,
            _actions: Vec<String>,
            hints: HashMap<String, OwnedValue>,
            _timeout: i32,
            #[zbus(header)] header: Header<'_>,
        ) -> u32 {
            let entry = String::try_from(hints["desktop-entry"].try_clone().unwrap()).unwrap();
            let mut seen = self.0.lock().unwrap();
            seen.push((header.sender().unwrap().to_string(), app, entry));
            u32::try_from(seen.len()).unwrap()
        }
    }

    #[test]
    fn a_bus_that_was_not_there_is_looked_for_again_and_one_that_was_is_kept() {
        let slot = Mutex::default();
        assert!(kept(&slot, || None::<u8>).is_none());
        assert_eq!(kept(&slot, || Some(1)).as_deref(), Some(&1));
        assert_eq!(kept(&slot, || Some(2)).as_deref(), Some(&1));
    }

    #[test]
    fn one_connection_says_whose_every_notice_is_and_hears_its_click() {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let at = || Builder::address(address.trim()).unwrap();
        let seen = Seen::default();
        let server = at().serve_at(PATH, Server(Arc::clone(&seen))).unwrap();
        let server = server.name(BUS).unwrap().build().unwrap();
        let (clicks, clicked) = mpsc::channel();
        let sender = Sender::new(&at().build().unwrap(), move |ask| clicks.send(ask).unwrap());
        let sender = sender.unwrap();
        for about in [About::Ask, About::Other] {
            sender
                .send(&Notice::new(about, "Ana".into(), String::new()))
                .unwrap();
        }
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[0], seen[1]);
        assert_eq!(
            (seen[0].1.as_str(), seen[0].2.as_str()),
            ("Homeflight", "Homeflight")
        );
        let deb = include_str!("../../tauri.conf.json");
        assert!(deb.contains("/usr/share/applications/Homeflight.desktop"));
        // Another app's notice, then ours.
        for id in [9_u32, 1, 2] {
            server
                .emit_signal(None::<()>, PATH, BUS, "ActionInvoked", &(id, "default"))
                .unwrap();
        }
        let soon = Duration::from_secs(5);
        assert!(clicked.recv_timeout(soon).unwrap());
        assert!(!clicked.recv_timeout(soon).unwrap());
        daemon.kill().unwrap();
        daemon.wait().unwrap();
    }
}
