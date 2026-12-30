//! A send that reads from a stream, as a phone's content handle gives it, not from a path.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Relay, delivered, no_spools, paired_cores, until};
use hf_core::Error;
use hf_core::api::{ByteSource, Core, FileSource, Transfer};
use hf_delivery::{FailReason, SendState};

/// Bytes in memory, given at most `step` at a time; past `broken` it fails.
struct Bytes {
    data: Vec<u8>,
    step: usize,
    broken: u64,
}

impl ByteSource for Bytes {
    fn read(&self, offset: u64, max: u32) -> Result<Vec<u8>, Error> {
        if offset >= self.broken {
            return Err(Error::Usage("permission lost".into()));
        }
        let start = usize::try_from(offset).unwrap().min(self.data.len());
        let count = self.step.min(max as usize);
        let end = self.data.len().min(start + count);
        Ok(self.data[start..end].to_vec())
    }
}

fn stream(name: &str, size: u64, reader: impl ByteSource + 'static) -> FileSource {
    FileSource::Stream {
        name: name.into(),
        size,
        modified: 1_700_000_000,
        media_type: "video/mp4".into(),
        reader: Arc::new(reader),
    }
}

/// A stream named `name` that gives `data` in pieces and says it is `size` long.
fn bytes(name: &str, size: usize, data: Vec<u8>) -> FileSource {
    let reader = Bytes {
        data,
        step: 300_000,
        broken: u64::MAX,
    };
    stream(name, size as u64, reader)
}

