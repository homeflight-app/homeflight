//! What a person may do (wire §3.5 rule 2, §4.6 step 8). `a` invites `b`: `b`'s sends to `a` need no
//! question, `a`'s first send to `b` waits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::people::{People, people, store, strangers};
use common::{delivered, until};
use hf_core::api::{Core, Direction, Event, FileSource, InviteBy, NoteInput, PairStart};
use hf_core::state::Store;
use hf_delivery::{SendState, WaitReason};

const BIG: usize = 2 * 1024 * 1024;

/// The people, both receiving.
async fn running() -> People {
    let t = people().await;
    t.a.start().await;
    t.b.start().await;
    t
}

/// `from` sends a file called `name` to its one destination.
async fn send(t: &People, from: &Core, name: &str) -> String {
    let file = t.homes.path().join(name);
    fs::write(&file, vec![7; BIG]).unwrap();
    let to = from.destinations().remove(0).id;
    let files = vec![FileSource::Path(file)];
    from.send_files(&to, files).await.unwrap()
}

/// The id of the next first send `b` is asked about.
async fn asked(t: &mut People) -> String {
    loop {
        if let Event::FirstSend {
            id, count, bytes, ..
        } = t.b_steps.event().await
        {
            assert_eq!(count, 1);
            assert!(bytes > 0);
            return id;
        }
    }
}

fn inbox(t: &People, home: &str) -> PathBuf {
    t.homes.path().join(home).join("inbox")
}

/// Every file under `dir`.
fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let paths = entries.map(|e| e.unwrap().path());
    paths
        .flat_map(|p| if p.is_dir() { files(&p) } else { vec![p] })
        .collect()
}

fn received(core: &Core, id: &str) -> SendState {
    let all = core.transfers().into_iter();
    let mut all = all.filter(|t| t.direction == Direction::Received);
    all.find(|t| t.id == id).expect("listed").state
}

const WAITS: SendState = SendState::Waiting(WaitReason::Accept);

fn declined(state: &SendState) -> bool {
    matches!(state, SendState::Declined(_))
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let reached = tokio::time::timeout(Duration::from_secs(30), reached).await;
    assert!(reached.is_ok(), "{what}");
}

