//! The commands: identity, the relay, pairing and what this device knows.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use hf_crypto::keys::Signer;
use hf_pairing::Reason;
use hf_proto::pairing::PairCode;
use serde_json::{Value, json};
use tokio::sync::mpsc::{self, UnboundedSender};

use hf_core::api::{
    Core, Event, EventSink, InviteBy, NoSurface, Options, PairFailure, PairStart, PairingStep,
    Platform, RelayConfig,
};
use hf_core::state::{self, Home, Store};
use hf_core::vault::FileVault;
use hf_core::{Error, peer};

use crate::ui::Ui;
use crate::{Command, DevicesCommand, FoldersCommand, PairCommand, RelayCommand};

/// Runs the command line.
///
/// # Errors
/// Whatever the command fails with.
pub async fn run(command: Command, home: &Home, ui: &Ui) -> Result<(), Error> {
    match command {
        Command::Init { name } => init(home, name.as_deref(), ui).await,
        Command::Relay {
            command:
                RelayCommand::Set {
                    url,
                    dev,
                    pin_cert,
                    iroh_relay,
                    iroh_pin_cert,
                },
        } => {
            let relay = RelayConfig {
                url,
                dev,
                pin_cert: pin_cert.map(fs::read).transpose()?,
                iroh_relay,
                iroh_pin_cert: iroh_pin_cert.map(fs::read).transpose()?,
            };
            relay_set(home, relay, ui).await
        }
        Command::Relay {
            command: RelayCommand::Check(args),
        } => crate::relay_check(args, ui).await,
        Command::Pair { command } => Box::pin(pair(home, command, ui)).await,
        Command::Devices { command: None } => devices(home, ui),
        Command::Devices {
            command: Some(DevicesCommand::Remove { name }),
        } => devices_remove(home, &name, ui),
        Command::Folders { command } => folders(home, command, ui).await,
        Command::Whoami => whoami(home, ui),
        Command::Send(args) => Box::pin(hf_core::send::send(home, ui, args.request())).await,
        Command::Receive { dir, once } => {
            let dir = dir.unwrap_or_else(|| PathBuf::from("."));
            // Without an identity this fails, before `Core::open` would make one.
            home.load()?;
            let engine = core(home, Arc::new(NoEvents), dir)?;
            Box::pin(engine.receive(ui, once)).await
        }
    }
}

/// The shells are told of changes; a command that ends has nothing to redraw.
struct NoEvents;

impl EventSink for NoEvents {
    fn on_event(&self, _event: Event) {}
}

/// The engine of this home, which locks it.
fn core(home: &Home, events: Arc<dyn EventSink>, inbox: PathBuf) -> Result<Core, Error> {
    Core::open(Options {
        home: home.dir.clone(),
        platform: Platform::Linux,
        vault: Arc::new(FileVault::new(home.dir.join("master.key"))),
        events,
        inbox,
        surface: Arc::new(NoSurface),
    })
}

/// `init`: a new identity, in a new home.
///
/// # Errors
/// `Usage` when the home already has an identity or for a bad name; `Io`.
async fn init(home: &Home, name: Option<&str>, ui: &Ui) -> Result<(), Error> {
    if home.store.exists()? {
        return Err(Error::Usage(format!(
            "an identity already exists in {}",
            home.dir.display()
        )));
    }
    let name = name.unwrap_or("hf-cli");
    // `set_name` refuses it too, but only after `Core::open` has made the identity.
    if !(1..=64).contains(&name.len()) {
        return Err(Error::Usage("the name must be 1 to 64 bytes".into()));
    }
    core(home, Arc::new(NoEvents), PathBuf::from("."))?
        .set_name(name)
        .await?;
    let identity = hex::encode(state::identity_key(&home.load()?)?.public());
    ui.result(
        &json!({"name": name, "identity": identity, "home": home.dir}),
        format!("{name} in {}", home.dir.display()),
    );
    Ok(())
}

/// `relay set`: registers the mailbox with the relay (§8.4) and keeps it, with the iroh relay if given.
///
/// # Errors
/// `Io` for a certificate; `Relay` when the registration fails; `Usage` without `init` or for an iroh
/// relay URL that does not parse.
async fn relay_set(home: &Home, relay: RelayConfig, ui: &Ui) -> Result<(), Error> {
    // Without an identity this fails, before `Core::open` would make one.
    let before = home.load()?;
    let url = relay.url.clone();
    core(home, Arc::new(NoEvents), PathBuf::from("."))?
        .set_relay(relay)
        .await?;
    let state = home.load()?;
    if state.card != before.card && !state.devices.is_empty() {
        ui.say(
            "paired computers keep using the previous relay; to change it, both must start with a new `--home` and pair again",
        );
    }
    ui.result(
        &json!({
            "relay": state.relay.as_ref().map(|r| r.url.clone()),
            "iroh_relay": state.iroh_relay,
            "registered": true
        }),
        format!("relay {url} registered"),
    );
    Ok(())
}

