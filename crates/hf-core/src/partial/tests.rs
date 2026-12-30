#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use hf_crypto::envelope::{FileMeta, PrekeySecret, Seal, Sealer, TagKey, seal_note};
use hf_crypto::ids::device_id;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::{Ext, Id16, PublicKey, Verified};
use hf_proto::envelope::note::Note;
use hf_proto::identity::prekey::Prekey;

use crate::api::Folder;
use crate::source::Incoming;
use crate::transfers::Context;

const TOKEN: [u8; 16] = [7; 16];
pub(crate) const OTHER_TOKEN: [u8; 16] = [8; 16];

pub(crate) type Sealed = (Id16, Vec<u8>, Vec<(u64, Vec<u8>)>);

pub(crate) struct Fixture {
    pub(crate) sender: IdentityKey,
    /// The second paired device.
    other: IdentityKey,
    tokens: Vec<(PublicKey, [u8; 16])>,
    own: Id16,
    prekeys: Vec<(u64, PrekeySecret)>,
    to: Verified<Prekey>,
    pub dir: PathBuf,
    /// The destination folders of the receiver.
    pub folders: Vec<Folder>,
    /// The folder the next sealed manifest asks for.
    pub asks: Option<Id16>,
    _tmp: tempfile::TempDir,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let receiver = IdentityKey::generate().unwrap();
        let secret = PrekeySecret::generate();
        let now = unix_now();
        let created = now - 3600;
        let prekey = Prekey {
            identity: receiver.public(),
            created,
            recipient: secret.recipient(),
            ..Prekey::default()
        };
        let sender = IdentityKey::generate().unwrap();
        let other = IdentityKey::generate().unwrap();
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("received");
        std::fs::create_dir(&dir).unwrap();
        Fixture {
            tokens: vec![(sender.public(), TOKEN), (other.public(), OTHER_TOKEN)],
            sender,
            other,
            own: device_id(&receiver.public()),
            prekeys: vec![(created, secret)],
            to: verify::prekey(receiver.sign(prekey), now).unwrap(),
            dir,
            folders: Vec::new(),
            asks: None,
            _tmp: tmp,
        }
    }

    pub(crate) fn ctx(&self) -> Context<'_> {
        self.ctx_with(&self.prekeys)
    }

    pub(crate) fn ctx_with<'b>(&'b self, prekeys: &'b [(u64, PrekeySecret)]) -> Context<'b> {
        Context {
            prekeys,
            own: self.own,
            tokens: &self.tokens,
            dir: &self.dir,
            mount: None,
            folders: &self.folders,
            free: &crate::transfers::free,
            guardians: &[],
            people: &[],
            waiting: std::path::Path::new("/nonexistent"),
        }
    }

    /// Adds a newer prekey to this receiver's ring, keeping the old one.
    pub(crate) fn add_prekey(&mut self, created: u64) {
        self.prekeys.push((created, PrekeySecret::generate()));
    }

    /// The `created` of the prekey `sealed` seals to.
    pub(crate) fn created(&self) -> u64 {
        self.prekeys[0].0
    }

    pub(crate) fn sealed(&self, name: &str, data: &[u8]) -> Sealed {
        self.sealed_many(&[(name, data.len() as u64)], data)
    }

    pub(crate) fn sealed_many(&self, entries: &[(&str, u64)], data: &[u8]) -> Sealed {
        self.sealed_many_with_tag(entries, data, TOKEN)
    }

    pub(crate) fn sealed_with_tag(&self, name: &str, data: &[u8], tag: [u8; 16]) -> Sealed {
        self.sealed_many_with_tag(&[(name, data.len() as u64)], data, tag)
    }

    /// A file from the second paired device.
    pub(crate) fn sealed_by_other(&self, name: &str, data: &[u8]) -> Sealed {
        let seal = self.seal(&self.other, OTHER_TOKEN);
        self.sealed_as(seal, &[(name, data.len() as u64)], data)
    }

    /// The head of a note from the second paired device.
    pub(crate) fn note_by_other(&self) -> Incoming {
        let note = Note::Text {
            text: "hello".into(),
            title: None,
            ext: Ext::default(),
        };
        let sealed = seal_note(&self.seal(&self.other, OTHER_TOKEN), note).unwrap();
        object(sealed.manifest.unverified().transfer_id, 0, &sealed.head)
    }

    fn seal<'a>(&'a self, key: &'a IdentityKey, tag: [u8; 16]) -> Seal<'a> {
        let now = unix_now();
        Seal {
            key,
            to: &self.to,
            tag_key: TagKey::Token(tag),
            created: now,
            expires: now + 3600,
        }
    }

    fn sealed_many_with_tag(&self, entries: &[(&str, u64)], data: &[u8], tag: [u8; 16]) -> Sealed {
        self.sealed_as(self.seal(&self.sender, tag), entries, data)
    }

    fn sealed_as(&self, seal: Seal<'_>, entries: &[(&str, u64)], data: &[u8]) -> Sealed {
        let now = unix_now();
        let metas = entries
            .iter()
            .map(|(name, size)| FileMeta {
                name: (*name).into(),
                size: *size,
                media_type: "application/octet-stream".into(),
                modified: now,
            })
            .collect();
        let mut sealer = Sealer::files(seal, metas, self.asks).unwrap();
        let tid = sealer.transfer_id();
        let mut chunks: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
        let mut sink = |index: u64, bytes: &[u8]| -> Result<(), hf_proto::Error> {
            chunks.entry(index).or_default().extend_from_slice(bytes);
            Ok(())
        };
        sealer.write(data, &mut sink).unwrap();
        let done = sealer.finish(&mut sink).unwrap();
        (tid, done.head, chunks.into_iter().collect())
    }
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

