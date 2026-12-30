//! A notification extension downloads a small send while the app is not running.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "guardian_send/fake.rs"]
mod fake;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hf_core::api::{Core, Platform, PushShown, SmallResult, receive_small};
use hf_core::control::{self, Reply};
use hf_core::state::{self, Store};
use hf_core::vault::FileVault;
use hf_core::{card, peer};
use hf_crypto::envelope::{Seal, TagKey, seal_control};
use hf_crypto::keys::Signer;
use hf_proto::common::{Ext, Id16};
use hf_proto::control::WakeNotice;
use hf_proto::identity::card::SignedCard;

use common::people::store;
use common::{CHILD, Relay, options, paired_cores, pipe_only, run_child, send};
use fake::{Fake, tid};

/// Each test runs in a process of its own: no local network, and the memory is its own.
fn in_child(name: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    false
}

/// A real send of `a` taken off the pipe in the place of `b`, whose app is then gone.
struct Sent {
    relay: Relay,
    transfer: Id16,
    objects: Vec<Vec<u8>>,
    /// `a`'s mailbox, played by hand.
    a: Fake,
    /// The notice says that `a` signs it as the guardian of what is its own.
    held: bool,
}

async fn mailbox(home: &Path) -> Fake {
    let (state, inbox) = common::fake_receiver(home).await;
    Fake { state, inbox }
}

async fn sent(content: &[u8]) -> Sent {
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    drop(b);
    let mut silent = mailbox(&relay.homes.path().join("b")).await;
    a.start().await;
    let path = relay.homes.path().join("file");
    fs::write(&path, content).unwrap();
    let id = if content == b"file" {
        send(&relay, &a, "file").await.0
    } else {
        let files = vec![hf_core::api::FileSource::Path(path)];
        a.send_files("b", files).await.unwrap()
    };
    let mut objects = Vec::new();
    while objects.len() < 2 {
        let (transfer, n, bytes) = silent.next().await;
        if transfer == tid(&id) {
            assert_eq!(n, objects.len() as u64);
            objects.push(bytes);
        }
    }
    a.stop().await;
    drop(a);
    silent.inbox.close().await;
    let a = mailbox(&relay.homes.path().join("a")).await;
    Sent {
        transfer: tid(&id),
        relay,
        objects,
        a,
        held: false,
    }
}

impl Sent {
    fn home(&self) -> PathBuf {
        self.relay.homes.path().join("b")
    }

    /// The notice `a` would wake `b` with.
    fn notice(&self, bytes: u64) -> Vec<u8> {
        let now = state::now();
        let peer = peer::find(&self.a.state, "b", now).unwrap();
        let key = state::identity_key(&self.a.state).unwrap();
        let seal = Seal {
            key: &key,
            to: &peer.prekey,
            tag_key: TagKey::Token(peer.token),
            created: now,
            expires: now + 3600,
        };
        let notice = WakeNotice {
            transfer: self.transfer,
            files: 1,
            bytes,
            fetch: 2,
            media_type: None,
            sender: self.held.then_some(key.public()),
            ext: Ext::default(),
        };
        seal_control(&seal, notice.encode()).unwrap().head
    }

    fn extension(&self, bytes: u64, seconds: u32) -> tokio::task::JoinHandle<SmallResult> {
        let home = self.home();
        let vault = Arc::new(FileVault::new(home.join("master.key")));
        let (inbox, payload) = (home.join("inbox"), self.notice(bytes));
        tokio::spawn(receive_small(
            home,
            inbox,
            vault,
            payload,
            seconds,
            24 << 20,
        ))
    }

    async fn put(&self, n: usize) {
        self.a
            .put("b", self.transfer, n as u64, &self.objects[n])
            .await;
    }

    /// The next answer `b` sends to `a`.
    async fn answer(&mut self) -> Reply {
        let (_, _, bytes) = self.a.next().await;
        control::open(&self.a.state, &bytes, state::now())
            .unwrap()
            .1
    }

