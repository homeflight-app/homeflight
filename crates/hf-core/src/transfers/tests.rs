use std::time::{Instant, SystemTime};

use hf_crypto::envelope::{FileMeta, PrekeySecret, Seal, Sealer, TagKey, seal_control};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::Error as ProtoError;
use hf_proto::common::{Ext, Id16};
use hf_proto::control::Ack;
use hf_proto::identity::prekey::Prekey;

use super::{ASK_EVERY, Context, Outcome, Transfers};
use crate::control::Reply;
use crate::error::Error;
use crate::parked;
use crate::partial::PARTIAL_DIR;
use crate::partial::fixture::{Fixture, OTHER_TOKEN, Sealed, object, unix_now};
use crate::replies::Received;

mod asking;
mod early;
#[cfg(unix)]
mod held;
mod notes;
mod room;

#[test]
fn finished_head_does_not_start_again() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("one.bin", b"test data");
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let (n, bytes) = &chunks[0];
    let done = t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    assert!(matches!(done, Outcome::Done(..)));
    let again = t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    assert!(matches!(again, Outcome::Idle));
    assert!(!f.dir.join(PARTIAL_DIR).exists());
}

#[test]
fn control_envelope_is_not_a_transfer() {
    let f = Fixture::new();
    let receiver = IdentityKey::generate().unwrap();
    let secret = PrekeySecret::generate();
    let wall = unix_now();
    let prekey = Prekey {
        identity: receiver.public(),
        created: wall - 3600,
        recipient: secret.recipient(),
        ..Prekey::default()
    };
    let to = verify::prekey(receiver.sign(prekey), wall).unwrap();
    let sender = IdentityKey::generate().unwrap();
    let tokens = vec![(sender.public(), [7; 16])];
    let ring = [(wall - 3600, secret)];
    let ctx = Context {
        prekeys: &ring,
        own: device_id(&receiver.public()),
        tokens: &tokens,
        dir: &f.dir,
        mount: None,
        folders: &[],
        free: &crate::transfers::free,
        guardians: &[],
        people: &[],
        waiting: std::path::Path::new("/nonexistent"),
    };
    let seal = Seal {
        key: &sender,
        to: &to,
        tag_key: TagKey::Token([7; 16]),
        created: wall,
        expires: wall + 3600,
    };
    let control = Ack {
        transfer: [1; 16],
        manifest_hash: [2; 32],
        received: wall,
        receipt: None,
        ext: Ext::default(),
    }
    .encode();
    let sealed = seal_control(&seal, control).unwrap();
    let tid = sealed.manifest.unverified().transfer_id;
    let mut t = Transfers::default();
    assert!(
        t.serve(&object(tid, 0, &sealed.head), &ctx, Instant::now())
            .is_err()
    );
    assert!(t.take_answers().is_empty());
    assert_eq!(parked::count(&f.dir), 0);
}

#[test]
fn tag_of_another_pair_is_rejected() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, _) = f.sealed_with_tag("foreign.bin", b"test data", OTHER_TOKEN);
    let mut t = Transfers::default();
    let outcome = t.serve(&object(tid, 0, &head), &ctx, Instant::now());
    assert!(
        outcome.is_err(),
        "a token issued to another device opened it"
    );
    assert!(t.take_answers().is_empty());
    assert_eq!(parked::count(&f.dir), 0);
}

#[test]
fn one_answer_per_interval() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("one.bin", b"test data");
    assert_eq!(chunks.len(), 1);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let (n, bytes) = &chunks[0];
    let done = t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    assert!(matches!(done, Outcome::Done(..)));
    assert_eq!(t.take_answers().len(), 1);
    for _ in 0..100 {
        let idle = t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
        assert!(matches!(idle, Outcome::Idle));
    }
    assert!(t.take_answers().is_empty());
    t.serve(&object(tid, *n, bytes), &ctx, now + ASK_EVERY)
        .unwrap();
    assert_eq!(t.take_answers().len(), 1);
}

#[test]
fn drop_keeps_partials() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let data = vec![0x5a; 32 * 1024 * 1024 + 1];
    let (tid, head, chunks) = f.sealed("three.bin", &data);
    assert_eq!(chunks.len(), 3);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let (n, bytes) = &chunks[0];
    t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    drop(t);
    let mut t = Transfers::default();
    assert!(t.start(&ctx, now, SystemTime::now()).completed.is_empty());
    let mut outcome = None;
    for (n, bytes) in &chunks[1..] {
        outcome = Some(t.serve(&object(tid, *n, bytes), &ctx, now).unwrap());
    }
    assert!(matches!(outcome, Some(Outcome::Done(names, _)) if names == ["three.bin"]));
    assert_eq!(std::fs::read(f.dir.join("three.bin")).unwrap(), data);
}

