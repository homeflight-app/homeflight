//! What Windows' firewall does with this program. Windows asks the user the first time the app listens on each
//! kind of network, and blocks it until they allow it: the page says so before, and in Settings while it is
//! blocked. Nothing here changes a rule. The rules are read from the registry, where the firewall keeps
//! them; the networks in use only by COM, as Windows lets a normal user read them nowhere else.

use std::sync::atomic::Ordering;
use std::time::Duration;

use hf_core::api::Core;
use serde::Serialize;

use crate::commands::CommandError;
use crate::state::AppState;

/// The bits of [`Rule::profiles`], as the firewall's own.
pub const DOMAIN: u8 = 1;
/// A network the user called private.
pub const PRIVATE: u8 = 2;
/// Any other network.
pub const PUBLIC: u8 = 4;

/// `FirewallState` of `types.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallState {
    /// Not Windows, it does not say, or its rules are only for other networks.
    Unknown,
    /// No rule names this program: Windows has not asked yet.
    None,
    /// What others start comes in.
    Allowed,
    /// On a network in use now, what others start does not come in.
    Blocked,
}

/// A rule about what comes in to a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    app: String,
    enabled: bool,
    blocks: bool,
    profiles: u8,
}

impl Rule {
    /// The rule in a value of `FirewallRules`: `v2.31|Action=Block|Active=TRUE|Dir=In|Profile=Public|App=…|`.
    /// `None` for one of what goes out, or of no program.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let fields = || value.split('|').filter_map(|field| field.split_once('='));
        let get = |name: &str| {
            fields()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
        };
        if get("Dir") != Some("In") {
            return None;
        }
        let named = fields().filter(|(key, _)| *key == "Profile");
        let profiles = named.fold(0, |all, (_, profile)| {
            all | match profile {
                "Domain" => DOMAIN,
                "Private" => PRIVATE,
                "Public" => PUBLIC,
                _ => 0,
            }
        });
        Some(Rule {
            app: get("App")?.to_owned(),
            enabled: get("Active") == Some("TRUE"),
            blocks: get("Action") == Some("Block"),
            // One that names none is for all.
            profiles: if profiles == 0 {
                DOMAIN | PRIVATE | PUBLIC
            } else {
                profiles
            },
        })
    }
}

/// What `rules` do with the program `exe` on the networks of `now`, the profiles in use; 0 when not known.
#[must_use]
pub fn decide(rules: &[Rule], exe: &str, now: u8) -> FirewallState {
    let exe = exe.to_lowercase();
    let mut own = rules
        .iter()
        .filter(|rule| rule.app.to_lowercase() == exe)
        .peekable();
    if own.peek().is_none() {
        return FirewallState::None;
    }
    let (blocks, allows): (Vec<_>, Vec<_>) = own
        .filter(|rule| rule.enabled && rule.profiles & now != 0)
        .partition(|rule| rule.blocks);
    // Windows gives a block the precedence.
    if !blocks.is_empty() {
        FirewallState::Blocked
    } else if !allows.is_empty() {
        FirewallState::Allowed
    } else {
        FirewallState::Unknown
    }
}

impl AppState {
    /// Whether the engine is not to listen yet: Windows would ask before the first page has said that it will.
    /// Only on the first run, while there is nobody to receive from: one that cannot tell listens.
    #[must_use]
    pub fn listens_later(&self, firewall: FirewallState) -> bool {
        firewall == FirewallState::None
            && self
                .core()
                .is_ok_and(|core| core.is_alone().unwrap_or(false))
    }

