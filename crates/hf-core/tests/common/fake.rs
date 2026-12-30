//! A receiver that a test plays by hand.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hf_core::api::{Core, FileSource};
use hf_core::control::{self, Reply};
use hf_core::pipe::{self, Receiver};
use hf_core::state::{self, FileStore, State, Store};
use hf_core::vault::FileVault;

use super::Relay;

/// `home` as a device that is connected and takes objects only when asked to.
pub async fn fake_receiver(home: &Path) -> (hf_core::state::State, hf_core::pipe::Receiver) {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let state = FileStore::new(home.to_owned(), vault).load().unwrap();
    let receiver = hf_core::pipe::Receiver::open(&state, Arc::default()).await;
    (state, receiver.unwrap())
}

pub async fn send_big(relay: &Relay, a: &Core, len: usize) -> String {
    let path = relay.homes.path().join("big");
    fs::write(&path, vec![7u8; len]).unwrap();
    a.send_files("b", vec![FileSource::Path(path)])
        .await
        .unwrap()
}

/// Takes the next `count` objects offered to `receiver`.
pub async fn take(receiver: &mut Receiver, count: usize) -> [u8; 16] {
    let mut transfer = [0; 16];
    let mut bytes = Vec::new();
    for _ in 0..count {
        let next = tokio::time::timeout(Duration::from_mins(2), receiver.next(&mut bytes));
        transfer = next.await.expect("an object within 120 s").unwrap().0;
    }
    transfer
}

/// Sends `reply` from `b` to `a`.
pub async fn say(state: &State, receiver: &Receiver, reply: &Reply) {
    let now = state::now();
    let a = hf_core::peer::find(state, "a", now).unwrap();
    let (envelope, head) = control::seal(state, &a, reply, now).unwrap();
    let to = pipe::target(state, &a.prekey.identity, a.token).unwrap();
    let length = head.len() as u64;
    let outbox = receiver.outbox();
    let put = outbox.send_object(
        &to.mailbox,
        &envelope,
        0,
        &to.token,
        length,
        Cursor::new(head),
    );
    put.await.unwrap();
}