pub(crate) fn object(tid: Id16, n: u64, bytes: &[u8]) -> Incoming {
    Incoming {
        transfer: tid,
        n,
        bytes: bytes.to_vec(),
        pipe: false,
        pool: None,
        seen: None,
    }
}

#[test]
fn a_255_byte_name_that_exists_gets_a_shorter_unique_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    let name = format!("{}.txt", "a".repeat(251));
    assert_eq!(name.len(), 255);
    std::fs::write(dir.join(&name), b"existing").unwrap();
    let partial = super::Partial::new(dir, [0; 16], vec![name.clone()]).unwrap();
    let done = partial.finish().unwrap();
    assert_eq!(done.len(), 1);
    let got = done[0].file_name().unwrap().to_str().unwrap();
    assert_ne!(got, name);
    assert!(got.len() <= 255, "the candidate is {} bytes", got.len());
    assert_eq!(std::fs::read(dir.join(got)).unwrap(), b"");
    assert_eq!(std::fs::read(dir.join(&name)).unwrap(), b"existing");
}

#[test]
fn a_dot_name_gets_a_visible_name_and_keeps_it_after_a_crash() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    let names = [".env".to_owned()];
    std::fs::write(dir.join("_.env"), b"mine").unwrap();
    let partial = super::Partial::new(dir, [0; 16], names.to_vec()).unwrap();
    let done = partial.finish().unwrap();
    assert_eq!(done, [dir.join("_ (2).env")]);
    assert_eq!(std::fs::read(dir.join("_.env")).unwrap(), b"mine");
    assert!(!dir.join(".env").exists());

    // Stopped between the link and the removal of the partial, or right after it.
    // Windows moves and never links, so both names of one file is a state it cannot leave behind.
    let states = [([1; 16], true), ([2; 16], false)];
    for (id, linked) in states.into_iter().filter(|(_, l)| cfg!(unix) || !l) {
        let dir = tmp.path().join(format!("{}", id[0]));
        std::fs::create_dir(&dir).unwrap();
        drop(super::Partial::new(&dir, id, names.to_vec()).unwrap());
        let partial = dir
            .join(super::PARTIAL_DIR)
            .join(format!("{}-0.partial", hex::encode(id)));
        std::fs::hard_link(&partial, dir.join("_.env")).unwrap();
        if !linked {
            std::fs::remove_file(&partial).unwrap();
        }
        let recovery = super::Partial::recovery(&dir, id, &names).unwrap().unwrap();
        assert_eq!(recovery.finish().unwrap(), [dir.join("_.env")]);
        assert!(!dir.join(".env").exists());
    }
}

