//! `hf-cli`: a developer tool that creates an identity, registers with a relay and pairs two machines as
//! own devices (§9), by QR link or by code. See `scripts/two-machines.md` for the two-machine run.
#![allow(clippy::print_stdout)] // a binary: its output is what it is for

mod run;
mod ui;

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, Parser, Subcommand, ValueEnum};
use hf_core::Error;
use hf_core::lock::Lock;
use hf_core::state::{FileStore, Home};
use hf_core::vault::FileVault;
use hf_proto::relay::Capabilities;
use hf_transport_relay::{RelayConfig, capabilities};
use serde_json::{Value, json};

use crate::ui::Ui;

/// The path to use: `auto` (iroh, then the mailbox pipe), `direct` (iroh) or `relay` (the pipe).
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Via {
    /// iroh first, then the mailbox pipe if it fails.
    Auto,
    /// iroh only.
    Direct,
    /// The relay's mailbox pipe only.
    Relay,
}

#[derive(Parser)]
#[command(name = "hf-cli", version, about = "Homeflight, from the command line")]
struct Cli {
    /// State directory (default: $XDG_DATA_HOME/homeflight-cli).
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,
    /// JSON on stdout, progress on stderr.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

/// `send`: files to a paired device, or a stored transfer to resume.
#[derive(Args)]
pub struct SendArgs {
    /// The files to send.
    #[arg(value_name = "PATH")]
    pub path: Vec<PathBuf>,
    /// The name or identity of the device to send it to.
    #[arg(long)]
    pub to: Option<String>,
    /// Put the files in this folder of that device.
    #[arg(long, value_name = "LABEL", conflicts_with = "resume")]
    pub folder: Option<String>,
    /// The path to use: `auto` (iroh, then the mailbox pipe), `direct` (iroh) or `relay` (the pipe).
    #[arg(long, value_enum, default_value = "auto")]
    pub via: Via,
    /// Go on with a stored transfer by its id.
    #[arg(long, value_name = "TID")]
    pub resume: Option<String>,
    /// Give up after this many seconds without delivering a new object (0 = one round).
    #[arg(long = "retry-for", value_name = "SECONDS", default_value_t = 600)]
    pub retry_for: u64,
}

impl SendArgs {
    /// This command's arguments as the engine's request.
    #[must_use]
    pub fn request(self) -> hf_core::send::SendRequest {
        hf_core::send::SendRequest {
            paths: self.path,
            to: self.to,
            folder: self.folder,
            via: match self.via {
                Via::Auto => hf_core::send::Via::Auto,
                Via::Direct => hf_core::send::Via::Direct,
                Via::Relay => hf_core::send::Via::Relay,
            },
            resume: self.resume,
            retry_for: self.retry_for,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// Create this machine's identity in the home directory.
    Init {
        /// Device name the other machine will show (default: hf-cli).
        #[arg(long)]
        name: Option<String>,
    },
    /// The relay this device uses.
    Relay {
        #[command(subcommand)]
        command: RelayCommand,
    },
    /// Pair another machine, by QR link or by code.
    Pair {
        #[command(subcommand)]
        command: PairCommand,
    },
    /// List the devices paired with this one, or remove one.
    Devices {
        #[command(subcommand)]
        command: Option<DevicesCommand>,
    },
    /// List the folders other devices of yours can send to, add one or remove one.
    Folders {
        #[command(subcommand)]
        command: Option<FoldersCommand>,
    },
    /// Show this device's name and identity.
    Whoami,
    /// Send files to a paired device, or go on with a stored send.
    Send(SendArgs),
    /// Receive a file into a directory.
    Receive {
        /// Where the files go (default: the current directory).
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Receive one transfer and exit.
        #[arg(long)]
        once: bool,
    },
}

#[derive(Subcommand)]
enum DevicesCommand {
    /// Remove a device from this home's list.
    Remove {
        /// The name or identity of the device to remove.
        name: String,
    },
}

#[derive(Subcommand)]
enum FoldersCommand {
    /// Make an existing directory a destination.
    Add {
        path: PathBuf,
        /// What to call it (default: the directory's name).
        #[arg(long)]
        label: Option<String>,
    },
    /// Stop receiving into a folder; its files stay.
    Remove {
        /// The folder's label.
        label: String,
    },
}

#[derive(Subcommand)]
enum RelayCommand {
    /// Register with a relay and keep it as this device's relay.
    Set {
        /// Relay base URL, such as `https://relay.example` or, with `--dev`, `http://host:port`.
        url: String,
        /// Allow a plain `http://` relay: local development only.
        #[arg(long)]
        dev: bool,
        /// Trust this DER certificate instead of the web roots.
        #[arg(long, value_name = "FILE")]
        pin_cert: Option<PathBuf>,
        /// This user's `iroh-relay`, for the direct path across the Internet: `https://relay.example`.
        #[arg(long = "iroh-relay", value_name = "URL")]
        iroh_relay: Option<String>,
        /// Trust this DER certificate for the iroh relay instead of the web roots.
        #[arg(long = "iroh-pin-cert", value_name = "FILE", requires = "iroh_relay")]
        iroh_pin_cert: Option<PathBuf>,
    },
    /// Fetch and print the relay's capabilities as JSON.
    Check(CheckArgs),
}

#[derive(Args)]
struct CheckArgs {
    /// Relay base URL, such as `https://relay.example` or, with `--dev`, `http://host:port`.
    origin: String,
    /// Allow a plain `http://` relay: local development only.
    #[arg(long)]
    dev: bool,
    /// Connect to this address instead of resolving `host`, as `host:port:addr`.
    #[arg(long, value_name = "HOST:PORT:ADDR")]
    resolve: Option<String>,
}

#[derive(Subcommand)]
enum PairCommand {
    /// Print this device's link (its QR text) and wait for the other machine.
    Invite {
        /// Invite another person: the link lasts 24 hours and they may only send here.
        #[arg(long)]
        person: bool,
        /// What you call that person.
        #[arg(long, requires = "person", required_if_eq("person", "true"))]
        name: Option<String>,
        /// Let that person send to this folder instead of the inbox.
        #[arg(long, value_name = "LABEL", requires = "person")]
        folder: Option<String>,
        /// Answer the confirmation with yes.
        #[arg(long, hide = true)]
        yes: bool,
    },
    /// Join with a link printed by the other machine.
    Join {
        link: String,
        /// Answer the confirmation with yes.
        #[arg(long, hide = true)]
        yes: bool,
    },
    /// Print the 9-digit code and wait for the other machine.
    Code {
        /// Invite another person instead of a machine of yours.
        #[arg(long)]
        person: bool,
        /// What you call that person.
        #[arg(long, requires = "person", required_if_eq("person", "true"))]
        name: Option<String>,
        /// Answer the confirmation with yes.
        #[arg(long, hide = true)]
        yes: bool,
    },
    /// Join with the 9 digits the other machine shows.
    #[command(name = "code-join")]
    CodeJoin {
        digits: String,
        /// The digits come from another person, not from a machine of yours.
        #[arg(long)]
        person: bool,
        /// Answer the confirmation with yes.
        #[arg(long, hide = true)]
        yes: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Cli::parse();
    if let Command::Pair { command } = &args.command {
        let yes = match command {
            PairCommand::Invite { yes, .. }
            | PairCommand::Join { yes, .. }
            | PairCommand::Code { yes, .. }
            | PairCommand::CodeJoin { yes, .. } => *yes,
        };
        if yes && std::env::var("HF_CLI_TEST_YES").ok().as_deref() != Some("1") {
            eprintln!("--yes is for tests: compare the emojis on both computers and answer y");
            return ExitCode::from(2);
        }
    }
    let home = Home::open(args.home);
    let home = Home {
        store: FileStore::new(
            home.dir.clone(),
            Arc::new(FileVault::new(home.dir.join("master.key"))),
        ),
        dir: home.dir,
    };
    let _lock = match &args.command {
        // `init`, `relay set`, `pair` and `receive` lock the home in `Core::open`; `relay check` reads nothing.
        Command::Pair { .. }
        | Command::Receive { .. }
        | Command::Devices { command: None }
        | Command::Folders { .. }
        | Command::Whoami
        | Command::Init { .. }
        | Command::Relay { .. } => None,
        _ => match Lock::take(&home.dir) {
            Ok(lock) => Some(lock),
            Err(error) => {
                eprintln!("hf-cli: {error}");
                return ExitCode::FAILURE;
            }
        },
    };
    let ui = Ui { json: args.json };
    match Box::pin(run::run(args.command, &home, &ui)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hf-cli: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `relay check`: `GET <origin>/v1/capabilities` with the client's HTTP/TLS rules, printed as JSON.
///
/// # Errors
/// `Relay` for a URL that is not `https://` without `--dev`, an unreachable or failing relay, or a
/// body that does not decode as capabilities; `Usage` for an invalid `--resolve`.
async fn relay_check(args: CheckArgs, ui: &Ui) -> Result<(), Error> {
    let mut config = RelayConfig::new(args.origin.as_str(), args.origin.as_str());
    config.dev = args.dev;
    let resolved = args.resolve.as_deref().map(parse_resolve).transpose()?;
    let caps = capabilities(config, resolved.as_ref().map(|(h, a)| (h.as_str(), *a))).await?;
    let value = capabilities_json(&caps);
    ui.result(&value, &value);
    Ok(())
}

/// Parses `--resolve host:port:addr`.
fn parse_resolve(text: &str) -> Result<(String, SocketAddr), Error> {
    let mut parts = text.splitn(3, ':');
    let (Some(host), Some(port), Some(addr)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Error::Usage("--resolve takes host:port:addr".into()));
    };
    if host.is_empty() {
        return Err(Error::Usage("--resolve needs a host".into()));
    }
    let port: u16 = port
        .parse()
        .map_err(|_| Error::Usage("--resolve has an invalid port".into()))?;
    let addr: IpAddr = addr
        .parse()
        .map_err(|_| Error::Usage("--resolve has an invalid address".into()))?;
    Ok((host.to_owned(), SocketAddr::new(addr, port)))
}

/// The capabilities as JSON, for `relay check`.
fn capabilities_json(caps: &Capabilities) -> Value {
    let keys: Vec<Value> = caps
        .push_keys
        .unverified()
        .keys
        .iter()
        .map(|k| json!({"key_id": k.key_id, "recipient": k.recipient, "not_after": k.not_after}))
        .collect();
    let issued = caps.push_keys.unverified().issued;
    json!({
        "versions": caps.versions, "mailbox": caps.mailbox,
        "pow": {"memory_kib": caps.pow.memory_kib, "iterations": caps.pow.iterations, "bits": caps.pow.bits},
        "push_keys": {"keys": keys, "issued": issued, "signature": hex::encode(caps.push_keys.sig())},
        "limits": {"pipe_wait": caps.limits.pipe_wait, "free_quota": caps.limits.free_quota, "mailbox_transfer_max": caps.limits.mailbox_transfer_max},
        "iroh_relay": caps.iroh_relay,
    })
}