    /// Runs the engine, beside `follow` and the registering: at once, or `later`, when a device is being added.
    /// The relay is only called: nobody is asked for that.
    pub async fn run(&self, later: bool, follow: impl Future<Output = ()>) {
        self.quiet.store(later, Ordering::SeqCst);
        let listen = async {
            if later {
                self.adding.notified().await;
                self.quiet.store(false, Ordering::SeqCst);
            }
            // While it is opened with another folder it cannot be held, for as long as a disk takes.
            while !self.closed.load(Ordering::SeqCst) {
                if let Ok(core) = self.held().await {
                    return core.start().await;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        tokio::join!(listen, self.keep_registering(), follow);
    }

    /// Starts `core`, unless it is not to listen yet.
    pub(crate) async fn start(&self, core: &Core) {
        if !self.quiet.load(Ordering::SeqCst) {
            core.start().await;
        }
    }
}

/// What the firewall does with this program now.
#[tauri::command]
pub async fn firewall_state() -> FirewallState {
    within(system::read).await
}

/// What `read` says, within 3 s: the engine waits for it to start, and Windows' network service may stall.
pub async fn within(
    read: impl FnOnce() -> Option<FirewallState> + Send + 'static,
) -> FirewallState {
    let read = tauri::async_runtime::spawn_blocking(read);
    match tokio::time::timeout(Duration::from_secs(3), read).await {
        Ok(Ok(Some(state))) => state,
        _ => FirewallState::Unknown,
    }
}

/// Opens Windows' own page of the programs its firewall allows.
///
/// # Errors
/// Code `io` when it does not open, as on any other system.
#[tauri::command]
pub async fn open_firewall() -> Result<(), CommandError> {
    system::open().map_err(|error| hf_core::Error::from(error).into())
}

#[cfg(not(windows))]
mod system {
    use std::io;

    use super::FirewallState;

    pub(super) fn read() -> Option<FirewallState> {
        None
    }

    pub(super) fn open() -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
mod system {
    use std::io;
    use std::path::Path;
    use std::process::Command;

    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, NLM_ENUM_NETWORK_CONNECTED, NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED,
        NLM_NETWORK_CATEGORY_PRIVATE, NLM_NETWORK_CATEGORY_PUBLIC, NetworkListManager,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows_registry::LOCAL_MACHINE;

    use super::{DOMAIN, FirewallState, PRIVATE, PUBLIC, Rule, decide};

    const RULES: &str =
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";
    const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    pub(super) fn read() -> Option<FirewallState> {
        let exe = std::env::current_exe().ok()?;
        let key = LOCAL_MACHINE.open(RULES).ok()?;
        let values = key.values().ok()?;
        let rules: Vec<Rule> = values
            .filter_map(|(_, value)| Rule::parse(&String::try_from(value).ok()?))
            .collect();
        Some(decide(&rules, exe.to_str()?, profiles().unwrap_or(0)))
    }

    /// The profiles of the networks connected now.
    #[allow(unsafe_code)]
    fn profiles() -> Result<u8, windows::core::HRESULT> {
        // SAFETY: COM is started on this thread for these calls, and ended only if it was started here, once
        // `connected` has let go of all it asked for, and of its error only the code is left.
        unsafe {
            let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let all = connected().map_err(|error| error.code());
            if started {
                CoUninitialize();
            }
            all
        }
    }

    /// [`profiles`], from Windows' list of networks.
    ///
    /// # Safety
    /// COM must be started on this thread.
    #[allow(unsafe_code)]
    unsafe fn connected() -> windows::core::Result<u8> {
        // SAFETY: the caller has started COM; every pointer is one the bindings make and own.
        unsafe {
            let list: INetworkListManager =
                CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
            let networks = list.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
            let mut all = 0;
            loop {
                let mut one = [None];
                networks.Next(&mut one, None)?;
                let [Some(network)] = one else {
                    return Ok(all);
                };
                all |= match network.GetCategory()? {
                    NLM_NETWORK_CATEGORY_PUBLIC => PUBLIC,
                    NLM_NETWORK_CATEGORY_PRIVATE => PRIVATE,
                    NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => DOMAIN,
                    _ => 0,
                };
            }
        }
    }

    /// By its whole path, which the environment cannot change.
    pub(super) fn open() -> io::Result<()> {
        let root = LOCAL_MACHINE.open(VERSION);
        let root = root.and_then(|key| key.get_string("SystemRoot"));
        let root = root.map_err(io::Error::other)?;
        Command::new(Path::new(&root).join(r"System32\control.exe"))
            .args(["/name", "Microsoft.WindowsFirewall"])
            .args(["/page", "pageConfigureApps"])
            .spawn()
            .map(drop)
    }

    #[cfg(test)]
    mod tests {
        /// On a PC with a network. Without it a block would never be told.
        #[test]
        fn the_profile_in_use_is_known() {
            assert_ne!(super::profiles().unwrap_or(0), 0);
        }
    }
}
