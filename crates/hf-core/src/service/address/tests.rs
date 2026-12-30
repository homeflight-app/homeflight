//! A device goes from the relay's old address to the new one, once, and only from that one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;

use hf_proto::identity::card::SignedCard;
use tempfile::TempDir;

use super::*;
use crate::state::State;

#[path = "../../../tests/common/bind.rs"]
mod bind;
#[path = "../../../tests/common/relay.rs"]
#[allow(dead_code)]
mod relay;

use relay::Restartable;

/// Nobody answers here.
const OLD: &str = "http://127.0.0.1:9";

struct Quiet;

impl crate::api::EventSink for Quiet {
    fn on_event(&self, _: crate::api::Event) {}
}

/// A home that keeps the relay `url`.
async fn core(home: &Path, url: &str) -> Core {
    let core = Core::open(crate::api::Options {
        home: home.to_owned(),
        platform: crate::api::Platform::Linux,
        vault: Arc::new(crate::vault::FileVault::new(home.join("master.key"))),
        events: Arc::new(Quiet),
        inbox: home.join("inbox"),
        surface: Arc::new(crate::api::NoSurface),
    })
    .unwrap();
    let url = url.to_owned();
    core.edit_state(|state| {
        state.relay = Some(Relay {
            url,
            dev: true,
            pin_cert: None,
        });
        crate::card::replace_card(state, crate::state::now()).unwrap();
    })
    .await
    .unwrap();
    core
}

fn at(server: &Restartable) -> Relay {
    Relay {
        url: server.url.clone(),
        dev: true,
        pin_cert: None,
    }
}

fn load(core: &Core) -> State {
    core.inner.store.load().unwrap()
}

fn kept(core: &Core) -> String {
    load(core).relay.unwrap().url
}

/// The number of the card of `core`, and the relay it names.
fn card(core: &Core) -> (u64, String) {
    let card = hex::decode(load(core).card.unwrap()).unwrap();
    let card = SignedCard::decode(&card).unwrap();
    let card = card.unverified();
    (card.seq, card.relays[0].origin.clone())
}

async fn soon(what: impl Future<Output = ()>) {
    let done = tokio::time::timeout(Duration::from_secs(30), what).await;
    done.expect("within 30 s");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_address_of_before_becomes_the_new_one_once() {
    let mut server = Restartable::start();
    let new = at(&server);
    let home = TempDir::new().unwrap();
    let core = core(home.path(), OLD).await;
    let (before, mailbox) = (card(&core).0, load(&core).mailbox.clone());
    soon(core.follow_from(OLD, &new)).await;
    assert_eq!(kept(&core), new.url);
    assert_eq!(core.device().relay_url, Some(new.url.clone()));
    assert_eq!(card(&core), (before + 1, new.url.clone()));
    assert_eq!(load(&core).mailbox, mailbox);
    // The next start asks nobody: it would not end with the relay gone.
    server.stop();
    soon(core.follow_from(OLD, &new)).await;
    assert_eq!(card(&core), (before + 1, new.url));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_the_user_chose_is_left_alone() {
    let server = Restartable::start();
    let home = TempDir::new().unwrap();
    // The same host at another port is another relay too.
    let own = "http://127.0.0.1:10";
    let core = core(home.path(), own).await;
    let before = card(&core);
    soon(core.follow_from(OLD, &at(&server))).await;
    // Chosen while the new one was being tried.
    core.replace_relay(OLD, &at(&server)).await.unwrap();
    assert_eq!(kept(&core), own);
    assert_eq!(card(&core), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_does_not_answer_changes_nothing_and_is_tried_again() {
    let mut server = Restartable::start();
    let new = at(&server);
    server.stop();
    // Its listener goes a moment later.
    soon(async {
        while tokio::net::TcpStream::connect(server.addr).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let home = TempDir::new().unwrap();
    let core = core(home.path(), OLD).await;
    let before = card(&core);
    let (trying, to) = (core.clone(), new.clone());
    let trying = tokio::spawn(async move { trying.follow_from(OLD, &to).await });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(kept(&core), OLD);
    assert_eq!(card(&core), before);
    assert!(!trying.is_finished());
    server.restart();
    // What a change of network does.
    core.look_now();
    soon(async { trying.await.unwrap() }).await;
    assert_eq!(kept(&core), new.url);
}

#[test]
fn only_the_port_changed() {
    assert_eq!(BEFORE.strip_suffix(":8443"), Some(NOW));
}
