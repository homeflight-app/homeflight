//! `send` against a hand-made receiver that answers, or does not, over iroh and over the relay pipe.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::receiver::{bytes_of, node_key, pair, state};
use common::{dirs, home, open_head, run, start_relay};
use hf_crypto::envelope::{Seal, TagKey, seal_control};
use hf_crypto::keys::{IdentityKey, MailboxKey, NodeKey, Signer};
use hf_crypto::verify;
use hf_proto::common::{Ext, Hash32, Id16};
use hf_proto::control::{Ack, ChunkRetry};
use hf_proto::envelope::chunk::ObjectHeader;
use hf_proto::identity::card::SignedCard;
use hf_transport_iroh::{Allow, Config, IrohTransport};
use hf_transport_relay::{Event, RelayClient, RelayConfig, RelayKeys, token_hash};
use iroh::{EndpointAddr, EndpointId};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// The way `b` takes objects and answers.
enum Way {
    Iroh(IrohTransport, EndpointId),
    Pipe(RelayClient, mpsc::Receiver<Event>),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn seed(home: &Path, key: &str) -> [u8; 32] {
    bytes_of(home, key).try_into().unwrap()
}

/// What `b` keeps of its one paired device, `a`: its card and the token to send to it.
fn peer_of(b: &Path) -> (SignedCard, [u8; 16]) {
    let device = state(b)["devices"][0].clone();
    let bytes = |key: &str| hex::decode(device[key].as_str().unwrap()).unwrap();
    let card = SignedCard::decode(&bytes("card")).unwrap();
    (card, bytes("token").try_into().unwrap())
}

async fn iroh_way(a: &Path, b: &Path) -> Way {
    let a_id = node_key(a).public();
    let allow = Allow(Arc::new(move |p: &EndpointId| *p == a_id));
    let mut config = Config::new(node_key(b), allow);
    config.mdns = true;
    config.port_mapping = false;
    Way::Iroh(IrohTransport::bind(config).await.unwrap(), a_id)
}

async fn pipe_way(b: &Path, relay: &str) -> Way {
    let mut config = RelayConfig::new(relay.to_owned(), relay.to_owned());
    config.dev = true;
    let mailbox = MailboxKey::from_seed(&seed(b, "mailbox"));
    let id = hf_crypto::ids::mailbox_id(&mailbox.public());
    let keys = RelayKeys {
        mailbox,
        node: NodeKey::from_seed(&seed(b, "node")),
    };
    let (client, events) = RelayClient::connect(config, keys).await.unwrap();
    let token: [u8; 16] = {
        let state = state(b);
        let device = &state["devices"][0];
        hex::decode(device["issued"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap()
    };
    client.register_tokens(&[token_hash(&token)], &[]);
    while client.presence(&id, &token).await.unwrap().is_none() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Way::Pipe(client, events)
}

impl Way {
    /// The next object `a` sends: its index and bytes.
    async fn next(&mut self) -> (u64, Vec<u8>) {
        let mut bytes = Vec::new();
        let n = match self {
            Way::Iroh(transport, _) => {
                let object = transport.accept().await.unwrap();
                let n = object.header.n;
                object.copy_to(&mut bytes).await.unwrap();
                n
            }
            Way::Pipe(client, events) => loop {
                if let Event::PipeOffer(offer) = events.recv().await.unwrap() {
                    client
                        .recv_object(&offer.transfer, offer.n, None, &mut bytes)
                        .await
                        .unwrap();
                    break offer.n;
                }
            },
        };
        (n, bytes)
    }

    /// Seals `control` from `b` to `a` and sends it as object 0.
    async fn answer(&self, b: &Path, control: Vec<u8>) {
        let (card, token) = peer_of(b);
        let card = verify::card(card, now()).unwrap();
        let prekey = verify::prekey(card.prekey.clone(), now()).unwrap();
        let key = IdentityKey::from_seed(&seed(b, "identity"));
        let seal = Seal {
            key: &key,
            to: &prekey,
            tag_key: TagKey::Token(token),
            created: now(),
            expires: now() + 3600,
        };
        let sealed = seal_control(&seal, control).unwrap();
        let tid = sealed.manifest.unverified().transfer_id;
        let length = sealed.head.len() as u64;
        match self {
            Way::Iroh(transport, a_id) => {
                let header = ObjectHeader {
                    transfer_id: tid,
                    n: 0,
                    length,
                    ..ObjectHeader::default()
                };
                let to = EndpointAddr::from_parts(*a_id, []);
                transport
                    .send_object(to, &header, Cursor::new(sealed.head))
                    .await
                    .unwrap();
            }
            Way::Pipe(client, _) => {
                let mailbox = card.relays[0].mailbox;
                let body = Cursor::new(sealed.head);
                client
                    .send_object(&mailbox, &tid, 0, &token, length, body)
                    .await
                    .unwrap();
            }
        }
    }
}

fn ack(transfer: Id16, manifest_hash: Hash32) -> Vec<u8> {
    Ack {
        transfer,
        manifest_hash,
        received: now(),
        receipt: None,
        ext: Ext::default(),
    }
    .encode()
}

/// Runs `send` of a small file from `a`, in the background.
fn spawn_send(
    a: &Path,
    file: &Path,
    via: &'static str,
    retry_for: &'static str,
) -> tokio::task::JoinHandle<(bool, String, String)> {
    let (a, file) = (a.to_owned(), file.to_str().unwrap().to_owned());
    std::fs::write(&file, b"hello").unwrap();
    tokio::spawn(async move {
        let args = [
            "send",
            &file,
            "--to",
            "b",
            "--via",
            via,
            "--retry-for",
            retry_for,
        ];
        run(&a, &args).await
    })
}

/// A wrong `ack` is ignored, a `chunk-retry` brings the chunk again and the right `ack` ends the send.
async fn confirmed_after_a_retry(via: &'static str) {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    let mut way = if via == "direct" {
        iroh_way(&a, &b).await
    } else {
        pipe_way(&b, &relay).await
    };
    let sending = spawn_send(&a, &tmp.path().join("note.txt"), via, "30");
    let exchange = async {
        let (n, head) = way.next().await;
        assert_eq!(n, 0);
        let (chunk_n, chunk) = way.next().await;
        assert_eq!(chunk_n, 1);
        let (tid, hash) = open_head(&b, &head);
        way.answer(&b, ack(tid, [0; 32])).await;
        let retry = ChunkRetry {
            transfer: tid,
            chunks: vec![1],
            attempt: 1,
            ext: Ext::default(),
        };
        way.answer(&b, retry.encode()).await;
        assert_eq!(way.next().await, (1, chunk));
        way.answer(&b, ack(tid, hash)).await;
    };
    timeout(Duration::from_secs(30), exchange).await.unwrap();
    let (ok, out, err) = sending.await.unwrap();
    assert!(ok, "{err}");
    let sent: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(sent["confirmed"], true, "{sent}");
    assert_eq!(std::fs::read_dir(a.join("outgoing")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ack_over_iroh_confirms_the_send() {
    confirmed_after_a_retry("direct").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ack_over_the_pipe_confirms_the_send() {
    confirmed_after_a_retry("relay").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_ack_the_send_fails_and_stays_stored() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    let mut way = iroh_way(&a, &b).await;
    let sending = spawn_send(&a, &tmp.path().join("note.txt"), "direct", "3");
    let take = async {
        loop {
            way.next().await;
        }
    };
    let (ok, _out, err) = tokio::select! {
        done = sending => done.unwrap(),
        () = take => unreachable!(),
    };
    assert!(!ok, "{err}");
    assert!(err.contains("did not confirm"), "{err}");
    assert!(err.contains("--resume"), "{err}");
    assert_eq!(std::fs::read_dir(a.join("outgoing")).unwrap().count(), 1);
}
