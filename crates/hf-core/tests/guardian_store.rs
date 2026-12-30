//! A guardian accepts, stores and declines holds. `a` guards, `b` sends, `c` is the target.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "guardian_store/confirmed.rs"]
mod confirmed;
#[path = "guardian_store/dropped.rs"]
mod dropped;
#[path = "guardian_store/persons.rs"]
mod persons;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::trio::{Trio, trio};
use common::{fake_receiver, options};
use hf_core::api::{Core, Settings};
use hf_core::control::{self, Reply};
use hf_core::pipe::{self, Receiver};
use hf_core::state::{self, Device, State};
use hf_core::vault::{FileVault, KeyVault};
use hf_crypto::envelope::seal_hold;
use hf_crypto::keys::Signer;
use hf_proto::common::{Ext, Id16};
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::holder::{HoldHead, HoldInstructions};
use hf_proto::identity::card::SignedCard;

const CHUNK: &[u8] = &[7; 1000];
const DAY: u64 = 24 * 3600;

/// `b` as a device that puts raw objects in `a`'s mailbox and reads what comes back.
struct Sender {
    state: State,
    inbox: Receiver,
    a: Device,
}

fn paired<'a>(state: &'a State, name: &str) -> &'a Device {
    state.devices.iter().find(|d| d.name == name).unwrap()
}

fn card(device: &Device) -> SignedCard {
    SignedCard::decode(&hex::decode(&device.card).unwrap()).unwrap()
}

impl Sender {
    async fn new(t: &Trio) -> Self {
        let (state, inbox) = fake_receiver(&t.homes.path().join("b")).await;
        let a = paired(&state, "a").clone();
        Sender { state, inbox, a }
    }

    async fn put(&self, tid: Id16, n: u64, bytes: &[u8]) {
        let token = state::token(&self.a.token).unwrap();
        let identity = hex::decode(&self.a.identity).unwrap().try_into().unwrap();
        let to = pipe::target(&self.state, &identity, token).unwrap();
        let length = bytes.len() as u64;
        // Refused until `a` is connected again.
        for _ in 0..100 {
            let body = std::io::Cursor::new(bytes.to_vec());
            let outbox = self.inbox.outbox();
            let put = outbox.send_object(&to.mailbox, &tid, n, &to.token, length, body);
            if put.await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("`a` takes nothing");
    }

    /// Instructions for `a` to hold two chunks of `tid` for `c`.
    fn instructions(&self, tid: Id16) -> HoldInstructions {
        let key = state::identity_key(&self.state).unwrap();
        let target = paired(&self.state, "c");
        HoldInstructions {
            transfer_id: tid,
            sender: key.public(),
            target: card(target),
            send_token: state::token(&target.token).unwrap(),
            hold_until: state::now() + DAY,
            objects: 3,
            total_bytes: head(tid).encode().len() as u64 + 2 * CHUNK.len() as u64,
            holder: hf_crypto::ids::device_id(
                &hex::decode(&self.a.identity).unwrap().try_into().unwrap(),
            ),
            ..HoldInstructions::default()
        }
    }

    async fn offer(&self, instructions: &HoldInstructions) {
        let tid = instructions.transfer_id;
        let key = state::identity_key(&self.state).unwrap();
        let sealed = seal_hold(instructions, &key, &card(&self.a).unverified().prekey).unwrap();
        self.offer_sealed(tid, sealed).await;
    }

    async fn offer_sealed(&self, tid: Id16, instructions: Vec<u8>) {
        let hold = HoldHead {
            instructions,
            head: head(tid),
            ext: Ext::default(),
        };
        self.put(tid, 0, &hold.encode()).await;
    }

    /// The next `decline` that comes back: its transfer and reason.
    async fn declined(&mut self) -> (Id16, u64) {
        loop {
            let mut bytes = Vec::new();
            let next = self.inbox.next(&mut bytes);
            tokio::time::timeout(Duration::from_secs(30), next)
                .await
                .expect("an answer")
                .unwrap();
            match control::open(&self.state, &bytes, state::now()).unwrap().1 {
                Reply::Decline { transfer, reason } => return (transfer, reason),
                // The guardian's new card, sooner than the answer when no direct path is tried first.
                Reply::Card(_) => {}
                other => panic!("{other:?}"),
            }
        }
    }
}

fn head(tid: Id16) -> Head {
    Head {
        header: EnvelopeHeader {
            transfer_id: tid,
            padded_size: 2 << 24,
            chunk_count: 2,
            ..EnvelopeHeader::default()
        },
        manifest: vec![1; 100],
        ext: Ext::default(),
    }
}

fn held(t: &Trio, tid: Id16) -> PathBuf {
    t.homes.path().join("a/held").join(hex::encode(tid))
}

async fn until(done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(30), reached).await;
    assert!(reached.is_ok(), "did not happen");
}