    /// Opens the app of `b` and waits until it lists the file.
    async fn app_lists(&self) -> Core {
        let (options, mut events) = options(&self.home());
        let core = Core::open(options).unwrap();
        core.start().await;
        let listed = events.transfer().await;
        assert_eq!(listed.id, hex::encode(self.transfer));
        core
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_send_is_stored_within_the_time() {
    if !in_child("a_small_send_is_stored_within_the_time") {
        return;
    }
    let mut sent = sent(b"file").await;
    let started = Instant::now();
    let extension = sent.extension(4, 25);
    sent.put(0).await;
    sent.put(1).await;
    assert!(matches!(sent.answer().await, Reply::Ack { .. }));
    let result = extension.await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(25));
    assert_eq!(result.stored, vec![sent.home().join("inbox/file")]);
    assert_eq!(fs::read(&result.stored[0]).unwrap(), b"file");
    assert_eq!(result.id, Some(hex::encode(sent.transfer)));
    let core = sent.app_lists().await;
    // The note of the download is removed just after the file is listed.
    let small = sent.home().join("small");
    fake::eventually(|| fs::read_dir(&small).unwrap().count() == 0).await;
    core.stop().await;
}

/// What is shown does not wait for a sender that is slow to take the answer.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_nobody_takes_does_not_hold_the_notice() {
    if !in_child("an_answer_nobody_takes_does_not_hold_the_notice") {
        return;
    }
    let sent = sent(b"file").await;
    let started = Instant::now();
    let extension = sent.extension(4, 25);
    sent.put(0).await;
    sent.put(1).await;
    let result = extension.await.unwrap();
    assert_eq!(result.stored, vec![sent.home().join("inbox/file")]);
    // The iPhone saves a photo only within its first 15 s.
    assert!(started.elapsed() < Duration::from_secs(12));
}