#[test]
fn kill_before_head() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("orphan.bin", b"test data");
    let staging = f.dir.join(PARTIAL_DIR);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join(format!("{}-0.partial", hex::encode(tid))), b"").unwrap();
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let mut outcome = None;
    for (n, bytes) in &chunks {
        outcome = Some(t.serve(&object(tid, *n, bytes), &ctx, now).unwrap());
    }
    assert!(matches!(outcome, Some(Outcome::Done(names, _)) if names == ["orphan.bin"]));
    assert_eq!(
        std::fs::read(f.dir.join("orphan.bin")).unwrap(),
        b"test data"
    );
}

#[test]
fn no_ack_when_record_fails() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("without.json", b"test data");
    let missing = f.dir.join("no-existe");
    let mut t = Transfers::new(Received::open(&missing, unix_now()).unwrap());
    let now = Instant::now();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let (n, bytes) = &chunks[0];
    let done = t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    assert!(matches!(done, Outcome::Done(..)));
    assert_eq!(
        std::fs::read(f.dir.join("without.json")).unwrap(),
        b"test data"
    );
    assert!(t.take_answers().is_empty());
}

/// Gives `t` all of a transfer of one chunk.
fn whole<'a>(t: &mut Transfers<'a>, ctx: &Context<'a>, sealed: &Sealed) -> Outcome {
    let ((tid, head, chunks), now) = (sealed, Instant::now());
    t.serve(&object(*tid, 0, head), ctx, now).unwrap();
    let (n, bytes) = &chunks[0];
    t.serve(&object(*tid, *n, bytes), ctx, now).unwrap()
}

/// With the home full or refused: it is confirmed once it is written down, and is not saved twice.
#[test]
fn what_could_not_be_written_down_is_ended_later() {
    let f = Fixture::new();
    std::fs::write(f.dir.join("a.bin"), b"mine").unwrap();
    let ctx = f.ctx();
    let sealed = f.sealed("a.bin", b"test data");
    let (now, wall) = (Instant::now(), SystemTime::now());
    let home = f.dir.join("home");
    let opened = || Transfers::new(Received::open(&home, unix_now()).unwrap());
    let mut t = opened();
    assert!(
        matches!(whole(&mut t, &ctx, &sealed), Outcome::Done(names, _) if names == ["a (2).bin"])
    );
    whole(&mut t, &ctx, &sealed);
    assert!(t.take_answers().is_empty(), "nothing is written down yet");
    assert_eq!(parked::count(&f.dir), 1);

    // The app starts again, and the home takes files.
    std::fs::create_dir(&home).unwrap();
    let mut again = opened();
    let started = again.start(&ctx, now, wall);
    assert_eq!(started.completed, [(vec!["a (2).bin".to_owned()], 9)]);
    assert_eq!(again.take_answers().len(), 1);
    assert_eq!(parked::count(&f.dir), 0);
    whole(&mut again, &ctx, &sealed);
    assert!(!f.dir.join("a (3).bin").exists());

    // Or it goes on, and is asked again.
    whole(&mut t, &ctx, &sealed);
    assert_eq!(t.take_answers().len(), 1);
}

#[test]
fn new_head_over_32_parked_is_refused() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let staging = f.dir.join(PARTIAL_DIR);
    std::fs::create_dir_all(&staging).unwrap();
    for i in 0u8..32 {
        let path = staging.join(format!("{}.head", hex::encode([i; 16])));
        std::fs::write(path, b"").unwrap();
    }
    let (tid, head, _) = f.sealed("new.bin", b"x");
    let mut t = Transfers::default();
    let outcome = t
        .serve(&object(tid, 0, &head), &ctx, Instant::now())
        .unwrap();
    assert!(matches!(outcome, Outcome::Refused));
}

#[test]
fn opens_with_the_older_secret() {
    let mut f = Fixture::new();
    let (tid, head, chunks) = f.sealed("old.bin", b"test data");
    f.add_prekey(unix_now());
    let ctx = f.ctx();
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let (n, bytes) = &chunks[0];
    let done = t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    assert!(matches!(done, Outcome::Done(names, _) if names == ["old.bin"]));
    assert_eq!(std::fs::read(f.dir.join("old.bin")).unwrap(), b"test data");
}

