use std::net::Shutdown;

use futures_util::{SinkExt, StreamExt};
use hf_pairing::{Join, Reason, Relation, Rendezvous};
use hf_proto::pairing::PairCode;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::*;
use crate::card::{local, tests::state_at};
use crate::state::Home;

/// An inviter of a person and its guest, by code.
fn sessions(used: &mut Used) -> (PairingSession, PairingSession) {
    let me = || local(&state_at(now()), now()).unwrap();
    let code = "123 456 789";
    let by = Rendezvous::Code(PairCode::parse(code).unwrap());
    let (host, _) = PairingSession::invite_person(me(), by, None, now()).unwrap();
    let relation = Relation::Person;
    let join = Join::Code { code, relation };
    let (guest, _) = PairingSession::join(me(), join, now(), used).unwrap();
    (host, guest)
}

/// This side's channel, its socket to cut it by, and the relay's end.
async fn channel() -> (Ws, std::net::TcpStream, WebSocketStream<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    stream.set_nonblocking(true).unwrap();
    let cut = stream.try_clone().unwrap();
    let stream = MaybeTlsStream::Plain(TcpStream::from_std(stream).unwrap());
    let ws = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
    let far = listener.accept().await.unwrap().0;
    let far = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
    (ws, cut, far)
}

/// What `step` sends, as the relay passes it on.
fn frames(step: &Step) -> Vec<Message> {
    let frame = |msg: &PairMsg| PairRelayFrame::Peer(msg.encode()).encode();
    let frames = step.send.iter().map(frame);
    frames.map(|bytes| Message::Binary(bytes.into())).collect()
}

/// How a pairing ends for one whose user answers `mine` when nothing can be sent any more, while the
/// `declined` of the peer, if it `declines`, is still to be read. The inviter's side or the guest's.
async fn ended(inviter: bool, mine: bool, declines: bool) -> Reason {
    let homes = tempfile::TempDir::new().unwrap();
    let used = |name: &str| Home::open(Some(homes.path().join(name))).used();
    std::fs::create_dir(homes.path().join("a")).unwrap();
    std::fs::create_dir(homes.path().join("b")).unwrap();
    let (a_used, mut b_used) = (used("a"), used("b"));
    let (host, guest) = sessions(&mut b_used);
    let (mut ours, mut peer) = if inviter {
        (host, guest)
    } else {
        (guest, host)
    };

    let (ws, cut, mut far) = channel().await;
    let first = ours.peer_joined(now(), &a_used);
    let (shown, mut steps) = mpsc::unbounded_channel();
    let show = move |step| drop(shown.send(step));
    let (confirm, answer) = oneshot::channel();
    let answer = std::sync::Mutex::new(Some(answer));
    let ask = move |_| answer.lock().unwrap().take().unwrap();
    let pumped = async move { pump(ws, &mut ours, a_used, first, true, show, ask).await };
    let pumped = tokio::spawn(pumped);
    let mut step = peer.peer_joined(now(), &b_used);
    let mut asked = false;
    loop {
        asked |= step
            .events
            .iter()
            .any(|e| matches!(e, Event::NeedConfirm { .. }));
        for frame in frames(&step) {
            far.send(frame).await.unwrap();
        }
        if asked && !steps.is_empty() {
            break;
        }
        let next = tokio::time::timeout(Duration::from_millis(200), far.next()).await;
        step = match next {
            Ok(bytes) => {
                let msg = PairMsg::decode(&bytes.unwrap().unwrap().into_data()).unwrap();
                peer.handle(&msg, now(), &mut b_used)
            }
            Err(_) => Step::default(),
        };
    }
    assert!(matches!(
        steps.recv().await,
        Some(PairingStep::Emojis { .. })
    ));
    cut.shutdown(Shutdown::Write).unwrap();
    confirm.send(mine).unwrap();
    // The send has failed by now.
    tokio::time::sleep(Duration::from_millis(100)).await;
    if declines {
        for frame in frames(&peer.confirm(false, now())) {
            let _ = far.send(frame).await;
        }
    }
    match pumped.await.unwrap() {
        Err(Error::Pair(reason)) => reason,
        other => panic!("{:?}", other.map(|_| "paired")),
    }
}

#[tokio::test]
async fn the_peers_no_is_heard_when_nothing_can_be_sent() {
    for inviter in [true, false] {
        assert_eq!(ended(inviter, true, true).await, Reason::PeerDeclined);
    }
}

#[tokio::test]
async fn the_users_own_no_stays_a_no_when_it_cannot_be_sent() {
    for inviter in [true, false] {
        assert_eq!(ended(inviter, false, false).await, Reason::Declined);
    }
}

/// A connection that died with nobody told: the one who joins does not wait for ever.
#[tokio::test]
async fn a_relay_that_says_nothing_ends_the_wait_for_the_peer() {
    let (mut ws, _cut, _far) = channel().await;
    tokio::time::pause();
    let hour = Duration::from_hours(1);
    let waited = tokio::time::timeout(hour, crate::channel::wait_peer(&mut ws)).await;
    assert!(matches!(waited, Ok(Err(Error::Pair(Reason::Timeout)))));
}