/// `whoami`.
///
/// # Errors
/// `Usage` without `init`.
fn whoami(home: &Home, ui: &Ui) -> Result<(), Error> {
    let state = home.load()?;
    let identity = hex::encode(state::identity_key(&state)?.public());
    let relay: Option<String> = state.relay.as_ref().map(|r| r.url.clone());
    ui.result(
        &json!({"name": state.name, "identity": identity, "relay": relay}),
        format!(
            "{}\nidentity: {identity}\nrelay: {}",
            state.name,
            relay.as_deref().unwrap_or("none")
        ),
    );
    Ok(())
}

/// `devices`.
///
/// # Errors
/// `Usage` without `init`.
fn devices(home: &Home, ui: &Ui) -> Result<(), Error> {
    let state = home.load()?;
    let rows: Vec<Value> = state
        .devices
        .iter()
        .map(|d| {
            let folders: Vec<&str> = d.folders.iter().map(|f| f.label.as_str()).collect();
            json!({
                "name": d.name, "platform": d.platform, "identity": d.identity, "folders": folders,
                "person": !d.is_own()
            })
        })
        .collect();
    let mut text = String::new();
    for device in &state.devices {
        let platform = device.platform;
        let person = if device.is_own() { "" } else { ", a person" };
        let line = format!("{} ({platform}{person})\n", device.name);
        text.push_str(&line);
        for folder in &device.folders {
            let line = format!("  folder: {}\n", folder.label);
            text.push_str(&line);
        }
    }
    if text.is_empty() {
        text.push_str("no devices");
    }
    ui.result(&json!({"devices": rows}), text.trim_end());
    Ok(())
}

/// `devices remove`: takes one paired device out of this home's list.
///
/// # Errors
/// `Usage` for an unknown or ambiguous name; `Io` and `Json` for the state.
fn devices_remove(home: &Home, name: &str, ui: &Ui) -> Result<(), Error> {
    let mut state = home.load()?;
    let identity = peer::resolve(&state.devices, name)?.identity.clone();
    state.devices.retain(|d| d.identity != identity);
    home.store.save(&state)?;
    ui.result(
        &json!({"removed": name}),
        format!("Removed {name}. Remove this computer on {name} too: removal is one-sided."),
    );
    Ok(())
}

/// `folders`, `folders add` and `folders remove`.
///
/// # Errors
/// `Usage` without `init`, for an unknown label and as [`Core::add_folder`].
async fn folders(home: &Home, command: Option<FoldersCommand>, ui: &Ui) -> Result<(), Error> {
    // Without an identity this fails, before `Core::open` would make one.
    home.load()?;
    let engine = core(home, Arc::new(NoEvents), PathBuf::from("."))?;
    match command {
        None => {}
        Some(FoldersCommand::Add { path, label }) => {
            let name = || Some(path.canonicalize().ok()?.file_name()?.to_str()?.to_owned());
            let label = label.or_else(name).unwrap_or_default();
            engine.add_folder(path, &label).await?;
        }
        Some(FoldersCommand::Remove { label }) => {
            let found = engine.folders().into_iter().find(|f| f.label == label);
            let found = found.ok_or_else(|| Error::Usage(format!("no folder `{label}`")))?;
            engine.remove_folder(&found.id).await?;
        }
    }
    let list = engine.folders();
    let lines = list
        .iter()
        .map(|f| format!("{}: {}", f.label, f.path.display()));
    let mut text = lines.collect::<Vec<_>>().join("\n");
    if text.is_empty() {
        text.push_str("no folders");
    }
    ui.result(&json!({"folders": list}), text);
    Ok(())
}

/// The pairing steps of the engine, for the command to print.
struct Steps(UnboundedSender<PairingStep>);

impl EventSink for Steps {
    fn on_event(&self, event: Event) {
        if let Event::Pairing { step, .. } = event {
            // The command stopped listening only when it is ending.
            let _ = self.0.send(step);
        }
    }
}