#[test]
fn a_255_byte_dot_name_is_cut_to_fit() {
    let tmp = tempfile::TempDir::new().unwrap();
    let name = format!(".{}", "é".repeat(127));
    assert_eq!(name.len(), 255);
    let partial = super::Partial::new(tmp.path(), [0; 16], vec![name]).unwrap();
    let done = partial.finish().unwrap();
    let got = done[0].file_name().unwrap().to_str().unwrap();
    assert_eq!(got, format!("_.{}", "é".repeat(126)));
}

#[test]
fn a_name_with_a_control_character_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    for name in ["bad\nname.txt", "esc\u{1b}[31m.txt", "tab\tname"] {
        let result = super::Partial::new(tmp.path(), [0; 16], vec![name.to_owned()]);
        let err = result.err().expect("a control character is refused");
        assert!(matches!(err, crate::Error::Usage(_)), "{name:?}: {err}");
    }
}

fn clean(name: &str) -> String {
    super::sanitise(name).unwrap()
}

#[test]
fn reserved_windows_names_are_changed() {
    for (name, want) in [
        ("CON", "CON_"),
        ("nul.txt", "nul_.txt"),
        ("CON.tar.gz", "CON_.tar.gz"),
        ("Aux .log", "Aux_ .log"),
        ("com1", "com1_"),
        ("LPT9.x", "LPT9_.x"),
        ("COM¹", "COM¹_"),
        ("lpt³.txt", "lpt³_.txt"),
        ("PRN. ", "PRN_"),
        ("conin$", "conin$_"),
        ("CONOUT$.txt", "CONOUT$_.txt"),
    ] {
        assert_eq!(clean(name), want, "{name:?}");
    }
    for name in ["CONSOLE", "com0", "COM10", "a.CON", "nullable.rs"] {
        assert_eq!(clean(name), name);
    }
}

#[test]
fn forbidden_characters_become_underscores() {
    assert_eq!(clean("a<b>c\"d|e?f*g.txt"), "a_b_c_d_e_f_g.txt");
}

#[test]
fn an_alternate_stream_name_is_defused() {
    assert_eq!(clean("a.txt:evil"), "a.txt_evil");
}

#[test]
fn trailing_dots_and_spaces_go() {
    assert_eq!(clean("photo.jpg. . "), "photo.jpg");
    assert_eq!(clean("a..."), "a");
    for name in [" ", ". .", "   ...", "..", ".", ""] {
        assert_eq!(super::sanitise(name), None, "{name:?}");
    }
}

#[test]
fn paths_and_control_characters_are_refused() {
    for name in ["a/b", "a\\b", "a\0b", "a\nb", "\u{feff}..", "\u{202e}"] {
        assert_eq!(super::sanitise(name), None, "{name:?}");
    }
}

#[test]
fn invisible_and_direction_characters_are_removed() {
    assert_eq!(clean(".\u{200b}bashrc"), "_.bashrc");
    assert_eq!(clean("gpj\u{202e}exe.txt"), "gpjexe.txt");
    assert_eq!(clean("\u{200f}\u{5e9}\u{200e}.pdf"), "\u{5e9}.pdf");
    let pasted = "\u{feff}a\u{200b}b\u{ad}c\u{2066}d\u{2069}\u{2028}.txt";
    assert_eq!(clean(pasted), "abcd.txt");
    // Letters drawn as a blank, which push the real ending out of sight.
    assert_eq!(clean("a\u{3164}\u{115f}\u{1160}\u{ffa0}.exe"), "a.exe");
    assert_eq!(clean("CO\u{200b}N.txt"), "CON_.txt");
    // Joiners and variation selectors are part of ordinary emoji and scripts.
    let family = "👨\u{200d}👩\u{200c}❤\u{fe0f}.png";
    assert_eq!(clean(family), family);
}

