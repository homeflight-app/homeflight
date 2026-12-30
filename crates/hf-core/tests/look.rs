//! `Core::start` on a service that runs already: the app came to the front, or the phone has a network again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use common::paired_cores;
use hf_core::api::Core;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::time::{sleep, timeout};

async fn relay_is(core: &Core, up: bool) {
    while core.diagnostics().relay_connected != up {
        sleep(Duration::from_millis(20)).await;
    }
}

/// In the relay's place, ends each connection until `tries` of them were for the live one.
async fn refuse(addr: SocketAddr, mut tries: u8) {
    let place = TcpListener::from_std(common::bind::retrying(addr)).unwrap();
    while tries > 0 {
        let (mut stream, _) = place.accept().await.unwrap();
        let mut asked = [0; 64];
        let n = stream.read(&mut asked).await.unwrap_or(0);
        tries -= u8::from(asked[..n].starts_with(b"GET /v1/live"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_start_finds_the_relay_that_is_back() {
    let (a, _b, mut relay) = paired_cores().await;
    a.start().await;
    timeout(Duration::from_secs(10), relay_is(&a, true))
        .await
        .unwrap();
    relay.server.stop();
    timeout(Duration::from_secs(10), relay_is(&a, false))
        .await
        .unwrap();
    // The pause after the third try is 4 s at least: nothing but the start ends it sooner.
    refuse(relay.server.addr, 3).await;
    relay.server.restart();
    a.start().await;
    let back = timeout(Duration::from_secs(2), relay_is(&a, true)).await;
    a.stop().await;
    back.expect("connected again");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shell_hears_each_look_also_one_before_it_waits() {
    let (a, _b, _relay) = paired_cores().await;
    a.start().await;
    let looks = a.looks();
    let looked = looks.notified();
    a.start().await;
    let heard = timeout(Duration::from_secs(5), looked).await;
    a.stop().await;
    heard.expect("told of the second start");
}
