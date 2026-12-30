use std::time::Instant;

use hf_crypto::envelope::{PrekeySecret, Seal, TagKey, seal_note};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::Ext;
use hf_proto::envelope::note::Note;
use hf_proto::identity::prekey::Prekey;

use crate::control::Reply;
use crate::partial::fixture::{object, unix_now};
use crate::source::Incoming;
use crate::transfers::{ASK_EVERY, Context, Outcome, Transfers};

/// Serves a note's head to `serve`, with a context that knows its sender.
fn with_a_note(serve: impl FnOnce(&Context<'_>, &Incoming)) {
    let text = Note::Text {
        text: "hello".into(),
        title: None,
        ext: Ext::default(),
    };
    with_note(text, serve);
}

fn with_note(note: Note, serve: impl FnOnce(&Context<'_>, &Incoming)) {
    let tmp = tempfile::TempDir::new().unwrap();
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
        dir: tmp.path(),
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
    let sealed = seal_note(&seal, note).unwrap();
    let tid = sealed.manifest.unverified().transfer_id;
    serve(&ctx, &object(tid, 0, &sealed.head));
}

#[test]
#[allow(clippy::panic)]
fn a_note_is_finished_without_touching_a_folder() {
    with_a_note(|ctx, head| {
        let mut t = Transfers::default();
        let outcome = t.serve(head, ctx, Instant::now()).unwrap();
        let Outcome::Note { finished, note } = outcome else {
            panic!("not a note");
        };
        assert_eq!(finished.transfer, head.transfer);
        assert!(matches!(note, Note::Text { text, .. } if text == "hello"));
        assert_eq!(t.take_answers().len(), 1);
        assert!(!t.is_active(&head.transfer));
        assert_eq!(std::fs::read_dir(ctx.dir).unwrap().count(), 0);
    });
}

#[test]
fn a_repeated_note_is_acked_and_not_listed_twice() {
    with_a_note(|ctx, head| {
        let now = Instant::now();
        let mut t = Transfers::default();
        t.serve(head, ctx, now).unwrap();
        t.take_answers();
        let again = t.serve(head, ctx, now + ASK_EVERY).unwrap();
        assert!(matches!(again, Outcome::Idle));
        assert_eq!(t.take_answers().len(), 1);
    });
}

/// A note of a later version: its sender hears that it was not understood, and it is listed nowhere.
#[test]
fn a_note_of_an_unknown_type_is_answered_unsupported_and_not_kept() {
    // {1: 9}
    let later = Note::Unknown {
        ty: 9,
        map: vec![0xa1, 0x01, 0x09],
    };
    with_note(later, |ctx, head| {
        let mut t = Transfers::default();
        let outcome = t.serve(head, ctx, Instant::now()).unwrap();
        assert!(matches!(outcome, Outcome::Idle));
        let answers = t.take_answers();
        assert!(matches!(
            &answers[..],
            [a] if matches!(a.reply, Reply::Unsupported { what: 9, .. })
        ));
        assert!(t.finished(&head.transfer).is_none());
        assert!(t.received.take_fresh().is_empty());
    });
}
