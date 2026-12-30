//! Kind-3 notes sealed with [`seal_note`] open with [`Opener`], carry their note at manifest key 15 and
//! refuse chunks and restore (§4.8).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    missing_docs
)]

use hf_crypto::Error;
use hf_crypto::envelope::{ChunkSink, Opener, PrekeySecret, Seal, TagKey, seal_note};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::{Ext, Verified};
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::KIND_NOTE;
use hf_proto::envelope::note::Note;
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::{CLOCK_SKEW_MANIFEST, NOTE_TEXT_MAX, NOTE_URL_MAX};

const NOW: u64 = 1_797_120_000;
const DAY: u64 = 86_400;
const TOKEN: [u8; 16] = [7; 16];

struct Pair {
    alice: IdentityKey,
    bob: IdentityKey,
    secret: PrekeySecret,
    prekey: Verified<Prekey>,
}

fn pair() -> Pair {
    let bob = IdentityKey::generate().unwrap();
    let secret = PrekeySecret::generate();
    let p = Prekey {
        identity: bob.public(),
        created: NOW - 3600,
        recipient: secret.recipient(),
        ..Prekey::default()
    };
    Pair {
        alice: IdentityKey::generate().unwrap(),
        prekey: verify::prekey(bob.sign(p), NOW).unwrap(),
        bob,
        secret,
    }
}

impl Pair {
    fn seal(&self) -> Seal<'_> {
        Seal {
            key: &self.alice,
            to: &self.prekey,
            tag_key: TagKey::Token(TOKEN),
            created: NOW,
            expires: NOW + DAY,
        }
    }

    fn open_at<'k>(
        &self,
        head: &[u8],
        secret: &'k PrekeySecret,
        now: u64,
    ) -> Result<Opener<'k>, Error> {
        let alice = self.alice.public();
        let head = Head::receive(head)?;
        Opener::open(&head, secret, &device_id(&self.bob.public()), now, |m| {
            (m.sender == alice).then_some(TagKey::Token(TOKEN))
        })
    }

    fn open<'k>(&self, head: &[u8], secret: &'k PrekeySecret) -> Result<Opener<'k>, Error> {
        self.open_at(head, secret, NOW)
    }
}

fn text(s: String, title: Option<&str>) -> Note {
    Note::Text {
        text: s,
        title: title.map(str::to_owned),
        ext: Ext::default(),
    }
}

fn link(s: String, title: Option<&str>) -> Note {
    Note::Link {
        url: s,
        title: title.map(str::to_owned),
        ext: Ext::default(),
    }
}

struct Sink;

impl ChunkSink for Sink {
    fn write(&mut self, _file: usize, _data: &[u8]) -> Result<(), Error> {
        Ok(())
    }
    fn commit(&mut self) -> Result<(), Error> {
        Ok(())
    }
    fn abort(&mut self) {}
}

fn round_trip(note: &Note) {
    let p = pair();
    let sealed = seal_note(&p.seal(), note.clone()).unwrap();
    let head = Head::receive(&sealed.head).unwrap();
    assert_eq!((head.header.padded_size, head.header.chunk_count), (0, 0));
    let opener = p.open(&sealed.head, &p.secret).unwrap();
    let m = opener.manifest();
    assert_eq!(m.kind, KIND_NOTE);
    assert!(m.padded_size.is_none() && m.chunks.is_none());
    assert_eq!(
        Note::decode(m.note.as_deref().unwrap()).unwrap(),
        *note,
        "manifest carries the note"
    );
    assert_eq!(opener.finish().unwrap().kind, KIND_NOTE);
}

#[test]
fn text_round_trip() {
    round_trip(&text("hello".into(), Some("Greeting")));
    round_trip(&text("untitled".into(), None));
}

#[test]
fn link_round_trip() {
    round_trip(&link("https://example.org/a".into(), Some("Example")));
}

#[test]
fn note_limits_of_section_13() {
    let p = pair();
    let max_text = "a".repeat(NOTE_TEXT_MAX as usize);
    assert!(seal_note(&p.seal(), text(max_text, None)).is_ok(), "65536");
    let long_text = "a".repeat(NOTE_TEXT_MAX as usize + 1);
    assert_eq!(
        seal_note(&p.seal(), text(long_text, None)).err(),
        Some(Error::BadRequest),
        "65537"
    );
    let max_url = "u".repeat(NOTE_URL_MAX as usize);
    assert!(seal_note(&p.seal(), link(max_url, None)).is_ok(), "4096");
    let long_url = "u".repeat(NOTE_URL_MAX as usize + 1);
    assert_eq!(
        seal_note(&p.seal(), link(long_url, None)).err(),
        Some(Error::BadRequest),
        "4097"
    );
}

#[test]
fn wrong_sender_tag_prekey_or_expired_head_is_refused() {
    let p = pair();
    let mut seal = p.seal();
    seal.tag_key = TagKey::Token([9; 16]);
    let bad_tag = seal_note(&seal, text("hello".into(), None)).unwrap();
    assert_eq!(
        p.open(&bad_tag.head, &p.secret).err(),
        Some(Error::Rejected)
    );

    let sealed = seal_note(&p.seal(), text("hello".into(), None)).unwrap();
    let other = PrekeySecret::generate();
    assert_eq!(p.open(&sealed.head, &other).err(), Some(Error::Rejected));

    let late = NOW + DAY + CLOCK_SKEW_MANIFEST + 1;
    assert_eq!(
        p.open_at(&sealed.head, &p.secret, late).err(),
        Some(Error::Rejected),
        "expired head"
    );
}

#[test]
fn chunk_and_restore_refuse_a_note_and_finish_passes() {
    let p = pair();
    let note = text("hello".into(), Some("T"));
    let sealed = seal_note(&p.seal(), note.clone()).unwrap();
    let mut opener = p.open(&sealed.head, &p.secret).unwrap();
    assert_eq!(
        opener.chunk(1, &[0], &mut Sink).err(),
        Some(Error::Rejected)
    );
    assert_eq!(
        opener.restore(0, &mut |_, _, _| Ok(0)).err(),
        Some(Error::Rejected)
    );
    let m = opener.finish().unwrap();
    assert_eq!(Note::decode(m.note.as_deref().unwrap()).unwrap(), note);
}
