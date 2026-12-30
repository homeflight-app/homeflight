use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use super::{expire, list};
use crate::control::Reply;
use crate::partial::fixture::{Fixture, object, unix_now};
use crate::permissions::Person;
use crate::state::{Device, PairKind};
use crate::transfers::{Context, Outcome, Transfers};

/// The sender of `f` as a person, and where their first sends wait.
struct Gate {
    people: [Person; 1],
    waiting: PathBuf,
}

fn gate(f: &Fixture, accepted: bool) -> Gate {
    let device = Device {
        kind: PairKind::Person,
        accepted,
        ..Device::default()
    };
    let person = Person {
        identity: f.ctx().tokens[0].0,
        device,
        dir: f.dir.join("ana"),
        old: Vec::new(),
    };
    Gate {
        people: [person],
        waiting: f.dir.with_file_name("waiting"),
    }
}

fn ctx<'a>(f: &'a Fixture, gate: &'a Gate) -> Context<'a> {
    Context {
        people: &gate.people,
        waiting: &gate.waiting,
        ..f.ctx()
    }
}

#[test]
fn a_first_send_is_asked_about_once_and_writes_nothing_where_files_go() {
    let f = Fixture::new();
    let gate = gate(&f, false);
    let (tid, head, chunks) = f.sealed("a.bin", b"data");
    let ctx = ctx(&f, &gate);
    let mut t = Transfers::default();
    let now = Instant::now();
    for _ in 0..2 {
        t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
        t.serve(&object(tid, chunks[0].0, &chunks[0].1), &ctx, now)
            .unwrap();
    }
    assert_eq!(t.take_first().len(), 1);
    assert!(t.take_answers().is_empty() && !t.is_active(&tid));
    assert_eq!(std::fs::read_dir(&f.dir).unwrap().count(), 0);
    assert_eq!(list(&gate.waiting).len(), 1);
}

#[test]
fn a_person_has_at_most_eight_waiting() {
    let f = Fixture::new();
    let gate = gate(&f, false);
    let ctx = ctx(&f, &gate);
    let mut t = Transfers::default();
    let mut last = None;
    for _ in 0..9 {
        let (tid, head, _) = f.sealed("a.bin", b"data");
        last = Some(t.serve(&object(tid, 0, &head), &ctx, Instant::now()));
    }
    assert!(matches!(last, Some(Ok(Outcome::Refused))));
    assert_eq!(list(&gate.waiting).len(), 8);
}

#[test]
fn another_senders_transfer_id_is_left_alone() {
    let f = Fixture::new();
    let gate = gate(&f, false);
    let (tid, head, _) = f.sealed("a.bin", b"data");
    std::fs::create_dir_all(&gate.waiting).unwrap();
    let theirs = format!(
        "{}-{}-{}.head",
        hex::encode(tid),
        hex::encode([3; 32]),
        unix_now() + 60
    );
    std::fs::write(gate.waiting.join(&theirs), "theirs").unwrap();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx(&f, &gate), Instant::now())
        .unwrap();
    assert!(t.take_first().is_empty());
    let kept = std::fs::read(gate.waiting.join(theirs)).unwrap();
    assert_eq!(kept, b"theirs");
}

#[test]
fn once_accepted_it_is_taken_up_and_asked_for() {
    let f = Fixture::new();
    let (tid, head, chunks) = f.sealed("a.bin", b"data");
    let before = gate(&f, false);
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx(&f, &before), Instant::now())
        .unwrap();
    // A restart while it waits, not yet answered.
    let mut t = Transfers::default();
    t.start(&ctx(&f, &before), Instant::now(), SystemTime::now());
    assert_eq!(list(&before.waiting).len(), 1);
    assert!(!t.is_active(&tid));
    let after = gate(&f, true);
    let mut t = Transfers::default();
    let now = Instant::now();
    t.start(&ctx(&f, &after), now, SystemTime::now());
    assert!(t.is_active(&tid) && list(&after.waiting).is_empty());
    assert_eq!(t.take_answers().len(), 1);
    t.serve(
        &object(tid, chunks[0].0, &chunks[0].1),
        &ctx(&f, &after),
        now,
    )
    .unwrap();
    assert_eq!(std::fs::read(f.dir.join("ana/a.bin")).unwrap(), b"data");
}

