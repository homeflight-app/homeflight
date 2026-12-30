//! A home whose state cannot be opened starts over, and nothing of it is lost.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::sync::Arc;

use hf_core::Error;
use hf_core::api::{Core, Event, EventSink, NoSurface, Options, Platform};
use hf_core::start_over::set_aside;
use hf_core::vault::{KeyVault, STATE_DAMAGED};

struct Key(u8);

impl KeyVault for Key {
    fn master_key(&self) -> Result<[u8; 32], Error> {
        Ok([self.0; 32])
    }
}

struct Deaf;

impl EventSink for Deaf {
    fn on_event(&self, _event: Event) {}
}

fn open(home: &Path, key: u8) -> Result<Core, Error> {
    Core::open(Options {
        home: home.to_owned(),
        platform: Platform::Linux,
        vault: Arc::new(Key(key)),
        events: Arc::new(Deaf),
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    })
}

#[test]
fn a_state_that_does_not_open_is_put_aside_whole_and_another_is_made() {
    let home = tempfile::TempDir::new().unwrap();
    let before = open(home.path(), 1).unwrap();
    let identity = before.device().identity;
    assert!(set_aside(home.path()).is_err(), "an engine uses it");
    drop(before);
    fs::create_dir(home.path().join("outgoing")).unwrap();
    fs::write(home.path().join("outgoing/one"), b"1").unwrap();
    fs::write(home.path().join("theme"), b"dark").unwrap();
    fs::write(home.path().join("history.sealed.copy"), b"list").unwrap();
    let sealed = fs::read(home.path().join("state.sealed")).unwrap();
    let error = open(home.path(), 2).err().unwrap();
    assert!(matches!(&error, Error::Usage(text) if text == STATE_DAMAGED));

    let aside = set_aside(home.path()).unwrap();
    assert_eq!(fs::read(aside.join("state.sealed")).unwrap(), sealed);
    assert_eq!(fs::read(aside.join("outgoing/one")).unwrap(), b"1");
    assert_eq!(
        fs::read(aside.join("history.sealed.copy")).unwrap(),
        b"list"
    );
    assert!(home.path().join("theme").exists(), "the shell's own stays");
    let after = open(home.path(), 2).unwrap();
    assert_ne!(after.device().identity, identity);
    drop(after);

    // Twice in one second: each has its own place.
    assert_ne!(set_aside(home.path()).unwrap(), aside);
    // What was put aside still opens with its key.
    assert_eq!(open(&aside, 1).unwrap().device().identity, identity);
}
