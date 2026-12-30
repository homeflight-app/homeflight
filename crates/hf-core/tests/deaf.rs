//! A device that stays connected by the direct path and stops reading: the send goes on by the relay pipe.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{fake_receiver, needs_multicast, paired_cores};
use hf_core::report::Report;
use hf_core::send::{SendRequest, Via, send};
use hf_core::state::Home;

struct Quiet;

impl Report for Quiet {
    fn say(&self, _: &str) {}
    fn result(&self, _: &serde_json::Value, _: &str) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_leaves_a_direct_path_where_nobody_reads() {
    if !needs_multicast("a_send_leaves_a_direct_path_where_nobody_reads").await {
        return;
    }
    let (_a, _b, relay) = paired_cores().await;
    let homes = relay.homes.path();
    let (state, mut pipe) = fake_receiver(&homes.join("b")).await;
    // It answers on the network, and nobody ever takes what comes.
    let direct = hf_core::net::bind(&state).await.unwrap();
    let file = homes.join("big");
    std::fs::write(&file, vec![7; 16 << 20]).unwrap();
    let home = Home::open(Some(homes.join("a")));
    let sending = Box::pin(async move {
        let request = SendRequest {
            paths: vec![file],
            to: Some("b".into()),
            folder: None,
            via: Via::Auto,
            resume: None,
            retry_for: 10,
        };
        let _ = Box::pin(send(&home, &Quiet, request)).await;
    });
    let mut bytes = Vec::new();
    let taking = async {
        loop {
            let (_, n) = pipe.next(&mut bytes).await.unwrap();
            if n > 0 {
                return n;
            }
        }
    };
    let taken = tokio::time::timeout(Duration::from_mins(1), async {
        tokio::select! {
            n = taking => n,
            () = sending => panic!("the send ended"),
        }
    });
    let taken = taken.await;
    assert_eq!(taken.expect("no chunk came by the pipe"), 1);
    let direct = direct.path_stats();
    assert_eq!(direct.direct_objects, 0, "{direct:?}");
}