#[test]
fn an_expired_one_is_removed_and_never_taken_up() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("a.bin", b"data");
    let before = gate(&f, false);
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx(&f, &before), Instant::now())
        .unwrap();
    let later = list(&before.waiting)[0].expires;
    assert!(expire(&before.waiting, later - 1).is_empty());
    assert_eq!(expire(&before.waiting, later).len(), 1);
    let after = gate(&f, true);
    let mut t = Transfers::default();
    t.start(&ctx(&f, &after), Instant::now(), SystemTime::now());
    assert!(!t.is_active(&tid));
}

#[test]
fn an_accepted_one_the_disk_has_no_space_for_is_declined_and_not_taken_up_later() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("a.bin", b"data");
    let before = gate(&f, false);
    let now = Instant::now();
    Transfers::default()
        .serve(&object(tid, 0, &head), &ctx(&f, &before), now)
        .unwrap();
    let after = gate(&f, true);
    let full = |_: &std::path::Path| 0;
    let no_space = Context {
        free: &full,
        ..ctx(&f, &after)
    };
    let mut t = Transfers::default();
    t.start(&no_space, now, SystemTime::now());
    let answers = t.take_answers();
    assert!(matches!(&answers[..], [a] if matches!(a.reply, Reply::Decline { reason: 3, .. })));
    assert!(!t.is_active(&tid) && list(&after.waiting).is_empty());
    let mut t = Transfers::default();
    t.start(&ctx(&f, &after), now, SystemTime::now());
    assert!(!t.is_active(&tid) && t.take_answers().is_empty());
}

#[test]
fn an_accepted_one_with_no_place_yet_waits_on() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("a.bin", b"data");
    let before = gate(&f, false);
    let now = Instant::now();
    Transfers::default()
        .serve(&object(tid, 0, &head), &ctx(&f, &before), now)
        .unwrap();
    let after = gate(&f, true);
    // As many of theirs half done as there is place for.
    let mut t = Transfers::default();
    for _ in 0..32 {
        let (other, head, _) = f.sealed("half.bin", b"data");
        let _ = t.serve(&object(other, 0, &head), &ctx(&f, &after), now);
    }
    let mut t = Transfers::default();
    t.start(&ctx(&f, &after), now, SystemTime::now());
    assert!(!t.is_active(&tid));
    assert_eq!(list(&after.waiting).len(), 1);
}

#[test]
fn an_accepted_one_that_no_longer_opens_goes() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("a.bin", b"data");
    let before = gate(&f, false);
    let now = Instant::now();
    Transfers::default()
        .serve(&object(tid, 0, &head), &ctx(&f, &before), now)
        .unwrap();
    let after = gate(&f, true);
    // The prekey it was sealed to is gone.
    let gone = Context {
        prekeys: &[],
        ..ctx(&f, &after)
    };
    let mut t = Transfers::default();
    t.start(&gone, now, SystemTime::now());
    assert!(!t.is_active(&tid));
    assert!(list(&after.waiting).is_empty());
}

/// A note is delivered by the start that takes it up, and by no other.
#[test]
fn an_accepted_note_is_delivered_once() {
    let f = Fixture::new();
    let note = f.note_by_other();
    let sender = f.ctx().tokens[1].0;
    let person = |accepted| {
        let mut gate = gate(&f, accepted);
        gate.people[0].identity = sender;
        gate
    };
    let before = person(false);
    let mut t = Transfers::default();
    t.serve(&note, &ctx(&f, &before), Instant::now()).unwrap();
    let after = person(true);
    let mut t = Transfers::default();
    let first = t.start(&ctx(&f, &after), Instant::now(), SystemTime::now());
    assert_eq!(first.notes.len(), 1);
    let again = t.start(&ctx(&f, &after), Instant::now(), SystemTime::now());
    assert!(again.notes.is_empty() && list(&after.waiting).is_empty());
}

#[test]
fn an_accepted_one_the_disk_fails_for_is_taken_up_at_the_next_start() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("a.bin", b"data");
    let before = gate(&f, false);
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx(&f, &before), Instant::now())
        .unwrap();
    // A file where the person's folder goes.
    std::fs::write(f.dir.join("ana"), b"").unwrap();
    let after = gate(&f, true);
    let mut t = Transfers::default();
    t.start(&ctx(&f, &after), Instant::now(), SystemTime::now());
    assert!(!t.is_active(&tid));
    assert_eq!(list(&after.waiting).len(), 1, "it is kept");
    std::fs::remove_file(f.dir.join("ana")).unwrap();
    let mut t = Transfers::default();
    t.start(&ctx(&f, &after), Instant::now(), SystemTime::now());
    assert!(t.is_active(&tid) && list(&after.waiting).is_empty());
}
