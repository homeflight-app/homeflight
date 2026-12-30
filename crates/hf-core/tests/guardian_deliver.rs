//! A guardian delivers what it holds and deletes it. `a` guards, `b` sent, `c` is the target.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "guardian_deliver/gone.rs"]
mod gone;
#[path = "guardian_deliver/soon.rs"]
mod soon;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::trio::{Trio, trio};
use common::{CHILD, device, fake_receiver, join_by_code, options, run_child};
use hf_core::api::{Core, FileSource};
use hf_core::control::{self, Reply};
use hf_core::peer;
use hf_core::pipe::{self, Receiver};
use hf_core::state::{self, Device, State};
use hf_crypto::envelope::seal_hold;
use hf_crypto::keys::Signer;
use hf_proto::common::{Ext, Id16};
use hf_proto::envelope::header::Head;
use hf_proto::holder::{HoldHead, HoldInstructions};
use hf_proto::identity::card::SignedCard;

const DAY: u64 = 24 * 3600;
const FILE: &str = "held.txt";
/// Set in the second process of the 24 hours test: the home of the guardian.
const LATER: &str = "HF_TEST_HELD_LATER";

/// Whether this is the process that runs the test `name`: the queue's timer is set for a whole one.
fn in_child(name: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        run_child(name, &[(CHILD, "1"), ("HF_TEST_QUEUE_SECS", "1")]);
    }
    child
}

fn home(t: &Trio, name: &str) -> PathBuf {
    t.homes.path().join(name)
}

async fn until(done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_mins(2), reached).await;
    assert!(reached.is_ok(), "did not happen");
}

fn paired<'a>(state: &'a State, name: &str) -> &'a Device {
    state.devices.iter().find(|d| d.name == name).unwrap()
}

fn card(device: &Device) -> SignedCard {
    SignedCard::decode(&hex::decode(&device.card).unwrap()).unwrap()
}

/// A transfer from `b` for `c`, as `b` sealed it: its id, head and chunks.
struct Sealed {
    tid: Id16,
    head: Vec<u8>,
    chunks: Vec<Vec<u8>>,
}

fn spool_record(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join("record.json")).ok()
}

/// What `b` left in its outgoing folder for `c`, which is off.
async fn sealed(t: &Trio) -> Sealed {
    let path = t.homes.path().join(FILE);
    fs::write(&path, FILE).unwrap();
    let files = vec![FileSource::Path(path)];
    t.b.start().await;
    let id = t.b.send_files("c", files).await.unwrap();
    let dir = home(t, "b").join("outgoing").join(&id);
    until(|| spool_record(&dir).is_some_and(|r| r.contains("\"state\":\"sending\""))).await;
    t.b.stop().await;
    let record: serde_json::Value = serde_json::from_str(&spool_record(&dir).unwrap()).unwrap();
    let spool = fs::read(dir.join("spool")).unwrap();
    let chunks = record["objects"].as_array().unwrap().iter().map(|object| {
        let at = |i: usize| usize::try_from(object[i].as_u64().unwrap()).unwrap();
        spool[at(1)..at(1) + at(2)].to_vec()
    });
    Sealed {
        tid: hex::decode(&id).unwrap().try_into().unwrap(),
        head: fs::read(dir.join("head")).unwrap(),
        chunks: chunks.collect(),
    }
}

/// A device that puts raw objects in another's mailbox.
struct Raw {
    state: State,
    inbox: Receiver,
}

impl Raw {
    async fn new(t: &Trio, name: &str) -> Self {
        let (state, inbox) = fake_receiver(&home(t, name)).await;
        Raw { state, inbox }
    }

    async fn put(&self, tid: Id16, n: u64, bytes: &[u8]) {
        let a = paired(&self.state, "a");
        let identity = hex::decode(&a.identity).unwrap().try_into().unwrap();
        let token = state::token(&a.token).unwrap();
        let to = pipe::target(&self.state, &identity, token).unwrap();
        // Refused until `a` is connected again.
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
        panic!("`a` takes nothing");
    }

