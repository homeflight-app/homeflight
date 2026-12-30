#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::time::Duration;

use hf_crypto::keys::Signer;
use hf_proto::envelope::chunk::ObjectHeader;
use tokio::time::timeout;

use super::*;
use crate::card::tests::state_at;
use crate::state::{Device, identity_key};

thread_local! {
    /// How many times the cards were read to know who is let in.
    pub(super) static READ: Cell<u32> = const { Cell::new(0) };
}

fn pair(state: &mut State, other: &State) {
    state.devices.push(Device {
        identity: hex::encode(identity_key(other).unwrap().public()),
        name: other.name.clone(),
        card: other.card.clone().unwrap(),
        ..Device::default()
    });
}

/// Whether an object of `from` comes out of `to`. What `from` sees is no answer: a connection opens for it
/// before `to` refuses it.
async fn gets_in(from: &IrohTransport, to: &IrohTransport) -> bool {
    let header = ObjectHeader {
        transfer_id: [7; 16],
        n: 1,
        length: 1,
        ..ObjectHeader::default()
    };
    let sent = from.send_object_within(to.addr(), &header, &[7u8][..], Duration::from_mins(1));
    let came = async {
        let mut body = Vec::new();
        let object = to.accept().await.unwrap();
        object.copy_to(&mut body).await.unwrap();
        assert_eq!(body, [7]);
    };
    tokio::pin!(came);
    tokio::select! {
        () = &mut came => true,
        // Taken or refused, whatever came of it is there soon.
        _ = sent => timeout(Duration::from_secs(1), came).await.is_ok(),
    }
}

/// One paired since the endpoint was bound comes in from the round that has it on, and that endpoint does not
/// outlive its removal. Before that round it does not, though the state on the disk has it.
#[tokio::test]
async fn whoever_is_removed_was_in_the_last_round_or_never_came_in() {
    let now = state::now();
    let (alone, mut c) = (state_at(now), state_at(now));
    pair(&mut c, &alone);
    let mut both = alone.clone();
    pair(&mut both, &c);
    let newest = both.clone();
    let round = tokio::sync::watch::Sender::new(allowed(&alone));
    let bound = bind_for(&alone, move || Some(newest.clone()), round.subscribe());
    let (at, dialler) = (bound.await.unwrap(), bind(&c).await.unwrap());
    assert!(!gets_in(&dialler, &at).await, "before its round");
    assert!(serves(&alone, &both));
    round.send_replace(allowed(&both));
    assert!(gets_in(&dialler, &at).await, "in its round");
    assert!(!serves(&both, &alone), "kept without it");
    at.close().await;
    dialler.close().await;
}

/// Who is let in is asked at each announcement of anyone on the network, and the cards are not read for it.
#[tokio::test]
async fn the_cards_are_read_once_a_round() {
    let now = state::now();
    let (mut me, other) = (state_at(now), state_at(now));
    pair(&mut me, &other);
    let round = tokio::sync::watch::Sender::new(allowed(&me));
    let allow = letting_in(round.subscribe());
    let read = READ.get();
    let known = allowed(&me)[0];
    let stranger = iroh::SecretKey::from_bytes(&[9; 32]).public();
    for _ in 0..1000 {
        assert!((allow.0)(&known) && !(allow.0)(&stranger));
    }
    assert_eq!(READ.get(), read + 1, "only by the test itself");
}
