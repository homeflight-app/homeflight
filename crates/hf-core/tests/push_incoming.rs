//! What a phone does with a push (wire §11.4), and `receive_now`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "guardian_send/fake.rs"]
mod fake;
#[path = "push_incoming/held.rs"]
mod held;
#[path = "push_incoming/notice.rs"]
mod notice;
#[path = "push_incoming/receive.rs"]
mod receive;
