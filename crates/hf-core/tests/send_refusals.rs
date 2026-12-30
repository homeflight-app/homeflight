//! Sends that must not go out: none or too many files, a source that is no file, a reader that dies,
//! and an expired one sent again from the command line.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex};

use common::{CHILD, Relay, options, paired_cores, run_child, send as send_one};
use hf_core::Error;
use hf_core::api::{ByteSource, Core, FileSource};
use hf_core::report::Report;
use hf_core::send::{SendRequest, Via, send};
use hf_core::state::Home;

fn spools(relay: &Relay) -> usize {
    let dir = relay.homes.path().join("a/outgoing");
    fs::read_dir(dir).map_or(0, Iterator::count)
}

fn sealed_nothing(a: &Core, relay: &Relay) {
    assert!(a.transfers().iter().all(|t| !t.can_retry));
    assert_eq!(spools(relay), 0);
}

/// A reader that dies on its first call.
struct Dies;

impl ByteSource for Dies {
    fn read(&self, _offset: u64, _max: u32) -> Result<Vec<u8>, Error> {
        panic!("the provider of the file died")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_cannot_be_read_as_asked_is_refused() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    let small = relay.homes.path().join("small");
    fs::write(&small, b"x").unwrap();
    for count in [0, 4097] {
        let files = vec![FileSource::Path(small.clone()); count];
        let error = a.send_files("b", files).await.unwrap_err().to_string();
        assert!(error.contains("1 to 4096 files"), "{count}: {error}");
        sealed_nothing(&a, &relay);
    }
    // A device reads as empty: it would arrive as an empty file.
    #[cfg(unix)]
    {
        let files = vec![FileSource::Path("/dev/null".into())];
        let error = a.send_files("b", files).await.unwrap_err().to_string();
        assert!(error.contains("is not a file"), "{error}");
        sealed_nothing(&a, &relay);
    }
    let files = vec![FileSource::Stream {
        name: "dies".into(),
        size: 10,
        modified: 1_700_000_000,
        media_type: "video/mp4".into(),
        reader: Arc::new(Dies),
    }];
    let error = a.send_files("b", files).await.unwrap_err().to_string();
    assert!(error.contains("cannot be read any more"), "{error}");
    sealed_nothing(&a, &relay);
    a.stop().await;
    b.stop().await;
}

#[derive(Default)]
struct Told(Mutex<Vec<String>>);

impl Report for Told {
    fn say(&self, line: &str) {
        self.0.lock().unwrap().push(line.to_owned());
    }
    fn result(&self, _: &serde_json::Value, text: &str) {
        self.say(text);
    }
}

/// A stored send as `send` leaves it when it is cut off, sealed long ago.
fn stored(home: &Path, id: &str) {
    let dir = home.join("outgoing").join(id);
    fs::create_dir_all(&dir).unwrap();
    let record = serde_json::json!({"name": "old.bin", "size": 1, "device": "00",
        "created": 1_000, "expires": 2_000, "objects": [],
        "delivered": 0, "state": "sending", "manifest_hash": null});
    fs::write(dir.join("record.json"), record.to_string()).unwrap();
    fs::write(dir.join("head"), b"head").unwrap();
    fs::write(dir.join("spool"), b"").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_send_resumed_says_to_send_it_again_and_sends_nothing() {
    let (a, b, relay) = paired_cores().await;
    drop(a);
    let home = relay.homes.path().join("a");
    let id = "ab".repeat(16);
    stored(&home, &id);
    let told = Told::default();
    let request = SendRequest {
        paths: Vec::new(),
        to: None,
        folder: None,
        via: Via::Relay,
        resume: Some(id),
        retry_for: 0,
    };
    let error = send(&Home::open(Some(home)), &told, request)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(error, "send old.bin expired: send it again");
    assert!(told.0.lock().unwrap().is_empty());
    b.stop().await;
}

/// 100 MB are left: 60 with their margin do not fit.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_this_device_has_no_room_to_seal_is_refused_and_so_is_its_retry() {
    let name = "a_send_this_device_has_no_room_to_seal_is_refused_and_so_is_its_retry";
    if let Some(homes) = std::env::var_os(CHILD) {
        let homes = Path::new(&homes);
        let a = Core::open(options(&homes.join("a")).0).unwrap();
        a.start().await;
        let full = |error| matches!(error, Error::Io(e) if e.kind() == ErrorKind::StorageFull);
        let id = a.transfers().remove(0).id;
        assert!(a.transfers()[0].can_retry);
        assert!(full(a.retry(&id).await.unwrap_err()));
        let files = vec![FileSource::Path(homes.join("big"))];
        assert!(full(a.send_files("b", files).await.unwrap_err()));
        let listed: Vec<_> = a.transfers().into_iter().map(|t| t.id).collect();
        assert_eq!(listed, [id], "it is still there to be made again");
        let files = vec![FileSource::Path(homes.join("small"))];
        a.send_files("b", files).await.unwrap();
        a.stop().await;
        return;
    }
    let (a, _b, relay) = paired_cores().await;
    a.start().await;
    let (_, big) = send_one(&relay, &a, "big").await;
    a.stop().await;
    drop(a);
    // What was sealed is lost, and the file is a big one now.
    fs::remove_dir_all(relay.homes.path().join("a/outgoing")).unwrap();
    let file = fs::File::options().write(true).open(big).unwrap();
    file.set_len(60_000_000).unwrap();
    fs::write(relay.homes.path().join("small"), b"x").unwrap();
    let homes = relay.homes.path().to_str().unwrap();
    run_child(name, &[(CHILD, homes), ("HF_TEST_FREE", "100000000")]);
}
