//! `Core::transfers`: the states of a send and what is kept of it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::process::Command;
use std::time::Duration;

use common::{Relay, Steps, options, paired_cores};
use hf_core::Error;
use hf_core::api::{Core, Direction, Event, FileSource, Settings, Transfer};
use hf_delivery::{SendState, WaitReason};

async fn send(relay: &Relay, from: &Core) -> String {
    let path = relay.homes.path().join("note.bin");
    fs::write(&path, vec![7u8; 3 * 1024 * 1024]).unwrap();
    from.send_files("b", vec![FileSource::Path(path)])
        .await
        .unwrap()
}

/// The states `events` tells of the send `id`, up to the first that `last` accepts.
async fn states_until(
    events: &mut Steps,
    id: &str,
    last: impl Fn(&SendState) -> bool,
) -> Vec<SendState> {
    let mut states = Vec::new();
    loop {
        let transfer = events.any_transfer().await;
        assert_eq!(transfer.id, id);
        states.push(transfer.state.clone());
        if last(&transfer.state) {
            return states;
        }
    }
}

fn delivered(state: &SendState) -> bool {
    matches!(state, SendState::Delivered(_))
}

/// Two started homes and a send from `a` that `b` confirmed.
async fn one_delivered() -> (Core, Core, Relay, Vec<SendState>) {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let id = send(&relay, &a).await;
    let states = states_until(&mut relay.a_events, &id, delivered).await;
    (a, b, relay, states)
}