fn content(len: usize) -> Vec<u8> {
    (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect()
}

async fn started() -> (Core, Core, Relay) {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    (a, b, relay)
}

fn only(core: &Core) -> Transfer {
    let mut list = core.transfers();
    assert_eq!(list.len(), 1, "{list:?}");
    list.remove(0)
}

fn spools(relay: &Relay) -> usize {
    let dir = relay.homes.path().join("a/outgoing");
    fs::read_dir(dir).map_or(0, Iterator::count)
}

/// The bytes of the received file `name`.
async fn received(b: &Core, name: &str) -> Vec<u8> {
    let arrived = async {
        loop {
            if let Some(path) = b.transfers().first().and_then(|t| t.path.clone()) {
                return path;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let dir = tokio::time::timeout(Duration::from_mins(1), arrived).await;
    fs::read(dir.unwrap().join(name)).unwrap()
}

/// The send that failed: nothing left of it but its line in the list.
fn failed_cleanly(a: &Core, relay: &Relay) {
    let sent = only(a);
    assert!(
        matches!(sent.state, SendState::Failed(FailReason::Other, _)),
        "{sent:?}"
    );
    assert!(!sent.can_retry);
    assert_eq!(spools(relay), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_arrives_like_a_file() {
    let (a, b, relay) = started().await;
    // Fewer bytes than asked all along: only an empty answer is the end.
    let data = content(3 * 1024 * 1024 + 5);
    let file = bytes("video.mp4", data.len(), data.clone());
    let id = a.send_files("b", vec![file]).await.unwrap();
    until(&a, &id, delivered).await;
    assert_eq!(only(&a).names, ["video.mp4"]);
    assert_eq!(only(&a).bytes, data.len() as u64);
    assert_eq!(received(&b, "video.mp4").await, data);
    no_spools(&relay.homes.path().join("a")).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_stream_fails_the_send_and_leaves_no_spool() {
    let (a, b, relay) = started().await;
    let file = bytes("short", 2_000_000, content(1_000_000));
    assert!(a.send_files("b", vec![file]).await.is_err());
    failed_cleanly(&a, &relay);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_stream_fails_the_send_and_leaves_no_spool() {
    let (a, b, relay) = started().await;
    let file = bytes("long", 1_000_000, content(1_000_001));
    assert!(a.send_files("b", vec![file]).await.is_err());
    failed_cleanly(&a, &relay);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_error_fails_the_send_and_leaves_no_spool() {
    let (a, b, relay) = started().await;
    let reader = Bytes {
        data: content(2_000_000),
        step: 500_000,
        broken: 1_000_000,
    };
    let file = stream("gone", 2_000_000, reader);
    let error = a.send_files("b", vec![file]).await.unwrap_err();
    assert_eq!(error.to_string(), "permission lost");
    failed_cleanly(&a, &relay);
    a.stop().await;
    b.stop().await;
}

/// Gives its first piece, then says it is reading and hangs until the test lets it go.
struct Hangs {
    reading: Sender<()>,
    release: Mutex<Receiver<()>>,
}

impl ByteSource for Hangs {
    fn read(&self, offset: u64, max: u32) -> Result<Vec<u8>, Error> {
        if offset > 0 {
            self.reading.send(()).unwrap();
            let _ = self.release.lock().unwrap().recv();
        }
        Ok(vec![1; max as usize])
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_is_cancelled_while_its_read_hangs() {
    let (a, b, relay) = started().await;
    let (reading, heard) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let reader = Hangs {
        reading,
        release: Mutex::new(held),
    };
    let file = stream("slow", 4 << 20, reader);
    let sender = a.clone();
    let sending = tokio::spawn(async move { sender.send_files("b", vec![file]).await });
    tokio::task::spawn_blocking(move || heard.recv_timeout(Duration::from_mins(1)))
        .await
        .unwrap()
        .unwrap();
    a.cancel(&only(&a).id).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(10), sending).await;
    assert!(result.expect("still reading").unwrap().is_err());
    assert!(matches!(only(&a).state, SendState::Cancelled(_)));
    assert_eq!(spools(&relay), 0);
    drop(release);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn paths_and_streams_mix_in_one_send() {
    let (a, b, relay) = started().await;
    let path = relay.homes.path().join("same.bin");
    fs::write(&path, "from a path").unwrap();
    let data = b"from a stream".to_vec();
    let file = bytes("same.bin", data.len(), data.clone());
    let files = vec![FileSource::Path(path), file];
    let id = a.send_files("b", files).await.unwrap();
    until(&a, &id, delivered).await;
    assert_eq!(only(&a).names, ["same.bin", "same (2).bin"]);
    assert_eq!(received(&b, "same.bin").await, b"from a path");
    assert_eq!(received(&b, "same (2).bin").await, data);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_name_is_not_a_path() {
    let (a, b, relay) = started().await;
    for name in ["", ".", "..", "../up", "a/b", "/etc/passwd", "end/", "a\0b"] {
        let file = bytes(name, 1, vec![1]);
        let error = a.send_files("b", vec![file]).await.unwrap_err();
        assert!(matches!(error, Error::Usage(_)), "{name:?}: {error}");
    }
    assert_eq!(a.transfers(), []);
    assert_eq!(spools(&relay), 0);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_of_a_stream_send_is_refused() {
    let (a, b, _relay) = started().await;
    let file = bytes("short", 2, vec![1]);
    assert!(a.send_files("b", vec![file]).await.is_err());
    let sent = only(&a);
    assert!(!sent.can_retry);
    let error = a.retry(&sent.id).await.unwrap_err();
    assert!(matches!(error, Error::Usage(_)), "{error}");
    a.stop().await;
    b.stop().await;
}

#[cfg(unix)] // chmod 000 is a Unix permission; Windows has no mode bits.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_send_of_paths_can_be_retried() {
    use std::os::unix::fs::PermissionsExt;

    let (a, b, relay) = started().await;
    let path = relay.homes.path().join("locked");
    fs::write(&path, "x").unwrap();
    let mode = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode));
    mode(0).unwrap();
    let files = vec![FileSource::Path(path.clone())];
    assert!(a.send_files("b", files).await.is_err());
    mode(0o600).unwrap();
    assert!(only(&a).can_retry);
    a.stop().await;
    b.stop().await;
}