/// The last `pair-done` was lost after this side confirmed (§9.5 rule 4): the peer may have paired.
const PAIR_DONE_LOST: &str = "the other computer did not answer in time. If it says Paired, remove this computer there and pair again";

/// What a `pair` command starts, and whether it answers yes by itself.
fn pair_start(command: PairCommand, state: &state::State) -> Result<(PairStart, bool), Error> {
    Ok(match command {
        PairCommand::Invite {
            person: true,
            name,
            folder,
            yes,
        } => {
            let id = |label: String| {
                let found = state.folders.iter().find(|f| f.label == label);
                let found = found.map(|f| f.id.clone());
                found.ok_or_else(|| Error::Usage(format!("no folder `{label}`")))
            };
            let folder = folder.map(id).transpose()?;
            let by = InviteBy::Link;
            let name_hint = name.unwrap_or_default();
            let start = PairStart::InvitePerson {
                by,
                folder,
                name_hint,
            };
            (start, yes)
        }
        PairCommand::Invite { yes, .. } => (PairStart::InviteOwnQr, yes),
        // The link is the QR text, so it enters as the app's camera would (§9.2 rule 2).
        PairCommand::Join { link, yes } => {
            let scanned = true;
            (PairStart::JoinLink { link, scanned }, yes)
        }
        PairCommand::Code {
            person: true,
            name,
            yes,
        } => {
            let start = PairStart::InvitePerson {
                by: InviteBy::Code,
                folder: None,
                name_hint: name.unwrap_or_default(),
            };
            (start, yes)
        }
        PairCommand::Code { yes, .. } => (PairStart::InviteOwnCode, yes),
        PairCommand::CodeJoin {
            digits,
            person,
            yes,
        } => {
            let join = if person {
                PairStart::JoinPersonCode
            } else {
                PairStart::JoinCode
            };
            (join(digits), yes)
        }
    })
}

/// `pair invite|join|code|code-join`: starts the pairing and follows it to its end.
///
/// # Errors
/// `Usage` without `init` or a relay, for an unknown folder or a failed pairing; `Pair`, `Proto`, `Io`.
async fn pair(home: &Home, command: PairCommand, ui: &Ui) -> Result<(), Error> {
    // Without an identity this fails, before `Core::open` would make one.
    let state = home.load()?;
    let (start, yes) = pair_start(command, &state)?;
    let (sender, mut steps) = mpsc::unbounded_channel();
    let engine = core(home, Arc::new(Steps(sender)), PathBuf::from("."))?;
    let id = engine.pair_start(start).await?;
    let mut confirmed = false;
    while let Some(step) = steps.recv().await {
        match step {
            PairingStep::ShowLink(link) => ui.result(
                &json!({"link": link}),
                format!("Link (QR): {link}\nWaiting for the other computer to use it…"),
            ),
            PairingStep::ShowCode(code) => ui.result(
                &json!({"code": code, "nameplate": PairCode::parse(&code)?.nameplate()}),
                format!("Code: {code}\nType it on the other computer; waiting…"),
            ),
            PairingStep::Emojis {
                emojis,
                peer_name,
                platform,
                person,
            } => {
                ui.say(format!("Emojis: {}", emojis.join(" ")));
                let question = if person {
                    format!("Is it {peer_name} (platform {platform}), another person?")
                } else {
                    format!("Pair with {peer_name} (platform {platform})?")
                };
                confirmed = yes || crate::ui::confirm(&question);
                engine.pair_confirm(&id, confirmed);
            }
            PairingStep::Paired { name } => {
                ui.result(&json!({"paired": name}), format!("Paired with {name}"));
                return Ok(());
            }
            PairingStep::Failed(failure) => return Err(pair_error(failure, confirmed)),
        }
    }
    Err(Error::Usage("pairing failed".into()))
}

/// The line a failed pairing ends with.
fn pair_error(failure: PairFailure, confirmed: bool) -> Error {
    match failure {
        PairFailure::Used => Error::Pair(Reason::InviteUsed),
        PairFailure::Expired => Error::Pair(Reason::InviteExpired),
        PairFailure::NotFromCamera => Error::Pair(Reason::ScanFromApp),
        PairFailure::Timeout if confirmed => Error::Usage(PAIR_DONE_LOST.into()),
        PairFailure::Timeout => Error::Pair(Reason::Timeout),
        PairFailure::Refused => Error::Usage("pairing: refused".into()),
        PairFailure::Already | PairFailure::Other => Error::Usage("pairing failed".into()),
    }
}
