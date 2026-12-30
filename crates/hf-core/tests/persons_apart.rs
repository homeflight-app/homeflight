//! A person gets sends and answers, and nothing that belongs to own devices.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::people::{People, people, take_for};
use common::{CHILD, delivered, device, join_by_code, pipe_only, run_child, until};
use hf_core::api::{Core, DestinationKind, FileSource, PairingStep};
use hf_core::state::PairKind;

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let reached = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    // A try that is lost is made again at the queue's next look, 30 s later.
    let reached = tokio::time::timeout(Duration::from_secs(90), reached).await;
    assert!(reached.is_ok(), "{what}");
}

/// `core` gets the folder `label`.
async fn folder(t: &People, core: &Core, label: &str) {
    let path = t.homes.path().join(label);
    std::fs::create_dir(&path).unwrap();
    core.add_folder(path, label).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn files_go_both_ways_between_two_people() {
    let t = people().await;
    t.a.start().await;
    t.b.start().await;
    for (from, to, name) in [(&t.a, &t.b, "one"), (&t.b, &t.a, "two")] {
        let file = t.homes.path().join(name);
        std::fs::write(&file, name).unwrap();
        let person = from.destinations().remove(0).id;
        let files = vec![FileSource::Path(file)];
        let id = from.send_files(&person, files).await.unwrap();
        if name == "one" {
            // `b` was invited: `a`'s first send waits for its yes.
            eventually("not asked", || {
                to.transfers().iter().any(|got| got.id == id)
            })
            .await;
            to.accept_first(&id, true).await.unwrap();
        }
        until(from, &id, delivered).await;
        assert!(to.transfers().iter().any(|got| got.id == id));
    }
    t.a.stop().await;
    t.b.stop().await;
}

#[test]
fn a_first_send_goes_on_as_soon_as_it_is_accepted() {
    let name = "a_first_send_goes_on_as_soon_as_it_is_accepted";
    if std::env::var(CHILD).is_err() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(accepted_with_a_chunk_at_the_relay());
}

/// `b` comes while `a`, which did not find it, tries the direct path alone: it is asked then, not at the
/// queue's next look. The chunk waits at the relay for its user: the yes takes it, not the end of that
/// wait (50 s).
async fn accepted_with_a_chunk_at_the_relay() {
    let t = people().await;
    for core in [&t.a, &t.b] {
        pipe_only(core, &t.server.url).await;
    }
    t.a.start().await;
    let file = t.homes.path().join("one");
    std::fs::write(&file, "one").unwrap();
    let person = t.a.destinations().remove(0).id;
    let sent = t.a.send_files(&person, vec![FileSource::Path(file)]).await;
    let id = sent.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    t.b.start().await;
    eventually("not asked", || {
        t.b.transfers().iter().any(|got| got.id == id)
    })
    .await;
    // Time for the chunk to be offered, and passed over.
    tokio::time::sleep(Duration::from_secs(2)).await;
    t.b.accept_first(&id, true).await.unwrap();
    let accepted = Instant::now();
    until(&t.a, &id, delivered).await;
    let took = accepted.elapsed();
    assert!(took < Duration::from_secs(25), "it took {took:?}");
    t.a.stop().await;
    t.b.stop().await;
}

/// `a` has its own `c` besides the person `b`.
#[tokio::test(flavor = "multi_thread")]
async fn a_person_never_learns_my_folders_nor_my_devices_of_them() {
    let mut t = people().await;
    let url = t.server.url.clone();
    let (c, mut c_steps) = device(&t.homes.path().join("c"), "c", &url).await;
    let (a_id, c_id) = join_by_code(&t.a, &mut t.a_steps, &c).await;
    for (core, id, steps) in [(&t.a, a_id, &mut t.a_steps), (&c, c_id, &mut c_steps)] {
        while !matches!(steps.next().await, PairingStep::Emojis { .. }) {}
        core.pair_confirm(&id, true);
    }
    for steps in [&mut t.a_steps, &mut c_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
    folder(&t, &t.a, "photos").await;
    for core in [&t.a, &t.b, &c] {
        core.start().await;
    }
    eventually("the own device has no list", || {
        t.peer("c").folders.len() == 1
    })
    .await;
    // The name goes to both, after the list: the person had time to get one.
    let first = t.peer("b").card;
    t.a.set_name("ana").await.unwrap();
    eventually("no new card", || {
        t.peer("b").card != first && t.peer("c").name == "ana"
    })
    .await;
    let a = t.peer("b");
    assert!(a.folders.is_empty() && a.folders_issued == 0, "{a:?}");
    let told = t.state("a").devices;
    let told = told.iter().find(|d| d.kind == PairKind::Person).unwrap();
    assert_eq!(told.folders_told, 0);
    let seen = t.b.destinations();
    assert_eq!((seen.len(), seen[0].kind), (1, DestinationKind::Person));
    // Nor does the own device learn of the person: its only pair is `a`.
    assert_eq!(c.destinations().len(), 1);
    for core in [&t.a, &t.b, &c] {
        core.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_told_by_a_person_are_dropped() {
    let t = people().await;
    // An app of `b` that takes `a` for an own device.
    take_for(&t.homes.path().join("b"), "a", PairKind::Own);
    folder(&t, &t.b, "bait").await;
    t.a.start().await;
    t.b.start().await;
    eventually("`b` did not tell", || t.peer("b").folders_told > 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let b = t.peer("a");
    assert!(b.folders.is_empty() && b.folders_issued == 0, "{b:?}");
    let seen = t.a.destinations();
    assert_eq!((seen.len(), seen[0].kind), (1, DestinationKind::Person));
    t.a.stop().await;
    t.b.stop().await;
}

/// `a` calls `b` something else while both run: only what comes later goes to the directory of that name, and the
/// rows say where each file is.
#[tokio::test(flavor = "multi_thread")]
async fn what_arrives_after_a_rename_goes_to_the_directory_of_the_new_name() {
    let t = people().await;
    t.a.start().await;
    t.b.start().await;
    let send = async |name: &str| {
        let file = t.homes.path().join(name);
        std::fs::write(&file, name).unwrap();
        let to = t.b.destinations().remove(0).id;
        let files = vec![FileSource::Path(file)];
        let id = t.b.send_files(&to, files).await.unwrap();
        until(&t.b, &id, delivered).await;
    };
    send("before").await;
    let id = t.a.destinations().remove(0).id;
    t.a.rename_destination(&id, "Ana").await.unwrap();
    eventually("the name is not followed", || {
        t.peer("a").inbox_dir == "Ana"
    })
    .await;
    send("after").await;
    let inbox = t.homes.path().join("a/inbox");
    let rows = t.a.transfers().into_iter();
    let mut rows: Vec<_> = rows.map(|r| (r.path.unwrap(), r.names)).collect();
    rows.sort();
    let row = |dir: &str, name: &str| (inbox.join(dir), vec![name.to_owned()]);
    assert_eq!(rows, [row("Ana", "after"), row("b", "before")]);
    assert!(inbox.join("Ana/after").is_file() && inbox.join("b/before").is_file());
    t.a.stop().await;
    t.b.stop().await;
}
