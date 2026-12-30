//! A device that starts without a network gets its relay once there is one, without another start.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{device_at, opened, relay_behind, relay_on};
use hf_core::api::{Event, PairingStep, RelayConfig};
use hf_proto::pairing::Invite;
use homeflight_lib::commands::pairing::{By, PairStart};
use homeflight_lib::state::AppState;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, timeout};

/// An app that has no relay, and the address where nobody answers yet.
async fn alone(homes: &TempDir) -> (AppState, std::net::SocketAddr) {
    let place = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = place.local_addr().unwrap();
    let mut app = device_at(homes, "a");
    app.relay = RelayConfig {
        url: format!("http://{at}"),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    (app, at)
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_a_device_says_there_is_no_network_and_works_once_there_is() {
    let homes = TempDir::new().unwrap();
    let (app, at) = alone(&homes).await;
    let start = || app.pair_start(PairStart::InviteOwnCode);
    assert_eq!(start().await.unwrap_err().code, "offline");
    relay_on(TcpListener::bind(at).await.unwrap());
    start().await.unwrap();
    assert!(app.device().unwrap().relay_url.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_relay_is_tried_until_it_answers() {
    let homes = TempDir::new().unwrap();
    let (app, at) = alone(&homes).await;
    let app = Arc::new(app);
    let trying = Arc::clone(&app);
    let trying = tokio::spawn(async move { trying.keep_registering().await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(app.device().unwrap().relay_url.is_none());
    relay_on(TcpListener::bind(at).await.unwrap());
    timeout(Duration::from_secs(15), trying)
        .await
        .unwrap()
        .unwrap();
    assert!(app.device().unwrap().relay_url.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_look_at_the_network_tries_at_once() {
    let homes = TempDir::new().unwrap();
    let (app, at) = alone(&homes).await;
    let app = Arc::new(app);
    let core = app.core().unwrap();
    core.start().await;
    let trying = Arc::clone(&app);
    let trying = tokio::spawn(async move { trying.keep_registering().await });
    // After the tries at 0, 2 and 6 s the next one is at 14 s.
    tokio::time::sleep(Duration::from_secs(7)).await;
    relay_on(TcpListener::bind(at).await.unwrap());
    // What a change of network and the end of a sleep do too.
    core.start().await;
    let soon = timeout(Duration::from_secs(4), trying).await;
    app.close().await;
    soon.unwrap().unwrap();
}

/// The relay in the link of the own code or of the invitation that `start` makes.
async fn invited_to(
    app: &AppState,
    events: &mut UnboundedReceiver<Event>,
    start: PairStart,
) -> String {
    let id = app.pair_start(start).await.unwrap();
    // What the cancelled one before still says is not this one's.
    let shown = async {
        loop {
            match events.recv().await.unwrap() {
                Event::Pairing {
                    id: of,
                    step: PairingStep::ShowLink(link),
                } if of == id => return link,
                _ => {}
            }
        }
    };
    let link = timeout(Duration::from_secs(20), shown).await.unwrap();
    app.pair_cancel(&id).unwrap();
    Invite::from_link(&link).unwrap().relay
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_shown_after_choosing_ones_own_relay_carries_it() {
    let homes = TempDir::new().unwrap();
    let listener = || TcpListener::bind("127.0.0.1:0");
    let usual = relay_on(listener().await.unwrap());
    let own = relay_on(listener().await.unwrap());
    let (mut app, mut events) = opened(&homes, "a");
    app.relay = RelayConfig {
        url: usual.clone(),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    // The first start registers with the usual one by itself.
    app.keep_registering().await;
    let person = || PairStart::InvitePerson {
        by: By::Link,
        folder: None,
        name_hint: "Ana".to_owned(),
    };
    assert_eq!(invited_to(&app, &mut events, person()).await, usual);
    let chosen = serde_json::json!({ "url": own, "dev": true });
    app.set_relay(serde_json::from_value(chosen).unwrap())
        .await
        .unwrap();
    for start in [person(), PairStart::InviteOwnQr] {
        assert_eq!(invited_to(&app, &mut events, start).await, own);
    }
    // And what registers by itself leaves it: also on the next start.
    app.keep_registering().await;
    assert_eq!(app.device().unwrap().relay_url, Some(own));
}

/// The way to `relay`, where whatever it says takes 14 s: less than any step waits.
async fn drags(relay: std::net::SocketAddr) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(async move {
                let server = TcpStream::connect(relay).await.unwrap();
                let (mut asks, mut hears) = client.into_split();
                let (mut says, mut takes) = server.into_split();
                let up = tokio::io::copy(&mut asks, &mut takes);
                let down = async {
                    let mut said = [0u8; 16384];
                    while let Ok(n @ 1..) = says.read(&mut said).await {
                        tokio::time::sleep(Duration::from_secs(14)).await;
                        if hears.write_all(&said[..n]).await.is_err() {
                            break;
                        }
                    }
                };
                let _ = tokio::join!(up, down);
            });
        }
    });
    url
}

/// The clock runs by itself while everybody waits.
#[tokio::test(start_paused = true)]
async fn a_try_of_ones_own_relay_ends_and_leaves_the_one_before() {
    let homes = TempDir::new().unwrap();
    let listener = || TcpListener::bind("127.0.0.1:0");
    let usual = relay_on(listener().await.unwrap());
    let own = listener().await.unwrap();
    let slow = drags(own.local_addr().unwrap()).await;
    relay_behind(own, slow.clone());
    let app = device_at(&homes, "a");
    let set = |url: &str| {
        let relay = serde_json::json!({ "url": url, "dev": true });
        app.set_relay(serde_json::from_value(relay).unwrap())
    };
    set(&usual).await.unwrap();
    let start = Instant::now();
    assert_eq!(set(&slow).await.unwrap_err().code, "offline");
    let took = start.elapsed();
    assert!(took <= Duration::from_secs(31), "{took:?}");
    assert!(took >= Duration::from_secs(29), "{took:?}");
    assert_eq!(app.device().unwrap().relay_url, Some(usual));
}
