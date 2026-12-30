//! The guardian and the target the tests play by hand, and what they look at.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hf_core::api::{Core, FileSource};
use hf_core::control::{self, Reply};
use hf_core::peer;
use hf_core::pipe::{self, Receiver};
use hf_core::state::{self, Device, FileStore, State};
use hf_core::vault::FileVault;
use hf_crypto::envelope::open_hold;
use hf_crypto::kdf::hash;
use hf_crypto::keys::Signer;
use hf_delivery::SendState;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::holder::{HoldHead, HoldInstructions, ObjectZero};
use hf_proto::identity::card::SignedCard;

use super::common::trio::Trio;
use super::common::{CHILD, fake_receiver, run_child, until};

/// Two chunks.
pub const BIG: usize = 20 * 1024 * 1024;

/// Whether this is the process that runs the test `name`: the queue's timer is set for a whole one.
pub fn in_child(name: &str) -> bool {
    in_child_with(name, &[])
}

/// [`in_child`], with `more` in the environment of that process.
pub fn in_child_with(name: &str, more: &[(&str, &str)]) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        let mut envs = vec![
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_STALL_SECS", "15"),
        ];
        envs.extend_from_slice(more);
        run_child(name, &envs);
    }
    child
}

pub fn home(t: &Trio, name: &str) -> PathBuf {
    t.homes.path().join(name)
}

pub fn store(t: &Trio, name: &str) -> FileStore {
    let home = home(t, name);
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home, vault)
}

pub fn paired<'a>(state: &'a State, name: &str) -> &'a Device {
    state.devices.iter().find(|d| d.name == name).unwrap()
}

pub fn card(device: &Device) -> SignedCard {
    SignedCard::decode(&hex::decode(&device.card).unwrap()).unwrap()
}

pub fn identity(state: &State) -> PublicKey {
    state::identity_key(state).unwrap().public()
}

pub fn tid(id: &str) -> Id16 {
    hex::decode(id).unwrap().try_into().unwrap()
}

pub async fn eventually(done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_mins(1), reached).await;
    assert!(reached.is_ok(), "did not happen");
}

/// Waits until `a` would hand a send for `c` to `b`.
pub async fn b_is_offered(a: &Core) {
    let asked = async {
        while a.forecast("c", 1).await.unwrap().phrases[0].key != "plan.held_by_guardian" {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(30), asked).await;
    asked.expect("a guardian within 30 s");
}

/// Sends a file of `len` bytes to `c`: the send's id. The file is named `name`.
pub async fn send(t: &Trio, name: &str, len: usize) -> String {
    send_bytes(t, name, vec![7; len]).await
}

/// [`send`] with these bytes.
pub async fn send_bytes(t: &Trio, name: &str, bytes: Vec<u8>) -> String {
    let path = t.homes.path().join(name);
    fs::write(&path, bytes).unwrap();
    let files = vec![FileSource::Path(path)];
    t.a.send_files("c", files).await.unwrap()
}

pub async fn held_by_b(a: &Core, id: &str) {
    until(a, id, |s| *s == SendState::HeldBy("b".into())).await;
}

pub fn arrived(homes: &Path, name: &str, len: usize) -> bool {
    let file = homes.join("c/inbox").join(name);
    fs::read(file).is_ok_and(|got| got == vec![7; len])
}

pub fn hold(t: &Trio, id: &str) -> PathBuf {
    home(t, "b").join("held").join(id)
}

pub fn record(dir: &Path) -> serde_json::Value {
    let text = fs::read(dir.join("record.json")).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

pub fn objects(dir: &Path) -> usize {
    record(dir)["objects"].as_array().map_or(0, Vec::len)
}

/// A device that only does with its mailbox what the test says.
pub struct Fake {
    pub state: State,
    pub inbox: Receiver,
}

impl Fake {
    pub async fn new(t: &Trio, name: &str) -> Self {
        let (state, inbox) = fake_receiver(&home(t, name)).await;
        Fake { state, inbox }
    }

    /// The next object; one its sender stopped sending is passed over.
    pub async fn next(&mut self) -> (Id16, u64, Vec<u8>) {
        let mut bytes = Vec::new();
        let next = async {
            loop {
                if let Ok((tid, n)) = self.inbox.next(&mut bytes).await {
                    return (tid, n);
                }
            }
        };
        // The queue waits twice as long each time nothing changed.
        let next = tokio::time::timeout(Duration::from_mins(3), next).await;
        let (tid, n) = next.expect("an object within 3 minutes");
        (tid, n, bytes)
    }

    /// The hold offered next.
    pub async fn hold(&mut self) -> HoldHead {
        loop {
            let (_, n, bytes) = self.next().await;
            if n == 0
                && let Ok(ObjectZero::Hold(hold)) = ObjectZero::decode(&bytes)
            {
                return hold;
            }
        }
    }

    /// Takes the chunk `wanted` of `id`, which must come next.
    pub async fn chunk(&mut self, id: &str, wanted: u64) {
        loop {
            let (transfer, n, _) = self.next().await;
            if transfer == tid(id) {
                assert_eq!(n, wanted, "it started again");
                return;
            }
        }
    }

    pub async fn put(&self, to: &str, tid: Id16, n: u64, bytes: &[u8]) {
        let to = paired(&self.state, to);
        let identity = hex::decode(&to.identity).unwrap().try_into().unwrap();
        let token = state::token(&to.token).unwrap();
        let to = pipe::target(&self.state, &identity, token).unwrap();
        // Refused until the other side is connected.
        for _ in 0..100 {
            let body = std::io::Cursor::new(bytes.to_vec());
            let length = bytes.len() as u64;
            let outbox = self.inbox.outbox();
            let put = outbox.send_object(&to.mailbox, &tid, n, &to.token, length, body);
            if put.await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("it takes nothing");
    }

    pub async fn control(&self, to: &str, reply: &Reply) {
        let now = state::now();
        let peer = peer::find(&self.state, to, now).unwrap();
        let (envelope, head) = control::seal(&self.state, &peer, reply, now).unwrap();
        self.put(to, envelope, 0, &head).await;
    }

    /// Tells `a` that all of `hold` is kept.
    pub async fn keep(&self, hold: &HoldHead) {
        let kept = Reply::Ack {
            transfer: hold.head.header.transfer_id,
            manifest_hash: hash(&hold.head.encode()),
        };
        self.control("a", &kept).await;
    }

    pub fn open(&self, hold: &HoldHead, own: &Id16) -> Result<HoldInstructions, hf_proto::Error> {
        let ring = state::prekey_ring(&self.state).unwrap();
        open_hold(&hold.instructions, &ring, own, state::now())
    }
}