async fn stop(t: &People) {
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_send_waits_and_fetches_no_chunk() {
    let mut t = running().await;
    let id = send(&t, &t.a, "one").await;
    assert_eq!(asked(&mut t).await, id);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(received(&t.b, &id), WAITS);
    assert_eq!(files(&inbox(&t, "b")), Vec::<PathBuf>::new());
    let moved = t.b.diagnostics();
    let moved = moved.direct_bytes + moved.relay_bytes;
    assert!(moved < BIG as u64 / 4, "{moved} bytes came");
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_lets_it_arrive() {
    let mut t = running().await;
    let id = send(&t, &t.a, "one").await;
    asked(&mut t).await;
    t.b.accept_first(&id, true).await.unwrap();
    until(&t.a, &id, delivered).await;
    assert!(delivered(&received(&t.b, &id)));
    assert_eq!(files(&inbox(&t, "b")), [inbox(&t, "b").join("a/one")]);
    assert!(t.b.accept_first(&id, true).await.is_err());
    stop(&t).await;
}

/// The chunks that came before the yes were not kept, and are asked for: nothing broke.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_send_to_a_device_that_was_off_is_never_told_as_damaged() {
    let mut t = people().await;
    t.a.start().await;
    let id = send(&t, &t.a, "one").await;
    let off = |s: &SendState| *s == SendState::Waiting(WaitReason::DeviceOn);
    until(&t.a, &id, off).await;
    t.b.start().await;
    asked(&mut t).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    t.b.accept_first(&id, true).await.unwrap();
    until(&t.a, &id, delivered).await;
    let told = t.a_steps.waiting().into_iter().filter_map(|e| match e {
        Event::Transfer(transfer) => Some(transfer.state),
        _ => None,
    });
    let told: Vec<SendState> = told.collect();
    assert!(!told.contains(&SendState::Retrying), "{told:?}");
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_accepting_once_the_next_send_does_not_ask() {
    let mut t = running().await;
    let id = send(&t, &t.a, "one").await;
    asked(&mut t).await;
    t.b.accept_first(&id, true).await.unwrap();
    until(&t.a, &id, delivered).await;
    t.b_steps.waiting();
    let next = send(&t, &t.a, "two").await;
    until(&t.a, &next, delivered).await;
    let events = t.b_steps.waiting();
    assert!(
        !events.iter().any(|e| matches!(e, Event::FirstSend { .. })),
        "{events:?}"
    );
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn whom_i_invited_needs_no_question_and_lands_in_their_own_directory() {
    let mut t = running().await;
    let id = send(&t, &t.b, "one").await;
    until(&t.b, &id, delivered).await;
    assert_eq!(files(&inbox(&t, "a")), [inbox(&t, "a").join("b/one")]);
    let events = t.a_steps.waiting();
    assert!(!events.iter().any(|e| matches!(e, Event::FirstSend { .. })));
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_cannot_write_outside_the_granted_folder() {
    let mut t = strangers().await;
    let shared = t.homes.path().join("shared");
    let private = t.homes.path().join("private");
    fs::create_dir(&shared).unwrap();
    fs::create_dir(&private).unwrap();
    let folder = t.a.add_folder(shared.clone(), "shared").await.unwrap();
    let other = t.a.add_folder(private.clone(), "private").await.unwrap();
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: Some(folder.id),
        name_hint: "b".into(),
    };
    let (a_id, link) = t.shown(start).await;
    let join = PairStart::JoinLink {
        link,
        scanned: false,
    };
    t.end(a_id, join, true).await;
    // An app of `b` that takes `a` for an own device and asks for another folder.
    let home = store(&t.homes.path().join("b"));
    let mut state = home.load().unwrap();
    state.devices[0].kind = hf_core::state::PairKind::Own;
    state.devices[0].folders = vec![hf_core::state::RemoteFolder {
        id: other.id,
        label: "private".into(),
    }];
    home.save(&state).unwrap();
    t.a.start().await;
    t.b.start().await;
    let file = t.homes.path().join("one");
    fs::write(&file, "one").unwrap();
    let all = t.b.destinations();
    let to = all.iter().find(|d| d.folder.is_some()).unwrap().id.clone();
    let id =
        t.b.send_files(&to, vec![FileSource::Path(file)])
            .await
            .unwrap();
    until(&t.b, &id, delivered).await;
    assert_eq!(files(&shared), [shared.join("one")]);
    assert!(files(&private).is_empty() && files(&inbox(&t, "a")).is_empty());
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_granted_folder_that_is_gone_never_leaves_the_sender_without_an_answer() {
    let mut t = strangers().await;
    let shared = t.homes.path().join("shared");
    fs::create_dir(&shared).unwrap();
    let folder = t.a.add_folder(shared.clone(), "shared").await.unwrap();
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: Some(folder.id.clone()),
        name_hint: "b".into(),
    };
    let (a_id, link) = t.shown(start).await;
    let join = PairStart::JoinLink {
        link,
        scanned: false,
    };
    t.end(a_id, join, true).await;
    t.a.start().await;
    t.b.start().await;
    // Its disk is away.
    fs::remove_dir(&shared).unwrap();
    let id = send(&t, &t.b, "one").await;
    until(&t.b, &id, delivered).await;
    assert_eq!(files(&inbox(&t, "a").join("b")).len(), 1);
    assert!(!shared.exists());
    // The user took it away.
    t.a.remove_folder(&folder.id).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let id = send(&t, &t.b, "two").await;
    until(&t.b, &id, declined).await;
    assert_eq!(files(&inbox(&t, "a").join("b")).len(), 1);
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refusing_declines_and_keeps_nothing() {
    let mut t = running().await;
    let id = send(&t, &t.a, "one").await;
    asked(&mut t).await;
    t.b.accept_first(&id, false).await.unwrap();
    until(&t.a, &id, declined).await;
    assert!(declined(&received(&t.b, &id)));
    assert!(files(&inbox(&t, "b")).is_empty());
    let held = files(&t.homes.path().join("b/waiting"));
    assert!(
        held.iter().all(|p| fs::metadata(p).unwrap().len() == 0),
        "{held:?}"
    );
    // It is answered once.
    assert!(t.b.accept_first(&id, false).await.is_err());
    assert!(!t.peer("b").accepted);
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refusing_again_and_again_ends_nothing_and_a_later_yes_works() {
    let mut t = running().await;
    for name in ["one", "two", "three"] {
        let id = send(&t, &t.a, name).await;
        assert_eq!(asked(&mut t).await, id);
        t.b.accept_first(&id, false).await.unwrap();
        until(&t.a, &id, declined).await;
        let state = t.state("b");
        assert!(state.devices.len() == 1 && state.ended.is_empty(), "{name}");
    }
    assert!(!t.peer("b").accepted && !t.peer("a").ended_by_peer);
    let id = send(&t, &t.a, "four").await;
    assert_eq!(asked(&mut t).await, id);
    t.b.accept_first(&id, true).await.unwrap();
    until(&t.a, &id, delivered).await;
    assert_eq!(files(&inbox(&t, "b")), [inbox(&t, "b").join("a/four")]);
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_first_sends_at_once_both_go_on_after_one_yes() {
    let mut t = running().await;
    let first = send(&t, &t.a, "one").await;
    let second = send(&t, &t.a, "two").await;
    let mut ids = [asked(&mut t).await, asked(&mut t).await];
    ids.sort();
    let mut sent = [first.clone(), second.clone()];
    sent.sort();
    assert_eq!(ids, sent);
    t.b.accept_first(&first, true).await.unwrap();
    until(&t.a, &first, delivered).await;
    until(&t.a, &second, delivered).await;
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_waits_too() {
    let mut t = running().await;
    let to = t.a.destinations().remove(0).id;
    let note = NoteInput::Text("hello".into());
    let id = t.a.send_note(&to, note).await.unwrap();
    assert_eq!(asked(&mut t).await, id);
    assert_eq!(received(&t.b, &id), WAITS);
    t.b.accept_first(&id, true).await.unwrap();
    until(&t.a, &id, delivered).await;
    let got = t.b.transfers().into_iter().find(|n| n.id == id).unwrap();
    assert_eq!(got.note.unwrap().text.as_deref(), Some("hello"));
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_still_waits_after_a_restart_and_a_new_card() {
    let mut t = running().await;
    let id = send(&t, &t.a, "one").await;
    asked(&mut t).await;
    t.b.stop().await;
    t.b.start().await;
    let first = t.peer("b").card;
    t.a.set_name("../renamed").await.unwrap();
    eventually("no new card", || t.peer("b").card != first).await;
    assert_eq!(received(&t.b, &id), WAITS);
    t.b.accept_first(&id, true).await.unwrap();
    until(&t.a, &id, delivered).await;
    // Where they were paired to land, whatever they call themselves now.
    assert_eq!(files(&inbox(&t, "b")), [inbox(&t, "b").join("a/one")]);
    stop(&t).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_send_that_waits_ends_the_question() {
    let mut t = running().await;
    let id = send(&t, &t.a, "one").await;
    asked(&mut t).await;
    t.a.cancel(&id).await.unwrap();
    eventually("still waits", || {
        matches!(received(&t.b, &id), SendState::Cancelled(_))
    })
    .await;
    assert!(t.b.accept_first(&id, true).await.is_err());
    stop(&t).await;
}