/// The id and head of a transfer sealed to another home's prekey.
fn head_of_another_home() -> (Id16, Vec<u8>) {
    let now = unix_now();
    let receiver = IdentityKey::generate().unwrap();
    let secret = PrekeySecret::generate();
    let prekey = Prekey {
        identity: receiver.public(),
        created: now - 7200,
        recipient: secret.recipient(),
        ..Prekey::default()
    };
    let to = verify::prekey(receiver.sign(prekey), now).unwrap();
    let sender = IdentityKey::generate().unwrap();
    let seal = Seal {
        key: &sender,
        to: &to,
        tag_key: TagKey::Token([9; 16]),
        created: now,
        expires: now + 3600,
    };
    let meta = FileMeta {
        name: "foreign.bin".into(),
        size: 9,
        media_type: "application/octet-stream".into(),
        modified: now,
    };
    let mut sealer = Sealer::files(seal, vec![meta], None).unwrap();
    let tid = sealer.transfer_id();
    let mut sink = |_: u64, _: &[u8]| -> Result<(), hf_proto::Error> { Ok(()) };
    sealer.write(b"test data", &mut sink).unwrap();
    let done = sealer.finish(&mut sink).unwrap();
    (tid, done.head)
}

#[test]
fn start_leaves_a_head_of_another_home() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head) = head_of_another_home();
    parked::create(&f.dir, &tid, &head).unwrap();
    let partial = f
        .dir
        .join(PARTIAL_DIR)
        .join(format!("{}-0.partial", hex::encode(tid)));
    std::fs::write(&partial, b"bytes").unwrap();
    let mut t = Transfers::default();
    let started = t.start(&ctx, Instant::now(), SystemTime::now());
    assert!(started.completed.is_empty());
    assert!(started.dropped.is_empty());
    assert!(
        parked::exists(&f.dir, &tid),
        "another home's parked head was deleted"
    );
    assert!(partial.exists(), "another home's partial was deleted");
    assert_eq!(parked::count(&f.dir), 1);
}

#[test]
fn start_reports_what_it_drops() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, _) = f.sealed("broken.bin", b"test data");
    parked::create(&f.dir, &tid, &head).unwrap();
    let next = f
        .dir
        .join(PARTIAL_DIR)
        .join(format!("{}.next", hex::encode(tid)));
    std::fs::remove_file(&next).unwrap();
    let mut t = Transfers::default();
    let started = t.start(&ctx, Instant::now(), SystemTime::now());
    assert!(started.completed.is_empty());
    assert_eq!(started.dropped.len(), 1);
    let reason = &started.dropped[0];
    assert!(reason.contains(&hex::encode(tid)), "{reason}");
    assert!(reason.contains("rejected"), "{reason}");
    assert_eq!(parked::count(&f.dir), 0);
}

#[test]
fn unknown_prekey_created_is_rejected() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("unknown.bin", b"test data");
    let other = [(f.created() + 1, PrekeySecret::generate())];
    let ctx = f.ctx_with(&other);
    let mut t = Transfers::default();
    let outcome = t.serve(&object(tid, 0, &head), &ctx, Instant::now());
    assert!(matches!(outcome, Err(Error::Proto(ProtoError::Rejected))));
    assert_eq!(parked::count(&f.dir), 0);
}

fn asks_for_chunk_one(t: &mut Transfers, tid: Id16) -> bool {
    t.take_answers().iter().any(|a| {
        matches!(&a.reply, Reply::Retry { transfer, chunks, .. }
            if *transfer == tid && chunks == &[1])
    })
}

#[test]
fn a_chunk_before_its_head_is_asked_for_again() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("one.bin", b"test data");
    let now = Instant::now();
    let mut t = Transfers::default();
    let (n, bytes) = &chunks[0];
    t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    assert!(asks_for_chunk_one(&mut t, tid));
}

#[test]
fn only_32_early_transfers_are_remembered() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (old, old_head, _) = f.sealed("old.bin", b"test data");
    let (kept, kept_head, _) = f.sealed("new.bin", b"test data");
    let now = Instant::now();
    let mut t = Transfers::default();
    let others = (0..31).map(|i| [i; 16]);
    for tid in [old, kept].into_iter().chain(others) {
        t.serve(&object(tid, 1, b"x"), &ctx, now).unwrap();
        t.serve(&object(tid, 2, b"x"), &ctx, now).unwrap();
    }
    t.serve(&object(old, 0, &old_head), &ctx, now).unwrap();
    assert!(!asks_for_chunk_one(&mut t, old));
    t.serve(&object(kept, 0, &kept_head), &ctx, now).unwrap();
    assert!(asks_for_chunk_one(&mut t, kept));
}