#[test]
fn the_receiver_is_told_the_cleaned_name() {
    let f = Fixture::new();
    let (tid, head, chunks) = f.sealed("gpj\u{202e}exe.txt", b"data");
    let mut transfers = crate::transfers::Transfers::default();
    let now = std::time::Instant::now();
    transfers
        .serve(&object(tid, 0, &head), &f.ctx(), now)
        .unwrap();
    let (n, chunk) = &chunks[0];
    let outcome = transfers.serve(&object(tid, *n, chunk), &f.ctx(), now);
    assert!(matches!(
        outcome,
        Ok(crate::transfers::Outcome::Done(names, _)) if names == ["gpjexe.txt"]
    ));
}

#[test]
fn thousands_of_equal_names_are_told_apart() {
    let names = super::name::names_for(vec!["a.txt".to_owned(); 4096]).unwrap();
    assert_eq!(names[4095], "a (4096).txt");
    let distinct: std::collections::HashSet<_> = names.iter().collect();
    assert_eq!(distinct.len(), 4096);
}

#[test]
fn a_long_name_keeps_its_extension() {
    let got = clean(&format!("{}.jpeg", "é".repeat(200)));
    assert!(got.len() <= 255 && got.ends_with("é.jpeg"), "{got}");
    assert!(got.encode_utf16().count() <= 255);
    let got = clean(&format!("a.{}", "x".repeat(300)));
    assert_eq!(got.len(), 254);
    // Cutting the stem must not leave a device name behind.
    let got = clean(&format!("CONxx.{}", "y".repeat(250)));
    assert!(got.starts_with("CON_."), "{got}");
}

#[test]
fn names_equal_ignoring_case_are_told_apart() {
    let tmp = tempfile::TempDir::new().unwrap();
    let names = ["a.txt", "A.TXT", "a?", "a*", "CON", "con_"];
    let owned = names.iter().map(|n| (*n).to_owned()).collect();
    let done = super::Partial::new(tmp.path(), [0; 16], owned)
        .unwrap()
        .finish()
        .unwrap();
    let got: Vec<_> = done.iter().map(|p| p.file_name().unwrap()).collect();
    assert_eq!(
        got,
        ["a.txt", "A (2).TXT", "a_", "a_ (2)", "CON_", "con_ (2)"]
    );
}

#[test]
fn a_resumed_transfer_finds_the_same_names() {
    let tmp = tempfile::TempDir::new().unwrap();
    let names = vec!["x:y.txt".to_owned(), "X_Y.txt".to_owned()];
    drop(super::Partial::new(tmp.path(), [0; 16], names.clone()).unwrap());
    let done = super::Partial::resume(tmp.path(), [0; 16], names, &[0, 0])
        .unwrap()
        .finish()
        .unwrap();
    assert_eq!(done, ["x_y.txt", "X_Y (2).txt"].map(|n| tmp.path().join(n)));
}

#[test]
fn a_numbered_copy_is_sanitised_too() {
    let tmp = tempfile::TempDir::new().unwrap();
    // The copy's suffix pushes the cut to just after the space.
    let name = format!("a.{} yyy", "y".repeat(249));
    std::fs::write(tmp.path().join(&name), b"existing").unwrap();
    let done = super::Partial::new(tmp.path(), [0; 16], vec![name])
        .unwrap()
        .finish()
        .unwrap();
    let got = done[0].file_name().unwrap().to_str().unwrap();
    assert_eq!(super::sanitise(got).as_deref(), Some(got));
}
