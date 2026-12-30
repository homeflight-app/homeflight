//! Running `receive`, pairing devices and pushing hand-made objects, shared by the receive tests.

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hf_crypto::envelope::{FileMeta, Seal, Sealer, TagKey};
use hf_crypto::keys::IdentityKey;
use hf_crypto::verify;
use hf_proto::common::Id16;
use hf_proto::envelope::chunk::ObjectHeader;
use hf_proto::identity::card::SignedCard;
use hf_transport_iroh::{Allow, Config, Error, IrohTransport, SentObject};
use iroh::{EndpointAddr, SecretKey, TransportAddr};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};
use tokio::time::timeout;

use super::{ok_json, start};

/// The state file of a home as JSON.
pub fn state(home: &Path) -> Value {
    super::state(home)
}

/// The bytes of a hex field of a home's state.
pub fn bytes_of(home: &Path, key: &str) -> Vec<u8> {
    hex::decode(state(home)[key].as_str().unwrap()).unwrap()
}

/// The iroh key of a home.
pub fn node_key(home: &Path) -> SecretKey {
    let bytes: [u8; 32] = bytes_of(home, "node").try_into().unwrap();
    SecretKey::from_bytes(&bytes)
}

/// Pairs `inviter` with `joiner` by link, with `--yes` answering the confirmation.
pub async fn pair(inviter: &Path, joiner: &Path) {
    let (pairing, first) = start(inviter, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    let answer = ok_json(joiner, &["pair", "join", &link]).await;
    assert_eq!(answer["paired"], state(inviter)["name"], "{answer}");
    let (ok, done) = pairing.finish().await;
    assert!(ok, "the inviter failed: {done}");
}

/// The direct addresses of the receivers started in this test process, by home.
fn addresses() -> &'static Mutex<HashMap<PathBuf, EndpointAddr>> {
    static ADDRESSES: OnceLock<Mutex<HashMap<PathBuf, EndpointAddr>>> = OnceLock::new();
    ADDRESSES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The UDP ports a process holds, from `/proc`: the receiver's iroh sockets, without its mDNS one.
#[cfg(target_os = "linux")] // Only Linux lists a process's sockets in /proc.
fn direct_ports(pid: u32) -> Vec<u16> {
    use std::collections::BTreeSet;

    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    let inodes: BTreeSet<String> = entries
        .filter_map(std::result::Result::ok)
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .filter_map(|p| {
            let text = p.to_str()?.to_owned();
            Some(text.strip_prefix("socket:[")?.strip_suffix(']')?.to_owned())
        })
        .collect();
    let Ok(table) = std::fs::read_to_string("/proc/net/udp") else {
        return Vec::new();
    };
    let mut ports: Vec<u16> = table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let local = *fields.get(1)?;
            let inode = fields.get(9)?;
            let port = u16::from_str_radix(local.rsplit(':').next()?, 16).ok()?;
            (inodes.contains(*inode) && port != 5353).then_some(port)
        })
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// Elsewhere mDNS finds the receiver, so no ports are known.
#[cfg(not(target_os = "linux"))] // Only Linux reads ports from /proc.
fn direct_ports(_pid: u32) -> Vec<u16> {
    Vec::new()
}

/// `b`'s receiver address: its loopback ports when this process can read them, else node id only.
fn receiver_addr(b: &Path, pid: Option<u32>) -> EndpointAddr {
    let ports = pid.map(direct_ports).unwrap_or_default();
    let addrs: Vec<TransportAddr> = ports
        .into_iter()
        .map(|port| TransportAddr::Ip(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)))
        .collect();
    let addr = EndpointAddr::from_parts(node_key(b).public(), addrs);
    addresses()
        .lock()
        .unwrap()
        .insert(b.to_path_buf(), addr.clone());
    addr
}

/// An endpoint of `a` talking to `b`, for pushing hand-made objects.
pub async fn client(a: &Path, b: &Path) -> (IrohTransport, EndpointAddr) {
    let b_id = node_key(b).public();
    let allow = Allow(Arc::new(move |p: &iroh::EndpointId| *p == b_id));
    let mut config = Config::new(node_key(a), allow);
    config.port_mapping = false;
    let transport = IrohTransport::bind(config).await.unwrap();
    let addr = addresses()
        .lock()
        .unwrap()
        .get(b)
        .cloned()
        .unwrap_or_else(|| EndpointAddr::from_parts(b_id, []));
    (transport, addr)
}

/// Pushes one object of `tid` with index `n` to `to`; again if its connection is lost, as whoever sends does:
/// of two devices that dial each other at once, iroh leaves a connection with no path now and then.
pub async fn push(transport: &IrohTransport, to: &EndpointAddr, tid: Id16, n: u64, bytes: &[u8]) {
    let sent = async {
        loop {
            match push_once(transport, to, tid, n, bytes).await {
                Err(Error::Stream(_)) => {}
                sent => break sent,
            }
        }
    };
    timeout(Duration::from_secs(30), sent)
        .await
        .unwrap()
        .unwrap();
}

/// Pushes one object, whatever becomes of its connection.
pub async fn push_once(
    transport: &IrohTransport,
    to: &EndpointAddr,
    tid: Id16,
    n: u64,
    bytes: &[u8],
) -> Result<SentObject, Error> {
    let header = ObjectHeader {
        transfer_id: tid,
        n,
        length: bytes.len() as u64,
        ..ObjectHeader::default()
    };
    transport
        .send_object(to.clone(), &header, Cursor::new(bytes.to_vec()))
        .await
}