    async fn control(&self, reply: &Reply) {
        let now = state::now();
        let a = peer::find(&self.state, "a", now).unwrap();
        let (envelope, head) = control::seal(&self.state, &a, reply, now).unwrap();
        self.put(envelope, 0, &head).await;
    }

    async fn ack(&self, transfer: Id16) {
        let manifest_hash = [0; 32];
        self.control(&Reply::Ack {
            transfer,
            manifest_hash,
        })
        .await;
    }

    /// Hands `a` the whole of `sealed` to hold for `c` until `lasts` seconds from now.
    async fn hand_over(&self, sealed: &Sealed, lasts: u64) {
        let key = state::identity_key(&self.state).unwrap();
        let target = paired(&self.state, "c");
        let guardian = card(paired(&self.state, "a"));
        let bytes = sealed.chunks.iter().map(Vec::len).sum::<usize>() + sealed.head.len();
        let instructions = HoldInstructions {
            transfer_id: sealed.tid,
            sender: key.public(),
            target: card(target),
            send_token: state::token(&target.token).unwrap(),
            hold_until: state::now() + lasts,
            objects: 1 + sealed.chunks.len() as u64,
            total_bytes: bytes as u64,
            holder: hf_crypto::ids::device_id(&guardian.unverified().identity),
            ..HoldInstructions::default()
        };
        let prekey = &guardian.unverified().prekey;
        let hold = HoldHead {
            instructions: seal_hold(&instructions, &key, prekey).unwrap(),
            head: Head::receive(&sealed.head).unwrap(),
            ext: Ext::default(),
        };
        self.put(sealed.tid, 0, &hold.encode()).await;
        for (n, chunk) in (1..).zip(&sealed.chunks) {
            self.put(sealed.tid, n, chunk).await;
        }
    }
}

fn held(t: &Trio, tid: Id16) -> PathBuf {
    home(t, "a").join("held").join(hex::encode(tid))
}

async fn stored(t: &Trio, sealed: &Sealed) {
    let dir = held(t, sealed.tid);
    let last = format!("[{},", sealed.chunks.len());
    until(|| spool_record(&dir).is_some_and(|r| r.contains(&last))).await;
}

/// Starts `c` and waits until the held file is in its inbox.
async fn received_by_c(t: &Trio) {
    t.c.start().await;
    let file = home(t, "c").join("inbox").join(FILE);
    until(|| fs::read(&file).is_ok_and(|bytes| bytes == FILE.as_bytes())).await;
}

