//! Two relays: devices on different ones send both ways, and a device changes relay, also when the
//! one relay there is gets another origin.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{CHILD, Restartable, Steps, delivered, device, pipe_only, run_child, until};
use hf_core::api::{Core, FileSource, PairStart, PairingStep};
use hf_core::state::{FileStore, Store};
use hf_core::vault::FileVault;
use hf_proto::identity::card::SignedCard;
use tempfile::TempDir;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};

const BYTES: usize = 20 * 1024 * 1024;

/// `a` shows its QR link and `b` scans it: unlike a code, the link names `a`'s relay.
async fn paired_by_link(a: (&Core, &mut Steps), b: (&Core, &mut Steps)) {
    let a_id = a.0.pair_start(PairStart::InviteOwnQr).await.unwrap();
    let PairingStep::ShowLink(link) = a.1.next().await else {
        panic!("no link to show");
    };
    let scanned = true;
    let join = PairStart::JoinLink { link, scanned };
    let b_id = b.0.pair_start(join).await.unwrap();
    let mut sides = [(a.0, a_id, a.1), (b.0, b_id, b.1)];
    for (core, id, steps) in &mut sides {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(id, true);
    }
    for (_, _, steps) in &mut sides {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
}

/// `a` on the relay `a_url` and `b` on `b_url`, both by the pipe only, paired and started.
async fn started(homes: &Path, a_url: &str, b_url: &str) -> [(Core, Steps); 2] {
    let (a, mut a_steps) = device(&homes.join("a"), "a", a_url).await;
    let (b, mut b_steps) = device(&homes.join("b"), "b", b_url).await;
    pipe_only(&a, a_url).await;
    pipe_only(&b, b_url).await;
    paired_by_link((&a, &mut a_steps), (&b, &mut b_steps)).await;
    a.start().await;
    b.start().await;
    [(a, a_steps), (b, b_steps)]
}

/// Sends a 20 MiB file of `byte` from `from` to the device `to`: the send's id.
async fn send_big(homes: &Path, from: &Core, to: &str, byte: u8) -> String {
    let path = homes.join(format!("to-{to}"));
    fs::write(&path, vec![byte; BYTES]).unwrap();
    let files = vec![FileSource::Path(path)];
    from.send_files(to, files).await.unwrap()
}

/// Waits until what [`send_big`] sent to `to` has landed, and checks it.
async fn arrives(steps: &mut Steps, to: &str, byte: u8) {
    let name = format!("to-{to}");
    let dir = loop {
        let transfer = steps.transfer().await;
        assert_eq!(transfer.names, std::slice::from_ref(&name));
        if let Some(dir) = transfer.path {
            break dir;
        }
    };
    let got = fs::read(dir.join(name)).unwrap();
    assert_eq!(got.len(), BYTES);
    assert!(got.iter().all(|b| *b == byte));
}

/// The relay in the card `home` keeps of the one device it is paired with.
fn peer_relay(home: &Path) -> String {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let state = FileStore::new(home.to_owned(), vault).load().unwrap();
    let card = SignedCard::decode(&hex::decode(&state.devices[0].card).unwrap()).unwrap();
    card.unverified().relays[0].origin.clone()
}

/// Waits until `home` keeps a card of its peer that names the relay `url`.
async fn learns(home: &Path, url: &str) {
    let learnt = async {
        while peer_relay(home) != url {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let learnt = tokio::time::timeout(Duration::from_mins(1), learnt).await;
    assert!(learnt.is_ok(), "{} never got the new card", home.display());
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_on_two_relays_send_both_ways() {
    if std::env::var_os(CHILD).is_none() {
        let name = "devices_on_two_relays_send_both_ways";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let (one, two) = (Restartable::start(), Restartable::start());
    let homes = TempDir::new().unwrap();
    let [(a, mut a_steps), (b, mut b_steps)] = started(homes.path(), &one.url, &two.url).await;
    let to_b = send_big(homes.path(), &a, "b", 1).await;
    let to_a = send_big(homes.path(), &b, "a", 2).await;
    // Delivered first: it waits a minute, and an event no more than 20 s.
    tokio::join!(until(&a, &to_b, delivered), until(&b, &to_a, delivered));
    arrives(&mut b_steps, "b", 1).await;
    arrives(&mut a_steps, "a", 2).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_relay_change_the_peer_sends_to_the_new_relay() {
    if std::env::var_os(CHILD).is_none() {
        let name = "after_a_relay_change_the_peer_sends_to_the_new_relay";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let (one, two) = (Restartable::start(), Restartable::start());
    let homes = TempDir::new().unwrap();
    let [(a, mut a_steps), (b, _b_steps)] = started(homes.path(), &one.url, &one.url).await;
    let b_home = homes.path().join("b");
    pipe_only(&a, &two.url).await;
    learns(&b_home, &two.url).await;
    let to_a = send_big(homes.path(), &b, "a", 3).await;
    until(&b, &to_a, delivered).await;
    arrives(&mut a_steps, "a", 3).await;
    a.stop().await;
    b.stop().await;
}

/// Runs the test `name` in a child where the devices find each other by the relay alone, looking each second.
fn in_child(name: &str, ways: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_NO_LAN", ways),
        ];
        run_child(name, &envs);
    }
    child
}

/// The old address answers no more, and each device only has the other's card of before: the iroh relay of the
/// new one is their way to each other.
#[cfg(feature = "iroh")]
#[tokio::test(flavor = "multi_thread")]
async fn two_devices_that_both_change_find_each_other_with_the_old_relay_gone() {
    let name = "two_devices_that_both_change_find_each_other_with_the_old_relay_gone";
    if !in_child(name, "relay") {
        return;
    }
    let quota = 1024 * 1024 * 1024;
    let mut one = Restartable::start_with_iroh(quota);
    let two = Restartable::start_with_iroh(quota);
    let homes = TempDir::new().unwrap();
    let (a_home, b_home) = (homes.path().join("a"), homes.path().join("b"));
    let (a, mut a_steps) = device(&a_home, "a", &one.url).await;
    let (b, mut b_steps) = device(&b_home, "b", &one.url).await;
    paired_by_link((&a, &mut a_steps), (&b, &mut b_steps)).await;
    a.start().await;
    b.start().await;
    one.stop();
    for core in [&a, &b] {
        let relay = hf_core::api::RelayConfig {
            url: two.url.clone(),
            dev: true,
            pin_cert: None,
            iroh_relay: None,
            iroh_pin_cert: None,
        };
        core.set_relay(relay).await.unwrap();
    }
    tokio::join!(learns(&a_home, &two.url), learns(&b_home, &two.url));
    let to_a = send_big(homes.path(), &b, "a", 4).await;
    until(&b, &to_a, delivered).await;
    arrives(&mut a_steps, "a", 4).await;
    a.stop().await;
    b.stop().await;
}

/// The relay gets another origin and still answers at the old address: whoever has the old origin is refused,
/// and once both have the new one the old address in their cards carries the new cards, with no iroh.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_with_a_new_origin_carries_the_new_cards_at_its_old_address() {
    let name = "a_relay_with_a_new_origin_carries_the_new_cards_at_its_old_address";
    if !in_child(name, "1") {
        return;
    }
    let mut relay = Restartable::start();
    let homes = TempDir::new().unwrap();
    let [(a, mut a_steps), (b, _b_steps)] = started(homes.path(), &relay.url, &relay.url).await;
    let (a_home, b_home) = (homes.path().join("a"), homes.path().join("b"));
    let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let new = format!("http://{}", front.local_addr().unwrap());
    let to = relay.addr;
    tokio::spawn(async move {
        while let Ok((mut near, _)) = front.accept().await {
            tokio::spawn(async move {
                if let Ok(mut far) = TcpStream::connect(to).await {
                    _ = copy_bidirectional(&mut near, &mut far).await;
                }
            });
        }
    });
    relay.url.clone_from(&new);
    relay.restart();
    // Long enough for both to have tried again.
    tokio::time::sleep(Duration::from_secs(5)).await;
    for core in [&a, &b] {
        assert!(!core.diagnostics().relay_connected, "the old origin");
    }
    pipe_only(&a, &new).await;
    pipe_only(&b, &new).await;
    tokio::join!(learns(&a_home, &new), learns(&b_home, &new));
    let to_a = send_big(homes.path(), &b, "a", 5).await;
    until(&b, &to_a, delivered).await;
    arrives(&mut a_steps, "a", 5).await;
    a.stop().await;
    b.stop().await;
}
