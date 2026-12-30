//! What one person can fill: never the room of the own devices, nor for ever that of another person.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::parked;
use crate::partial::PARTIAL_DIR;
use crate::partial::fixture::{Fixture, Sealed, object};
use crate::permissions::Person;
use crate::state::{Device, PairKind};
use crate::transfers::{Context, Outcome, Transfers};

/// Device number `nth` of `f` as a person with the directory `name`.
fn person(f: &Fixture, nth: usize, name: &str, accepted: bool) -> Person {
    Person {
        identity: f.ctx().tokens[nth].0,
        device: Device {
            kind: PairKind::Person,
            accepted,
            ..Device::default()
        },
        dir: f.dir.join(name),
        old: Vec::new(),
    }
}

fn ctx<'a>(f: &'a Fixture, people: &'a [Person], waiting: &'a Path) -> Context<'a> {
    Context {
        people,
        waiting,
        ..f.ctx()
    }
}

fn head(sealed: &Sealed) -> crate::source::Incoming {
    object(sealed.0, 0, &sealed.1)
}

fn chunk(sealed: &Sealed) -> crate::source::Incoming {
    object(sealed.0, sealed.2[0].0, &sealed.2[0].1)
}

/// Puts heads with these ids, that nobody can open, in `dir`.
fn fill(dir: &Path, ids: std::ops::Range<u8>) {
    let staging = dir.join(PARTIAL_DIR);
    std::fs::create_dir_all(&staging).unwrap();
    for i in ids {
        let id = hex::encode([i; 16]);
        std::fs::write(staging.join(format!("{id}.head")), b"").unwrap();
    }
}

#[test]
fn a_person_with_32_unfinished_does_not_stop_an_own_device() {
    let f = Fixture::new();
    let people = [person(&f, 0, "ana", true)];
    let ctx = ctx(&f, &people, Path::new("/nonexistent"));
    let now = Instant::now();
    let mut t = Transfers::default();
    for i in 0..32 {
        // A restart each time: none is in memory, so what stops the ninth is what is on disk.
        t = Transfers::default();
        let outcome = t.serve(&head(&f.sealed("a.bin", b"data")), &ctx, now);
        assert_eq!(matches!(outcome, Ok(Outcome::Refused)), i >= 8, "{i}");
    }
    assert!(t.take_answers().is_empty());
    assert_eq!(parked::count(&people[0].dir), 8);
    let note = t.serve(&f.note_by_other(), &ctx, now);
    assert!(matches!(note, Ok(Outcome::Note { .. })));
    let own = f.sealed_by_other("own.bin", b"own");
    t.serve(&head(&own), &ctx, now).unwrap();
    let done = t.serve(&chunk(&own), &ctx, now);
    assert!(matches!(done, Ok(Outcome::Done(..))));
}

#[test]
fn an_own_device_pauses_the_oldest_of_a_person_which_ends_later() {
    let f = Fixture::new();
    let people = [person(&f, 0, "ana", true)];
    let ctx = ctx(&f, &people, Path::new("/nonexistent"));
    let start = Instant::now();
    let mut t = Transfers::default();
    let theirs: Vec<_> = (0..8).map(|_| f.sealed("a.bin", b"data")).collect();
    for (i, sealed) in (0..).zip(&theirs) {
        // The third is the oldest.
        let at = start + Duration::from_secs(if i == 2 { 0 } else { 1 + i });
        t.serve(&head(sealed), &ctx, at).unwrap();
    }
    let now = start + Duration::from_secs(10);
    let own = f.sealed_by_other("own.bin", b"own");
    t.serve(&head(&own), &ctx, now).unwrap();
    assert!(t.is_active(&own.0) && !t.is_active(&theirs[2].0));
    assert!(ctx.is_parked(&theirs[2].0));
    // Still full, and they have no less than anybody: kept, not dropped.
    let early = t.serve(&chunk(&theirs[2]), &ctx, now);
    assert!(matches!(early, Ok(Outcome::Refused)));
    let done = t.serve(&chunk(&own), &ctx, now);
    assert!(matches!(done, Ok(Outcome::Done(..))));
    let done = t.serve(&chunk(&theirs[2]), &ctx, now);
    assert!(matches!(done, Ok(Outcome::Done(..))));
    assert_eq!(std::fs::read(f.dir.join("ana/a.bin")).unwrap(), b"data");
}

#[test]
fn a_parked_one_of_an_own_device_goes_on_when_people_fill_the_rest() {
    let f = Fixture::new();
    let people = [person(&f, 0, "ana", true)];
    let ctx = ctx(&f, &people, Path::new("/nonexistent"));
    let now = Instant::now();
    for by_head in [true, false] {
        let own = f.sealed_by_other("own.bin", b"own");
        let mut t = Transfers::default();
        t.serve(&head(&own), &ctx, now).unwrap();
        let mut t = Transfers::default();
        for _ in 0..8 {
            t.serve(&head(&f.sealed("a.bin", b"data")), &ctx, now)
                .unwrap();
        }
        if by_head {
            t.serve(&head(&own), &ctx, now).unwrap();
            assert!(t.is_active(&own.0));
        }
        let done = t.serve(&chunk(&own), &ctx, now);
        assert!(matches!(done, Ok(Outcome::Done(..))));
        std::fs::remove_dir_all(&people[0].dir).unwrap();
    }
}