/// A guardian does not know what it holds: who sent it, and how many files, is said once they are here.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_guardian_held_is_named_and_counted_once_stored() {
    if !in_child("what_a_guardian_held_is_named_and_counted_once_stored") {
        return;
    }
    let mut sent = sent(b"file").await;
    sent.held = true;
    let PushShown::Notice { from, .. } = sent.extension(9 << 20, 25).await.unwrap().shown else {
        panic!("not a notice");
    };
    assert_eq!(from, "", "announced only");
    let extension = sent.extension(4, 25);
    sent.put(0).await;
    sent.put(1).await;
    assert!(matches!(sent.answer().await, Reply::Ack { .. }));
    let result = extension.await.unwrap();
    assert_eq!(result.stored.len(), 1);
    let PushShown::Notice { from, count, .. } = result.shown else {
        panic!("not a notice");
    };
    assert_eq!((from.as_str(), count), ("a", 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_over_the_budget_is_only_announced() {
    if !in_child("a_send_over_the_budget_is_only_announced") {
        return;
    }
    let sent = sent(b"file").await;
    let started = Instant::now();
    let result = sent.extension((8 << 20) + 1, 25).await.unwrap();
    assert!(matches!(
        result.shown,
        PushShown::Notice { fetch: true, .. }
    ));
    assert!(result.stored.is_empty() && result.id.is_none());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_downloaded_while_the_app_holds_the_home() {
    if !in_child("nothing_is_downloaded_while_the_app_holds_the_home") {
        return;
    }
    let sent = sent(b"file").await;
    let app = Core::open(options(&sent.home()).0).unwrap();
    let connections = sent.relay.server.live_connections();
    let result = sent.extension(4, 25).await.unwrap();
    assert!(matches!(result.shown, PushShown::Notice { .. }));
    assert!(result.stored.is_empty());
    assert_eq!(sent.relay.server.live_connections(), connections);
    drop(app);
}

#[tokio::test(flavor = "multi_thread")]
async fn time_running_out_parks_the_transfer_and_the_app_finishes_it() {
    if !in_child("time_running_out_parks_the_transfer_and_the_app_finishes_it") {
        return;
    }
    let sent = sent(b"file").await;
    let extension = sent.extension(4, 8);
    sent.put(0).await;
    let result = extension.await.unwrap();
    assert!(result.stored.is_empty());
    let parked = sent.home().join("inbox/.homeflight-partial");
    let head = format!("{}.head", hex::encode(sent.transfer));
    assert!(parked.join(head).is_file());

    let core = Core::open(options(&sent.home()).0).unwrap();
    let app = core.clone();
    let receiving = tokio::spawn(async move { app.receive_now(60).await });
    sent.put(1).await;
    assert_eq!(receiving.await.unwrap(), 1);
    assert_eq!(fs::read(sent.home().join("inbox/file")).unwrap(), b"file");
}

/// The budget `b`'s card announces.
fn announced(home: &Path) -> u64 {
    let state = store(home).load().unwrap();
    let card = hex::decode(state.card.unwrap()).unwrap();
    SignedCard::decode(&card).unwrap().unverified().nse_budget
}

#[tokio::test(flavor = "multi_thread")]
async fn the_budget_follows_the_measured_speed() {
    if !in_child("the_budget_follows_the_measured_speed") {
        return;
    }
    let (_a, b, relay) = paired_cores().await;
    drop(b);
    let home = relay.homes.path().join("b");
    // An iPhone whose card is two days old.
    let mut kept = store(&home).load().unwrap();
    kept.platform = Platform::Ios as u64;
    card::replace_card(&mut kept, state::now() - 2 * 24 * 3600).unwrap();
    store(&home).save(&kept).unwrap();
    assert_eq!(announced(&home), 8 << 20);

    fs::create_dir_all(home.join("small")).unwrap();
    let zeros = |n: usize| vec![0u8; n];
    let (transfer, sender, manifest_hash) = (zeros(16), zeros(32), zeros(32));
    let (at, dir) = (state::now(), home.join("inbox"));
    let arrived = serde_json::json!({
        "transfer": transfer, "sender": sender, "manifest_hash": manifest_hash, "at": at,
        "dir": dir, "names": ["big"], "bytes": 4 << 20, "speed": 100_000,
    });
    fs::write(home.join("small/01.json"), arrived.to_string()).unwrap();
    let (mut options, _events) = options(&home);
    options.platform = Platform::Ios;
    let core = Core::open(options).unwrap();
    core.start().await;
    fake::eventually(|| announced(&home) == 2_000_000).await;
    let kept = store(&home).load().unwrap();
    assert_eq!((kept.nse_speed, kept.nse_budget), (100_000, 2_000_000));
    core.stop().await;
}

/// Kibibytes of a field of `/proc/self/status`.
#[cfg(target_os = "linux")]
fn proc_kib(field: &str) -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn peak_memory_stays_under_the_limit() {
    use hf_core::pipe;
    use std::io::Cursor;
    if !in_child("peak_memory_stays_under_the_limit") {
        return;
    }
    let content: Vec<u8> = (0..8 << 20).map(|i: u32| (i % 251) as u8).collect();
    // Over the budget's first value once padded, not in the notice: what counts there is the file.
    let mut sent = sent(&content).await;
    let to = fake::paired(&sent.a.state, "b");
    let identity = hex::decode(&to.identity).unwrap().try_into().unwrap();
    let token = state::token(&to.token).unwrap();
    let to = pipe::target(&sent.a.state, &identity, token).unwrap();
    // Copies made before the measure.
    let copies = sent.objects.clone();

    // The peak is counted from here.
    fs::write("/proc/self/clear_refs", "5").unwrap();
    let base = proc_kib("VmRSS:");
    let extension = sent.extension(content.len() as u64, 27);
    for (n, object) in (0..).zip(copies) {
        let length = object.len() as u64;
        let outbox = sent.a.inbox.outbox();
        // Refused until the extension is connected.
        let mut body = Some(object);
        for _ in 0..100 {
            let presence = outbox.presence(&to.mailbox, &to.token).await;
            if matches!(presence, Ok(Some(_))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let body = Cursor::new(body.take().unwrap());
        outbox
            .send_object(&to.mailbox, &sent.transfer, n, &to.token, length, body)
            .await
            .unwrap();
    }
    assert!(matches!(sent.answer().await, Reply::Ack { .. }));
    let result = extension.await.unwrap();
    let peak = proc_kib("VmHWM:").saturating_sub(base);
    assert_eq!(fs::read(&result.stored[0]).unwrap(), content);
    assert!(peak < 20 * 1024, "{peak} KiB");
}