/// The record says so last, after the instructions and the head are written.
async fn stored(t: &Trio, tid: Id16) {
    let record = held(t, tid).join("record.json");
    until(|| fs::read_to_string(&record).is_ok_and(|r| r.contains("\"state\":\"sending\""))).await;
}

fn len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |m| m.len())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_from_an_own_device_for_an_own_device_is_stored() {
    let t = trio().await;
    t.a.start().await;
    let b = Sender::new(&t).await;
    let tid = [1; 16];
    b.offer(&b.instructions(tid)).await;
    stored(&t, tid).await;
    assert_eq!(
        fs::read(held(&t, tid).join("head")).unwrap(),
        head(tid).encode()
    );
    let spool = held(&t, tid).join("spool");
    b.put(tid, 1, CHUNK).await;
    until(|| len(&spool) == 1000).await;
    // Not new, out of range: neither is added, and neither is a fault.
    b.put(tid, 1, CHUNK).await;
    b.put(tid, 3, CHUNK).await;
    b.put(tid, 2, CHUNK).await;
    // The record is written after the spool.
    let record = held(&t, tid).join("record.json");
    until(|| fs::read_to_string(&record).is_ok_and(|r| r.contains("[2,1000,"))).await;
    assert_eq!(len(&spool), 2000);
    let record = fs::read_to_string(record).unwrap();
    assert!(record.contains("[[1,0,1000],[2,1000,1000]]"), "{record}");
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_that_cannot_be_opened_is_dropped() {
    let t = trio().await;
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    b.offer_sealed([1; 16], vec![9; 500]).await;
    let mut refused = b.instructions([2; 16]);
    refused.objects = 4;
    b.offer(&refused).await;
    // The only answer is the second one's.
    assert_eq!(b.declined().await, ([2; 16], 2));
    assert!(!held(&t, [1; 16]).exists());
    assert!(!held(&t, [2; 16]).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_for_a_device_not_paired_here_is_declined() {
    let t = trio().await;
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    let key = hf_crypto::keys::IdentityKey::generate().unwrap();
    let mut stranger = b.instructions([1; 16]);
    let mut target = stranger.target.unverified().clone();
    target.identity = key.public();
    target.prekey = key.sign({
        let mut prekey = target.prekey.unverified().clone();
        prekey.identity = key.public();
        prekey
    });
    stranger.target = key.sign(target);
    b.offer(&stranger).await;
    assert_eq!(b.declined().await, ([1; 16], 2));
    // Nor for the signer itself.
    let mut own = b.instructions([2; 16]);
    own.target = card(paired(&loaded(&t, "a"), "b"));
    b.offer(&own).await;
    assert_eq!(b.declined().await, ([2; 16], 2));
    assert!(!held(&t, [1; 16]).exists() && !held(&t, [2; 16]).exists());
    t.a.stop().await;
}

fn loaded(t: &Trio, name: &str) -> State {
    use hf_core::state::{FileStore, Store};
    let home = t.homes.path().join(name);
    let vault = Arc::new(hf_core::vault::FileVault::new(home.join("master.key")));
    FileStore::new(home, vault).load().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_over_the_limit_is_declined() {
    let t = trio().await;
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    // 11 GiB in 1400 chunks: a size the chunks allow, over the 10 GiB of holds.
    let mut big = b.instructions([1; 16]);
    big.objects = 1401;
    big.total_bytes = 11 << 30;
    let mut head = head([1; 16]);
    head.header.chunk_count = 1400;
    head.header.padded_size = 1400 << 24;
    let key = state::identity_key(&b.state).unwrap();
    let hold = HoldHead {
        instructions: seal_hold(&big, &key, &card(&b.a).unverified().prekey).unwrap(),
        head,
        ext: Ext::default(),
    };
    b.put([1; 16], 0, &hold.encode()).await;
    assert_eq!(b.declined().await, ([1; 16], 3));
    // Longer than a week.
    let mut long = b.instructions([2; 16]);
    long.hold_until = state::now() + 8 * DAY;
    b.offer(&long).await;
    assert_eq!(b.declined().await, ([2; 16], 2));
    assert!(!held(&t, [1; 16]).exists() && !held(&t, [2; 16]).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_hold_is_deleted() {
    let t = trio().await;
    t.a.start().await;
    // The hold's 4 s count from here: iroh took 5 s to bind on the Windows PC, before the relay opened.
    until(|| t.a.diagnostics().relay_connected).await;
    let b = Sender::new(&t).await;
    let mut short = b.instructions([1; 16]);
    short.hold_until = state::now() + 4;
    b.offer(&short).await;
    b.offer(&b.instructions([2; 16])).await;
    stored(&t, [1; 16]).await;
    stored(&t, [2; 16]).await;
    t.a.stop().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    t.a.start().await;
    until(|| !held(&t, [1; 16]).exists()).await;
    assert!(held(&t, [2; 16]).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_setting_off_every_hold_is_declined() {
    let t = trio().await;
    let off = Settings {
        guardian: false,
        ..t.a.settings()
    };
    t.a.set_settings(off).await.unwrap();
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    b.offer(&b.instructions([1; 16])).await;
    assert_eq!(b.declined().await, ([1; 16], 2));
    assert!(!held(&t, [1; 16]).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_instructions_on_disk_are_sealed() {
    let t = trio().await;
    t.a.start().await;
    let b = Sender::new(&t).await;
    let instructions = b.instructions([1; 16]);
    b.offer(&instructions).await;
    stored(&t, [1; 16]).await;
    let token = instructions.send_token;
    for entry in fs::read_dir(held(&t, [1; 16])).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(token.len()).any(|w| w == token));
    }
    assert!(len(&held(&t, [1; 16]).join("instructions.sealed")) > 0);
    t.a.stop().await;
}

/// A vault that can stop answering.
struct Switch(FileVault, AtomicBool);

impl KeyVault for Switch {
    fn master_key(&self) -> Result<[u8; 32], hf_core::Error> {
        if self.1.load(Ordering::SeqCst) {
            return Err(hf_core::Error::Usage("the keyring is locked".into()));
        }
        self.0.master_key()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_that_does_not_open_is_not_overwritten() {
    let t = trio().await;
    let home = t.homes.path().join("a");
    let Trio {
        a,
        b,
        c,
        homes,
        server,
        a_steps,
    } = t;
    drop(a);
    let file = FileVault::new(home.join("master.key"));
    let vault = Arc::new(Switch(file, AtomicBool::new(false)));
    let (mut options, _steps) = options(&home);
    options.vault = vault.clone();
    let a = Core::open(options).unwrap();
    let t = Trio {
        a,
        b,
        c,
        homes,
        a_steps,
        server,
    };
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    let mut instructions = b.instructions([1; 16]);
    b.offer(&instructions).await;
    stored(&t, [1; 16]).await;
    b.put([1; 16], 1, CHUNK).await;
    let spool = held(&t, [1; 16]).join("spool");
    until(|| len(&spool) == 1000).await;
    let sealed = fs::read(held(&t, [1; 16]).join("instructions.sealed")).unwrap();
    vault.1.store(true, Ordering::SeqCst);
    instructions.hold_until += 1;
    b.offer(&instructions).await;
    // The answer to a later one shows it was read.
    let mut refused = b.instructions([2; 16]);
    refused.objects = 4;
    b.offer(&refused).await;
    assert_eq!(b.declined().await, ([2; 16], 2));
    let kept = fs::read(held(&t, [1; 16]).join("instructions.sealed")).unwrap();
    assert_eq!(kept, sealed);
    assert_eq!(len(&spool), 1000);
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_is_not_listed() {
    let t = trio().await;
    t.a.start().await;
    let b = Sender::new(&t).await;
    b.offer(&b.instructions([1; 16])).await;
    stored(&t, [1; 16]).await;
    b.put([1; 16], 1, CHUNK).await;
    b.put([1; 16], 2, CHUNK).await;
    until(|| len(&held(&t, [1; 16]).join("spool")) == 2000).await;
    assert!(t.a.transfers().is_empty());
    assert!(t.c.transfers().is_empty() && t.b.transfers().is_empty());
    t.a.stop().await;
}
