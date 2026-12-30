//! Neither a request body nor a token is ever logged, with the log setup of the binary.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex};

use support::*;
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

#[tokio::test]
async fn logs_hold_no_body_and_no_token() {
    let capture = Capture::default();
    let _guard = tracing::subscriber::set_default(hf_push::log_subscriber(capture.clone()));
    tracing::debug!(target: "reqwest", "debug-line-dropped");
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.status.lock().unwrap() = 500;
    let mut req = good(1, "deadbeefcafe0123");
    req.notice = Some(b"notice-bytes-secret".to_vec());
    post(&url, &req).await;
    post(&url, &good(2, "fcm-registration-token")).await;
    let logged = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("push"), "something is logged: {logged}");
    assert!(
        logged.contains("apns refused"),
        "provider status is logged: {logged}"
    );
    assert!(!logged.contains("debug-line-dropped"), "nothing below INFO");
    let body_hex = hex::encode(req.encode());
    for secret in [
        "deadbeefcafe0123",
        "fcm-registration-token",
        "notice-bytes-secret",
        "app.topic",
        &body_hex[..40],
        &hf_proto::pairing::base64url(&req.token.sealed)[..30],
    ] {
        assert!(!logged.contains(secret), "{secret} was logged");
    }
}
