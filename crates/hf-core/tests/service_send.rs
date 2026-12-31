//! `Core::send_files`: sends go out over the running service's connections.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{CHILD, Relay, Steps, device, join_by_code, paired_cores, pipe_only, run_child};
#[cfg(feature = "iroh")]
use hf_core::api::RelayConfig;
use hf_core::api::{Core, FileSource, PairingStep};
use hf_transport_relay::ClientError;
use tokio::time::Instant;
#[cfg(not(feature = "iroh"))]
use {
    hf_core::report::Report,
    hf_core::send::{SendRequest, Via},
    hf_core::state::{FileStore, Home, Store},
    hf_core::vault::FileVault,
    hf_proto::identity::card::SignedCard,
    std::sync::Arc,
};

const BIG: usize = 20 * 1024 * 1024;

/// Writes `len` bytes to `name` and sends it from `from` to the device called `to`.
async fn send(relay: &Relay, from: &Core, to: &str, name: &str, len: usize) {
    let path = relay.homes.path().join(name);
    std::fs::write(&path, vec![7u8; len]).unwrap();
    from.send_files(to, vec![FileSource::Path(path)])
        .await
        .unwrap();
}

/// Waits until the spool of `home` is empty: every send from it was confirmed.
async fn all_confirmed(relay: &Relay, home: &str) {
    let spool = relay.homes.path().join(home).join("outgoing");
    let empty = async {
        while std::fs::read_dir(&spool).unwrap().next().is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let done = tokio::time::timeout(Duration::from_mins(1), empty).await;
    done.expect("confirmed within 60 s");
}

async fn pair(a: &Core, a_steps: &mut Steps, b: &Core, b_steps: &mut Steps) {
    let (a_id, b_id) = join_by_code(a, a_steps, b).await;
    for (core, id, steps) in [(a, a_id, &mut *a_steps), (b, b_id, &mut *b_steps)] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(&id, true);
    }
    for steps in [a_steps, b_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_cores_send_to_each_other_at_once() {
    if std::env::var_os(CHILD).is_none() {
        let name = "two_cores_send_to_each_other_at_once";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    a.start().await;
    b.start().await;
    tokio::join!(
        send(&relay, &a, "b", "from-a", BIG),
        send(&relay, &b, "a", "from-b", BIG),
    );
    all_confirmed(&relay, "a").await;
    all_confirmed(&relay, "b").await;
    for (home, name) in [("a", "from-b"), ("b", "from-a")] {
        let file = relay.homes.path().join(home).join("inbox").join(name);
        assert_eq!(std::fs::metadata(file).unwrap().len(), BIG as u64);
    }
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn send_files_with_many_files() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let names: Vec<String> = (0..12).map(|i| format!("photo-{i}")).collect();
    let files = names.iter().map(|name| {
        let path = relay.homes.path().join(name);
        std::fs::write(&path, name).unwrap();
        FileSource::Path(path)
    });
    a.send_files("b", files.collect()).await.unwrap();
    all_confirmed(&relay, "a").await;
    for name in &names {
        let file = relay.homes.path().join("b/inbox").join(name);
        assert_eq!(std::fs::read_to_string(file).unwrap(), *name);
    }
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_and_a_receive_share_one_live_connection() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    // Counted while the sends start too: one may end before both calls return.
    let spool = relay.homes.path().join("a/outgoing");
    let mut most = 0;
    let sends = async {
        send(&relay, &a, "b", "from-a", BIG).await;
        send(&relay, &b, "a", "from-b", BIG).await;
    };
    tokio::pin!(sends);
    let mut sent = false;
    while !sent || std::fs::read_dir(&spool).unwrap().next().is_some() {
        most = most.max(relay.server.live_connections());
        tokio::select! {
            () = &mut sends, if !sent => sent = true,
            () = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
    }
    all_confirmed(&relay, "b").await;
    assert_eq!(most, 2, "one for each of the two homes");
    a.stop().await;
    b.stop().await;
}

#[cfg(feature = "iroh")]
#[tokio::test(flavor = "multi_thread")]
async fn a_third_send_waits_for_a_slot() {
    let (a, b, mut relay) = paired_cores().await;
    let (c, mut c_steps) = device(&relay.homes.path().join("c"), "c", &relay.server.url).await;
    // It would refuse to hold what goes to `b`, unknown to it, and `a` would let its turn go sooner.
    let mut settings = c.settings();
    settings.guardian = false;
    c.set_settings(settings).await.unwrap();
    pair(&a, &mut relay.a_events, &c, &mut c_steps).await;
    a.start().await;
    c.start().await;
    // `b` is not there: its two sends hold both turns for the 10 s it is dialled, counted from before the first.
    let held = Instant::now() + Duration::from_secs(8);
    send(&relay, &a, "b", "one", 5).await;
    send(&relay, &a, "b", "two", 5).await;
    send(&relay, &a, "c", "three", 5).await;
    let early = tokio::time::timeout_at(held, c_steps.transfer()).await.ok();
    let left = held.saturating_duration_since(Instant::now());
    assert!(early.is_none() || left.is_zero(), "{left:?} early");
    b.start().await;
    let third = match early {
        Some(third) => third,
        None => c_steps.transfer().await,
    };
    assert_eq!(third.names, ["three"]);
    all_confirmed(&relay, "a").await;
    a.stop().await;
    b.stop().await;
    c.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_core_sees_a_new_pairing() {
    let (a, _b, mut relay) = paired_cores().await;
    let url = relay.server.url.clone();
    let (c, mut c_steps) = device(&relay.homes.path().join("c"), "c", &url).await;
    a.start().await;
    c.start().await;
    pair(&a, &mut relay.a_events, &c, &mut c_steps).await;
    send(&relay, &c, "a", "from-c", 5).await;
    assert_eq!(relay.a_events.transfer().await.names, ["from-c"]);
    send(&relay, &a, "c", "from-a", 5).await;
    assert_eq!(c_steps.transfer().await.names, ["from-a"]);
    a.stop().await;
    c.stop().await;
}

// The peers learn each other's new mailbox by the direct path: the old relay is gone.
#[cfg(feature = "iroh")]
#[tokio::test(flavor = "multi_thread")]
async fn a_started_core_moves_to_a_new_relay() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    while relay.server.live_connections() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut other = common::Restartable::start();
    for core in [&a, &b] {
        let config = RelayConfig {
            url: other.url.clone(),
            dev: true,
            pin_cert: None,
            iroh_relay: None,
            iroh_pin_cert: None,
        };
        core.set_relay(config).await.unwrap();
    }
    relay.server.stop();
    send(&relay, &b, "a", "moved", 5).await;
    assert_eq!(relay.a_events.transfer().await.names, ["moved"]);
    // The file may arrive by the direct path before both have joined the new relay.
    let joined = async {
        while other.live_connections() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), joined)
        .await
        .expect("both join the new relay");
    other.stop();
    a.stop().await;
    b.stop().await;
}

/// Waits until `receiver` has taken object `n` of the send `id`.
async fn taken(receiver: &mut hf_core::pipe::Receiver, id: &str, n: u64) {
    let mut bytes = Vec::new();
    loop {
        let (transfer, object) = receiver.next(&mut bytes).await.unwrap();
        if object == n && hex::encode(transfer) == id {
            return;
        }
    }
}

// A receiver drops its connections when it takes a new card, as both do after a move of relay.
#[tokio::test(flavor = "multi_thread")]
async fn a_push_cut_by_a_reconnecting_receiver_is_tried_again_at_once() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_push_cut_by_a_reconnecting_receiver_is_tried_again_at_once";
        // The queue's own next look is far off.
        let envs = [(CHILD, "1"), ("HF_TEST_NO_LAN", "1")];
        return run_child(name, &[envs[0], envs[1], ("HF_TEST_QUEUE_SECS", "600")]);
    }
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    let home = relay.homes.path().join("a");
    let (_, mut before) = common::fake_receiver(&home).await;
    b.start().await;
    let path = relay.homes.path().join("cut");
    std::fs::write(&path, vec![7u8; BIG]).unwrap();
    let files = vec![FileSource::Path(path)];
    let id = b.send_files("a", files).await.unwrap();
    taken(&mut before, &id, 0).await;
    // It leaves in the middle of the next object, which is more than the relay and the sockets hold: the
    // sender cannot have got rid of it.
    let transfer = hex::decode(&id).unwrap().try_into().unwrap();
    let (mut nowhere, end) = tokio::io::duplex(1);
    drop(end);
    let half = before.outbox();
    let half = half.recv_object(&transfer, 1, None, &mut nowhere).await;
    assert!(matches!(half, Err(ClientError::Object)), "{half:?}");
    before.close().await;
    let (_, mut after) = common::fake_receiver(&home).await;
    tokio::time::timeout(Duration::from_secs(90), taken(&mut after, &id, 0))
        .await
        .expect("pushed again within 90 s");
    b.stop().await;
}

// A receiver that ends after its transport took the objects and before it served them.
#[tokio::test(flavor = "multi_thread")]
async fn objects_lost_after_the_transport_took_them_are_sent_again() {
    if std::env::var_os(CHILD).is_none() {
        let name = "objects_lost_after_the_transport_took_them_are_sent_again";
        let envs = [(CHILD, "1"), ("HF_TEST_NO_LAN", "1")];
        let knobs = [("HF_TEST_QUEUE_SECS", "1"), ("HF_TEST_ACK_SECS", "5")];
        return run_child(name, &[envs[0], envs[1], knobs[0], knobs[1]]);
    }
    let (a, b, mut relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    let home = relay.homes.path().join("a");
    let (_, mut before) = common::fake_receiver(&home).await;
    b.start().await;
    let path = relay.homes.path().join("lost");
    std::fs::write(&path, "lost").unwrap();
    let files = vec![FileSource::Path(path)];
    let id = b.send_files("a", files).await.unwrap();
    taken(&mut before, &id, 0).await;
    taken(&mut before, &id, 1).await;
    // Killed with both taken and neither served; then started on the same home.
    before.close().await;
    a.start().await;
    let arrived = home.join("inbox/lost");
    let there = async {
        while !arrived.exists() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(50), there)
        .await
        .expect("the chunk goes again");
    assert_eq!(std::fs::read_to_string(&arrived).unwrap(), "lost");
    assert_eq!(relay.a_events.transfer().await.names, ["lost"]);
    all_confirmed(&relay, "b").await;
    assert!(relay.a_events.no_transfer(), "told twice");
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pipe_send_counts_as_relay_bytes() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_pipe_send_counts_as_relay_bytes";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    assert!(!a.diagnostics().relay_connected);
    a.start().await;
    b.start().await;
    send(&relay, &a, "b", "from-a", BIG).await;
    all_confirmed(&relay, "a").await;
    for core in [&a, &b] {
        let seen = core.diagnostics();
        assert!(seen.relay_bytes >= BIG as u64, "{seen:?}");
        assert_eq!(seen.direct_bytes, 0, "{seen:?}");
        assert!(seen.relay_connected, "{seen:?}");
        assert_eq!(seen.version, env!("CARGO_PKG_VERSION"));
    }
    a.stop().await;
    b.stop().await;
    assert!(!a.diagnostics().relay_connected);
}

#[cfg(feature = "iroh")]
#[tokio::test(flavor = "multi_thread")]
async fn a_direct_send_counts_as_direct_bytes() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    // A send takes the pipe when the direct path is not open in 2 s: small ones first, until one goes by it.
    let mut n = 0;
    while a.diagnostics().direct_bytes == 0 {
        assert!(n < 60, "no direct path: {:?}", a.diagnostics());
        send(&relay, &a, "b", &format!("small-{n}"), 1).await;
        all_confirmed(&relay, "a").await;
        n += 1;
    }
    send(&relay, &a, "b", "from-a", BIG).await;
    all_confirmed(&relay, "a").await;
    for core in [&a, &b] {
        let seen = core.diagnostics();
        let big = BIG as u64;
        assert!(
            seen.direct_bytes >= big && seen.relay_bytes < big,
            "{seen:?}"
        );
    }
    a.stop().await;
    b.stop().await;
}

#[cfg(not(feature = "iroh"))]
struct Quiet;

#[cfg(not(feature = "iroh"))]
impl Report for Quiet {
    fn say(&self, _line: &str) {}
    fn result(&self, _json: &serde_json::Value, _text: &str) {}
}

/// A build without iroh refuses to send by the direct path, and the pipe still works.
#[cfg(not(feature = "iroh"))]
#[tokio::test(flavor = "multi_thread")]
async fn light_core_refuses_direct() {
    let (_a, _b, relay) = paired_cores().await;
    let dir = relay.homes.path().join("a");
    let vault = Arc::new(FileVault::new(dir.join("master.key")));
    let home = Home {
        store: FileStore::new(dir.clone(), vault),
        dir,
    };
    let path = relay.homes.path().join("note");
    std::fs::write(&path, "note").unwrap();
    let request = SendRequest {
        paths: vec![path],
        to: Some("b".into()),
        folder: None,
        via: Via::Direct,
        resume: None,
        retry_for: 0,
    };
    let refused = hf_core::send::send(&home, &Quiet, request)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("no direct path"), "{refused}");
    // Its card still carries the node id the peers allow.
    let state = home.store.load().unwrap();
    let card = hex::decode(state.card.as_deref().unwrap()).unwrap();
    let card = SignedCard::decode(&card).unwrap();
    assert_ne!(card.unverified().iroh.node_id, [0; 32]);
}