#[test]
fn a_person_makes_room_only_from_who_has_more() {
    let f = Fixture::new();
    let people = [person(&f, 0, "ana", true), person(&f, 1, "eva", true)];
    let ctx = ctx(&f, &people, Path::new("/nonexistent"));
    let now = Instant::now();
    let mut t = Transfers::default();
    for _ in 0..8 {
        t.serve(&head(&f.sealed("a.bin", b"data")), &ctx, now)
            .unwrap();
    }
    for i in 0..5 {
        let outcome = t.serve(&head(&f.sealed_by_other("e.bin", b"data")), &ctx, now);
        assert_eq!(matches!(outcome, Ok(Outcome::Refused)), i >= 4, "{i}");
    }
}

#[test]
fn a_person_does_not_pause_an_own_device() {
    let f = Fixture::new();
    let people = [person(&f, 0, "ana", true)];
    let ctx = ctx(&f, &people, Path::new("/nonexistent"));
    let now = Instant::now();
    let mut t = Transfers::default();
    for _ in 0..8 {
        t.serve(&head(&f.sealed_by_other("o.bin", b"data")), &ctx, now)
            .unwrap();
    }
    let outcome = t.serve(&head(&f.sealed("a.bin", b"data")), &ctx, now);
    assert!(matches!(outcome, Ok(Outcome::Refused)));
}

#[test]
fn the_last_8_of_32_are_for_the_own_devices() {
    let f = Fixture::new();
    let names = ["ana", "b", "c", "d"];
    let people = names.map(|name| person(&f, 0, name, true));
    let ctx = ctx(&f, &people, Path::new("/nonexistent"));
    for (i, person) in (0..).zip(&people[1..]) {
        fill(&person.dir, i * 8..i * 8 + 8);
    }
    let now = Instant::now();
    let mut t = Transfers::default();
    let outcome = t.serve(&head(&f.sealed("a.bin", b"data")), &ctx, now);
    assert!(matches!(outcome, Ok(Outcome::Refused)));
    for i in 0..9 {
        // Not in memory: what counts here is the disk.
        let mut t = Transfers::default();
        let outcome = t.serve(&head(&f.sealed_by_other("o.bin", b"data")), &ctx, now);
        assert_eq!(matches!(outcome, Ok(Outcome::Refused)), i >= 8, "{i}");
    }
}

#[test]
fn a_note_and_a_first_send_take_no_room() {
    let f = Fixture::new();
    fill(&f.dir, 0..32);
    let waiting = f.dir.with_file_name("waiting");
    let people = [person(&f, 0, "ana", false)];
    let ctx = ctx(&f, &people, &waiting);
    let mut t = Transfers::default();
    let now = Instant::now();
    let note = t.serve(&f.note_by_other(), &ctx, now);
    assert!(matches!(note, Ok(Outcome::Note { .. })));
    let first = t.serve(&head(&f.sealed("a.bin", b"data")), &ctx, now);
    assert!(matches!(first, Ok(Outcome::Idle)));
    assert_eq!(t.take_first().len(), 1);
}

/// The user calls the person something else with a file half way: it ends where it began, also after a restart,
/// and the next one goes to the new directory.
#[test]
fn what_is_half_way_when_a_person_is_renamed_ends_where_it_began() {
    for restarted in [false, true] {
        let f = Fixture::new();
        let mut people = [person(&f, 0, "trial-b", true)];
        let now = Instant::now();
        let mut t = Transfers::default();
        let half = f.sealed("half.bin", b"half");
        let nowhere = Path::new("/nonexistent");
        t.serve(&head(&half), &ctx(&f, &people, nowhere), now)
            .unwrap();
        drop(t);

        people[0].old = vec![std::mem::replace(&mut people[0].dir, f.dir.join("Ana"))];
        let ctx = ctx(&f, &people, nowhere);
        let mut t = Transfers::default();
        if restarted {
            t.start(&ctx, now, std::time::SystemTime::now());
        }
        for sealed in [&half, &f.sealed("next.bin", b"next")] {
            t.serve(&head(sealed), &ctx, now).unwrap();
            let done = t.serve(&chunk(sealed), &ctx, now);
            assert!(matches!(done, Ok(Outcome::Done(..))));
        }
        assert!(f.dir.join("trial-b/half.bin").is_file());
        assert!(!f.dir.join("Ana/half.bin").exists());
        assert!(f.dir.join("Ana/next.bin").is_file());
    }
}
