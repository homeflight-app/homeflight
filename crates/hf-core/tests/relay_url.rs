//! What is refused as a relay before anything is sent to it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use hf_core::channel::connect;
use hf_core::state::Relay;

async fn refused(url: &str) -> String {
    let relay = Relay {
        url: url.into(),
        ..Relay::default()
    };
    match connect(&relay, "/v1/pair").await {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    }
}

#[tokio::test]
async fn an_unencrypted_or_unreadable_relay_url_is_refused() {
    let plain = refused("http://127.0.0.1:9").await;
    assert!(plain.contains("needs --dev"), "{plain}");
    for url in ["127.0.0.1:9", "ftp://relay.example", ""] {
        let said = refused(url).await;
        assert!(said.starts_with("invalid relay URL"), "{url}: {said}");
    }
}