/// Takes every object of `sealed` as `c`, in order, past the card `a` greets it with, and says nothing.
async fn taken(c: &mut Raw, sealed: &Sealed) -> Vec<Vec<u8>> {
    let mut got = Vec::new();
    while got.len() < 1 + sealed.chunks.len() {
        let mut bytes = Vec::new();
        let next = c.inbox.next(&mut bytes);
        let next = tokio::time::timeout(Duration::from_mins(1), next).await;
        let (tid, n) = next.expect("an object").unwrap();
        let said = control::open(&c.state, &bytes, state::now());
        if matches!(said, Ok((_, Reply::Card(_)))) {
            continue;
        }
        assert_eq!((tid, n), (sealed.tid, got.len() as u64));
        got.push(bytes);
    }
    got
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_is_delivered_when_the_target_starts() {
    if !in_child("a_hold_is_delivered_when_the_target_starts") {
        return;
    }
    let t = trio().await;
    let sealed = sealed(&t).await;
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&sealed, DAY).await;
    stored(&t, &sealed).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(held(&t, sealed.tid).exists(), "lost while `c` was off");
    received_by_c(&t).await;
    // `c` tells its guardians too.
    until(|| !held(&t, sealed.tid).exists()).await;
    t.a.stop().await;
    t.c.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hold_is_deleted_on_the_targets_ack() {
    if !in_child("the_hold_is_deleted_on_the_targets_ack") {
        return;
    }
    let t = trio().await;
    let sealed = sealed(&t).await;
    let mut c = Raw::new(&t, "c").await;
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&sealed, DAY).await;
    let got = taken(&mut c, &sealed).await;
    // Exactly as `b` sealed them.
    assert_eq!(got[0], sealed.head);
    assert_eq!(got[1..], sealed.chunks[..]);
    assert!(held(&t, sealed.tid).exists());
    c.ack(sealed.tid).await;
    until(|| !held(&t, sealed.tid).exists()).await;
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_from_the_sender_deletes_the_hold() {
    let t = trio().await;
    let sealed = sealed(&t).await;
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&sealed, DAY).await;
    stored(&t, &sealed).await;
    let transfer = sealed.tid;
    b.control(&Reply::Cancel { transfer }).await;
    until(|| !held(&t, transfer).exists()).await;
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ack_from_a_third_device_is_ignored() {
    let mut t = trio().await;
    let url = t.server.url.clone();
    let (d, mut d_steps) = device(&home(&t, "d"), "d", &url).await;
    let (a_id, d_id) = join_by_code(&t.a, &mut t.a_steps, &d).await;
    for (core, id, steps) in [(&t.a, a_id, &mut t.a_steps), (&d, d_id, &mut d_steps)] {
        steps.next().await;
        core.pair_confirm(&id, true);
    }
    t.a_steps.next().await;
    d_steps.next().await;
    drop(d);
    let first = sealed(&t).await;
    let second = Sealed {
        tid: [2; 16],
        head: {
            let mut head = Head::receive(&first.head).unwrap();
            head.header.transfer_id = [2; 16];
            head.encode()
        },
        chunks: first.chunks.clone(),
    };
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&first, DAY).await;
    b.hand_over(&second, DAY).await;
    stored(&t, &second).await;
    let d = Raw::new(&t, "d").await;
    d.ack(first.tid).await;
    let transfer = first.tid;
    d.control(&Reply::Cancel { transfer }).await;
    // Nor may the target cancel it.
    let c = Raw::new(&t, "c").await;
    c.control(&Reply::Cancel { transfer }).await;
    // The signer's `ack`, taken after those, shows they were read.
    b.ack(second.tid).await;
    until(|| !held(&t, second.tid).exists()).await;
    assert!(held(&t, first.tid).exists());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delivered_hold_is_deleted_after_24_hours() {
    if let Some(dir) = std::env::var_os(LATER) {
        let dir = PathBuf::from(dir);
        let a = Core::open(options(&dir).0).unwrap();
        a.start().await;
        until(|| fs::read_dir(dir.join("held")).unwrap().count() == 0).await;
        a.stop().await;
        return;
    }
    if !in_child("a_delivered_hold_is_deleted_after_24_hours") {
        return;
    }
    let t = trio().await;
    let sealed = sealed(&t).await;
    // It never acks: only the time deletes the hold.
    let mut c = Raw::new(&t, "c").await;
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&sealed, 3 * DAY).await;
    taken(&mut c, &sealed).await;
    let dir = held(&t, sealed.tid);
    let all = format!("\"delivered\":{}", 1 + sealed.chunks.len());
    until(|| spool_record(&dir).is_some_and(|r| r.contains(&all))).await;
    t.a.stop().await;
    c.inbox.close().await;
    assert!(dir.exists(), "deleted before its time");
    let a_home = home(&t, "a");
    drop(t.a);
    let later = (DAY + 60).to_string();
    let envs = [
        (LATER, a_home.to_str().unwrap()),
        ("HF_CLI_TEST_NOW_OFFSET", later.as_str()),
    ];
    run_child("a_delivered_hold_is_deleted_after_24_hours", &envs);
    assert!(!dir.exists());
}