/// Pushes `objects` of `tid` until `seen`, what the receiver does with them, and says what that was. That
/// they went out proves nothing: a connection that is lost takes along what was not read from it yet, and
/// a `receive --once` that has it all is gone before it says so.
pub async fn push_until<T>(
    transport: &IrohTransport,
    to: &EndpointAddr,
    tid: Id16,
    objects: &[(u64, Vec<u8>)],
    seen: impl Future<Output = T>,
) -> T {
    let objects: Vec<_> = objects
        .iter()
        .map(|(n, bytes)| (tid, *n, &bytes[..]))
        .collect();
    push_all_until(transport, to, &objects, seen).await
}

/// [`push_until`] with objects of several transfers. All go again, in their order: what the receiver lets
/// fall after one of them it lets fall every time.
pub async fn push_all_until<T>(
    transport: &IrohTransport,
    to: &EndpointAddr,
    objects: &[(Id16, u64, &[u8])],
    seen: impl Future<Output = T>,
) -> T {
    let pushing = async {
        for round in 1.. {
            for (tid, n, bytes) in objects {
                match push_once(transport, to, *tid, *n, bytes).await {
                    Ok(_) => {}
                    Err(Error::Stream(lost)) => eprintln!("round {round}, object {n}: {lost}"),
                    // Nobody is there: it ended, and `seen` says so, or `seen` never comes.
                    Err(other) => {
                        eprintln!("round {round}, object {n}: {other}");
                        std::future::pending::<()>().await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
            eprintln!("round {round} was not seen: all again");
        }
    };
    tokio::select! {
        seen = seen => seen,
        () = pushing => unreachable!(),
    }
}

/// Seals `data` as `name` from `a` to `b`, returning the transfer id, head and chunks.
pub type Sealed = (Id16, Vec<u8>, Vec<(u64, Vec<u8>)>);

/// Seals `data` as `name` from `a` to `b`.
pub fn sealed(a: &Path, name: &str, data: &[u8]) -> Sealed {
    let sa = state(a);
    let device = sa["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "b")
        .unwrap();
    let key = IdentityKey::from_seed(&bytes_of(a, "identity").try_into().unwrap());
    let token: [u8; 16] = hex::decode(device["token"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let card = SignedCard::decode(&hex::decode(device["card"].as_str().unwrap()).unwrap()).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let prekey = verify::prekey(verify::card(card, now).unwrap().prekey.clone(), now).unwrap();
    let seal = Seal {
        key: &key,
        to: &prekey,
        tag_key: TagKey::Token(token),
        created: now,
        expires: now + 3600,
    };
    let meta = FileMeta {
        name: name.into(),
        size: data.len() as u64,
        media_type: "application/octet-stream".into(),
        modified: 0,
    };
    let mut sealer = Sealer::files(seal, vec![meta], None).unwrap();
    let tid = sealer.transfer_id();
    let mut chunks: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    let mut sink = |index: u64, bytes: &[u8]| -> Result<(), hf_proto::Error> {
        chunks.entry(index).or_default().extend_from_slice(bytes);
        Ok(())
    };
    sealer.write(data, &mut sink).unwrap();
    let done = sealer.finish(&mut sink).unwrap();
    (tid, done.head, chunks.into_iter().collect())
}

/// A running `receive`, with its stdout lines.
pub struct Receiver {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

/// Starts `receive` on `home` into `dir`, waiting for its first JSON line.
pub async fn start_receiver(home: &Path, dir: &Path, once: bool) -> Receiver {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hf-cli"));
    command
        .arg("--json")
        .arg("--home")
        .arg(home)
        .arg("receive")
        .arg("--dir")
        .arg(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if once {
        command.arg("--once");
    }
    let mut child = command.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = timeout(Duration::from_secs(20), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(first["receiving"], true, "{first}");
    receiver_addr(home, child.id());
    Receiver { child, lines }
}

/// The longest `receive` may go without a word: it takes in all that is pushed meanwhile.
const SPEAKS: Duration = Duration::from_secs(30);

impl Receiver {
    /// The next JSON line `receive` prints.
    pub async fn next_json(&mut self) -> Value {
        let line = timeout(SPEAKS, self.lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// Whether the process is still running.
    pub fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// Kills it and waits until it has ended.
    pub async fn kill(mut self) {
        let _ = self.child.kill().await;
    }

    /// Waits for `receive` to end: whether it succeeded and its last JSON line.
    pub async fn finish(mut self) -> (bool, Value) {
        let mut last = Value::Null;
        while let Ok(Ok(Some(line))) = timeout(SPEAKS, self.lines.next_line()).await {
            last = serde_json::from_str(&line).unwrap_or(Value::Null);
        }
        let status = timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
        (status.success(), last)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// Sends `src` from `a` to `b` over the direct path.
pub async fn send_direct(a: &Path, src: &Path) {
    let sent = ok_json(
        a,
        &[
            "send",
            src.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "direct",
        ],
    )
    .await;
    assert_eq!(sent["path"], "direct", "{sent}");
    assert_eq!(sent["confirmed"], true, "{sent}");
}
