//! What hf-push keeps of a push token goes when it no longer counts, with no other request coming in.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use hf_proto::push::PushOutcome;
use support::*;
use tokio::net::TcpListener;

#[tokio::test]
async fn a_running_service_deletes_by_itself_the_hash_of_a_token_used_an_hour_ago() {
    let (_fake, addr) = fake_provider().await;
    let service = Arc::new(service(addr, None));
    let hour_ago = now() - 3601;
    let old = body(1, "ab12", relation(1, 1), hour_ago, now() + 3600);
    let old = request(&[1], &old, Some([1; 16]));
    assert_eq!(service.handle(&old, hour_ago).await, PushOutcome::Sent);
    let new = good(1, "ab13");
    assert_eq!(service.handle(&new, now()).await, PushOutcome::Sent);
    assert_eq!(service.limiter.len(), 4);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let running = tokio::spawn(hf_push::serve(
        listener,
        service.clone(),
        std::future::pending(),
    ));
    for _ in 0..100 {
        if service.limiter.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(service.limiter.len(), 2, "only the push that still counts");
    running.abort();
}
