//! A list of transfers that does not open: a damaged file is put aside, a key that fails touches nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{options, paired_cores};
use hf_core::Error;
use hf_core::api::{Core, FileSource};
use hf_core::vault::{FileVault, KeyVault};

/// A home with one send that waits, its id, and what keeps it.
async fn one_waits() -> (PathBuf, String, common::Relay) {
    let (a, b, relay) = paired_cores().await;
    drop(b);
    let file = relay.homes.path().join("one");
    fs::write(&file, "one").unwrap();
    a.start().await;
    let id = a.send_files("b", vec![FileSource::Path(file)]).await;
    a.stop().await;
    (relay.homes.path().join("a"), id.unwrap(), relay)
}

fn listed(home: &Path) -> Vec<String> {
    let core = Core::open(options(home).0).unwrap();
    core.transfers().into_iter().map(|t| t.id).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_list_is_put_aside_and_what_waited_still_goes() {
    let (home, id, _relay) = one_waits().await;
    let (list, copy) = (
        home.join("history.sealed"),
        home.join("history.sealed.copy"),
    );
    let mut broken = fs::read(&list).unwrap();
    broken[40] ^= 1;
    fs::write(&list, &broken).unwrap();
    assert_eq!(listed(&home), std::slice::from_ref(&id));
    assert_eq!(fs::read(home.join("history.sealed.bad")).unwrap(), broken);
    // Nothing was written since: only the copy is there.
    assert_eq!(listed(&home), std::slice::from_ref(&id));

    // Neither opens: what waited is there all the same, and both are kept beside the one of the other time.
    fs::write(&list, b"cut").unwrap();
    fs::write(&copy, b"cut too").unwrap();
    assert_eq!(listed(&home), [id]);
    let kept = |name: &str| fs::read(home.join(name)).unwrap();
    assert_eq!(kept("history.sealed.bad"), broken);
    assert_eq!(kept("history.sealed.bad2"), b"cut");
    assert_eq!(kept("history.sealed.copy.bad"), b"cut too");
}

/// A bad sector: the disk gives an error instead of the file. Here a folder has its name.
#[tokio::test(flavor = "multi_thread")]
async fn a_list_the_disk_does_not_give_is_read_from_its_copy() {
    let (home, id, _relay) = one_waits().await;
    let list = home.join("history.sealed");
    fs::remove_file(&list).unwrap();
    fs::create_dir(&list).unwrap();
    assert_eq!(listed(&home), [id]);
    // With no copy it is an error, never an empty list.
    let _ = fs::remove_file(home.join("history.sealed.copy"));
    assert!(Core::open(options(&home).0).is_err());
}

/// A key store that stops giving the right key after some calls: refused, or that of another home.
struct Fickle {
    good: FileVault,
    left: AtomicUsize,
    other: Option<[u8; 32]>,
}

impl KeyVault for Fickle {
    fn master_key(&self) -> Result<[u8; 32], Error> {
        let left = self.left.load(Ordering::SeqCst);
        if left > 0 {
            self.left.store(left - 1, Ordering::SeqCst);
            return self.good.master_key();
        }
        self.other.ok_or_else(|| Error::Usage("denied".into()))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_fails_puts_nothing_aside() {
    let (home, id, _relay) = one_waits().await;
    let list = fs::read(home.join("history.sealed")).unwrap();
    for other in [None, Some([7; 32])] {
        let mut refused = 0;
        loop {
            let mut options = options(&home).0;
            options.vault = Arc::new(Fickle {
                good: FileVault::new(home.join("master.key")),
                left: AtomicUsize::new(refused),
                other,
            });
            if Core::open(options).is_ok() {
                break;
            }
            refused += 1;
            assert!(refused < 20);
            assert_eq!(fs::read(home.join("history.sealed")).unwrap(), list);
            assert!(!home.join("history.sealed.bad").exists());
        }
        assert!(refused >= 2, "the state and the list each ask for the key");
    }
    assert_eq!(listed(&home), [id]);
}
