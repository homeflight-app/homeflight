//! What was received is not delivered again, and someone else's with its id is.

use super::*;

/// The id, the head and the numbered chunks.
type Sealed = (Id16, Vec<u8>, Vec<(u64, Vec<u8>)>);

/// Delivers all of a sealed transfer; what the last object brought.
fn deliver<'a>(t: &mut Transfers<'a>, f: &'a Fixture, (tid, head, chunks): &Sealed) -> Outcome {
    let (ctx, now) = (f.ctx(), Instant::now());
    let mut last = t.serve(&object(*tid, 0, head), &ctx, now).unwrap();
    for (n, bytes) in chunks {
        last = t.serve(&object(*tid, *n, bytes), &ctx, now).unwrap();
    }
    last
}

#[test]
fn a_damaged_list_does_not_deliver_again_what_was_received() {
    let f = Fixture::new();
    let sent = f.sealed("a.bin", b"test data");
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());
    assert!(matches!(deliver(&mut t, &f, &sent), Outcome::Done(..)));
    std::fs::write(home.join("received.json"), b"{not json").unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());
    assert!(matches!(deliver(&mut t, &f, &sent), Outcome::Idle));
    assert_one_ack(&mut t, sent.0);
    assert_eq!(file_names(&f.dir), ["a.bin"]);
    // The next one repairs the list.
    let next = f.sealed("b.bin", b"else");
    assert!(matches!(deliver(&mut t, &f, &next), Outcome::Done(..)));
    std::fs::remove_file(home.join("received.copy.json")).unwrap();
    for tid in [&sent.0, &next.0] {
        assert_recorded(&home, tid);
    }
}

#[test]
fn with_the_copy_damaged_too_it_is_delivered_once_more_and_no_file_is_replaced() {
    let f = Fixture::new();
    let sent = f.sealed("a.bin", b"test data");
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());
    deliver(&mut t, &f, &sent);
    for list in ["received.json", "received.copy.json"] {
        std::fs::write(home.join(list), b"{not json").unwrap();
    }
    for _ in 0..3 {
        let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());
        deliver(&mut t, &f, &sent);
    }
    assert_eq!(file_names(&f.dir), ["a (2).bin", "a.bin"]);
}

/// The list as every version wrote it: it names the sender already.
#[test]
fn the_id_of_someone_elses_transfer_does_not_stop_this_one() {
    let f = Fixture::new();
    let sent = f.sealed("a.bin", b"test data");
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let old = serde_json::json!([{
        "transfer": sent.0,
        "sender": vec![1; 32],
        "manifest_hash": vec![2; 32],
        "at": unix_now(),
    }]);
    std::fs::write(home.join("received.json"), old.to_string()).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());
    assert!(matches!(deliver(&mut t, &f, &sent), Outcome::Done(..)));
    assert_eq!(file_names(&f.dir), ["a.bin"]);
    assert_one_ack(&mut t, sent.0);
    assert!(matches!(deliver(&mut t, &f, &sent), Outcome::Idle));
    assert_eq!(file_names(&f.dir), ["a.bin"]);
}