fn only(core: &Core) -> Transfer {
    let mut list = core.transfers();
    assert_eq!(list.len(), 1, "{list:?}");
    list.remove(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_goes_preparing_sending_delivered() {
    let (a, b, _relay, states) = one_delivered().await;
    assert_eq!(states[0], SendState::Preparing, "{states:?}");
    let percents: Vec<u8> = states
        .iter()
        .filter_map(|s| match s {
            SendState::Sending(percent) => Some(*percent),
            _ => None,
        })
        .collect();
    assert!(percents.is_sorted(), "{states:?}");
    assert_eq!(percents.last(), Some(&100), "{states:?}");
    let sent = only(&a);
    assert_eq!(sent.direction, Direction::Sent);
    assert_eq!(sent.peer_name, "b");
    assert_eq!(sent.names, ["note.bin"]);
    assert_eq!(sent.phrase.key, "state.delivered");
    let received = only(&b);
    assert_eq!(received.direction, Direction::Received);
    assert_eq!(received.peer_name, "a");
    assert_eq!(received.phrase.key, "transfer.received");
    assert_eq!(received.id, sent.id);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delivered_needs_the_ack() {
    let (a, b, mut relay) = paired_cores().await;
    // `b` takes the objects but cannot write them, so it never acknowledges.
    fs::write(relay.homes.path().join("b/inbox"), b"in the way").unwrap();
    a.start().await;
    b.start().await;
    let id = send(&relay, &a).await;
    let waiting = SendState::Waiting(WaitReason::Confirmation);
    let states = states_until(&mut relay.a_events, &id, |s| *s == waiting).await;
    assert!(!states.iter().any(delivered), "{states:?}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(only(&a).state, waiting);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn history_survives_a_restart() {
    let (a, b, relay, _) = one_delivered().await;
    let before = only(&a);
    a.stop().await;
    drop(a);
    let home = relay.homes.path().join("a");
    let a = Core::open(options(&home).0).unwrap();
    assert_eq!(only(&a), before);
    let sealed = fs::read(home.join("history.sealed")).unwrap();
    assert!(!sealed.windows(8).any(|w| w == b"note.bin"));
    b.stop().await;
}

/// The home a child run of the next test looks at, a month later.
const LATER: &str = "HF_TEST_LATER_HOME";

#[tokio::test(flavor = "multi_thread")]
async fn records_older_than_30_days_go() {
    if let Some(home) = std::env::var_os(LATER) {
        let core = Core::open(options(home.as_ref()).0).unwrap();
        assert_eq!(core.transfers(), []);
        return;
    }
    let (a, b, relay, _) = one_delivered().await;
    a.stop().await;
    drop(a);
    // The clock can only be moved for a whole process.
    let later = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "records_older_than_30_days_go"])
        .env(LATER, relay.homes.path().join("a"))
        .env("HF_CLI_TEST_NOW_OFFSET", (31 * 24 * 3600).to_string())
        .status()
        .unwrap();
    assert!(later.success());
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn do_not_keep_drops_finished_records() {
    let (a, b, mut relay, _) = one_delivered().await;
    assert!(a.settings().keep_history);
    let off = Settings {
        keep_history: false,
        ..Settings::default()
    };
    a.set_settings(off).await.unwrap();
    assert_eq!(a.settings(), off);
    assert_eq!(a.transfers(), []);
    let id = send(&relay, &a).await;
    states_until(&mut relay.a_events, &id, delivered).await;
    assert_eq!(a.transfers(), []);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_choice_that_cannot_be_saved_forgets_nothing() {
    let (a, b, relay, _) = one_delivered().await;
    let off = Settings {
        keep_history: false,
        ..a.settings()
    };
    // Only the state cannot be written: each save has a name of its own.
    for n in 0..4000 {
        let taken = format!("a/state.sealed.{n}.tmp");
        fs::create_dir(relay.homes.path().join(taken)).unwrap();
    }
    assert!(a.set_settings(off).await.is_err());
    assert!(a.settings().keep_history);
    assert_eq!(a.transfers().len(), 1);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_the_receiver_refuses_is_not_sealed_or_listed() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    // DEL is a control character Windows takes in a name; the other two only Unix can create.
    let unix_only = ["bad\nname.txt", "a\\b.txt"];
    let unix_only = unix_only.into_iter().filter(|_| cfg!(unix));
    for name in unix_only.chain(["bad\u{7f}name.txt"]) {
        let path = relay.homes.path().join(name);
        fs::write(&path, b"x").unwrap();
        let sent = a.send_files("b", vec![FileSource::Path(path)]).await;
        assert!(matches!(sent, Err(Error::Usage(_))), "{sent:?}");
    }
    assert_eq!(a.transfers(), []);
    a.stop().await;
    b.stop().await;
}

#[tokio::test]
async fn the_new_settings_survive_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let chosen = Settings {
        keep_history: true,
        guardian: false,
        open_links: true,
        copy_texts: true,
        open_files: true,
    };
    let core = Core::open(options(home.path()).0).unwrap();
    core.set_settings(chosen).await.unwrap();
    drop(core);
    let core = Core::open(options(home.path()).0).unwrap();
    assert_eq!(core.settings(), chosen);
}

#[test]
fn old_settings_read_with_the_defaults() {
    let read: Settings = serde_json::from_str(r#"{"keep_history":false}"#).unwrap();
    let wanted = Settings {
        keep_history: false,
        guardian: true,
        open_links: false,
        copy_texts: false,
        open_files: false,
    };
    assert_eq!(read, wanted);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_paths_of_a_send_are_told_to_its_sender_only() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    let id = send(&relay, &a).await;
    assert_eq!(a.sent_paths(&id), [relay.homes.path().join("note.bin")]);
    assert!(b.sent_paths(&id).is_empty());
    assert!(a.sent_paths("unknown").is_empty());
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_says_the_name_its_peer_has_now() {
    let (a, b, relay, _) = one_delivered().await;
    a.rename_destination(&only(&a).peer, "Kitchen")
        .await
        .unwrap();
    assert_eq!(only(&a).peer_name, "Kitchen");
    // What was received says the name in its phrase too.
    b.rename_destination(&only(&b).peer, "Study").await.unwrap();
    let row = only(&b);
    assert_eq!(row.peer_name, "Study");
    let name = ("name".to_owned(), "Study".to_owned());
    assert!(row.phrase.params.contains(&name), "{:?}", row.phrase);
    // Without the pair, the name of the time of the send, which no rename has written over.
    a.remove_destination(&only(&a).peer).await.unwrap();
    assert_eq!(only(&a).peer_name, "b");
    drop(relay);
}

/// Both sides, with the service running and after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn clearing_takes_what_ended_and_no_file() {
    let (a, b, mut relay, _) = one_delivered().await;
    b.stop().await;
    let id = send(&relay, &a).await;
    states_until(&mut relay.a_events, &id, |s| {
        matches!(s, SendState::Waiting(_))
    })
    .await;
    assert_eq!(a.transfers().len(), 2);
    for core in [&a, &b] {
        core.clear_history().await.unwrap();
    }
    while relay.a_events.event().await != Event::History {}
    assert_eq!((only(&a).id, b.transfers()), (id.clone(), vec![]));
    let landed = relay.homes.path().join("b/inbox/note.bin");
    assert!(landed.is_file() && relay.homes.path().join("note.bin").is_file());

    a.stop().await;
    drop(a);
    let a = Core::open(options(&relay.homes.path().join("a")).0).unwrap();
    assert_eq!(only(&a).id, id);
    // What waited goes on.
    a.start().await;
    b.start().await;
    common::until(&a, &id, delivered).await;
    assert_eq!(only(&b).id, id);
    a.stop().await;
    b.stop().await;
}
