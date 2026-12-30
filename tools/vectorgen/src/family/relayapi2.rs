//! Vectors: relayapi2.

use crate::prelude::*;

pub fn run(
    g: &Gen,
    init: &super::init::Init,
    manifest: &super::manifest::Manifest,
    relayapi: &super::relayapi::Relayapi,
    transfer: &super::transfer::Transfer,
    wake: &super::wake::Wake,
) {
    let mut v = relayapi.v.clone();
    run_1(init, manifest, wake, &mut v);
    run_2(init, manifest, transfer, wake, &mut v);
    run_3(&mut v);
    run_4(g, &v);
}

fn run_1(
    init: &super::init::Init,
    manifest: &super::manifest::Manifest,
    wake: &super::wake::Wake,
    v: &mut Vec<Value>,
) {
    let head3 = manifest.head3.clone();
    let relay_tok = init.relay_tok;
    let tokens = wake.tokens.clone();
    let watch = m(vec![
        (1, u(NOW + 7 * DAY)),
        (2, C::Raw(tokens[1].clone())),
        (3, b(&head3)),
    ])
    .enc();
    v.push(ok(
        "watch-request",
        "watch with a self wake token and a notice (§8.7)",
        json!({}),
        Some("watch-request"),
        Some(&watch),
        json!({}),
    ));
    v.push(ok(
        "watch-created",
        "watch created (§8.7)",
        json!({}),
        Some("watch-created"),
        Some(&m(vec![(1, b(&rnd16("watch 1"))), (2, u(NOW + 7 * DAY))]).enc()),
        json!({}),
    ));
    let wake = m(vec![(1, C::Raw(tokens[0].clone())), (2, b(&head3))]).enc();
    v.push(ok(
        "wake-request",
        "wake with a relation token and a wake-notice head (§8.8)",
        json!({"HF-Token": b64(&relay_tok)}),
        Some("wake-request"),
        Some(&wake),
        json!({}),
    ));
    let big_notice = m(vec![
        (1, C::Raw(tokens[0].clone())),
        (2, b(&vec![0u8; 2701])),
    ])
    .enc();
    v.push(bad(
        "wake-request-notice-2701",
        "wake with a 2701-byte notice (§8.8, §13)",
        json!({}),
        Some("wake-request"),
        Some(&big_notice),
        "bad-request",
    ));
}

fn run_2(
    init: &super::init::Init,
    manifest: &super::manifest::Manifest,
    transfer: &super::transfer::Transfer,
    wake: &super::wake::Wake,
    v: &mut Vec<Value>,
) {
    let chunk1 = transfer.chunk1.clone();
    let head1 = transfer.head1.clone();
    let head3 = manifest.head3.clone();
    let mbid_b = init.mbid_b;
    let tid = transfer.tid;
    let tokens = wake.tokens.clone();
    v.push(ok(
        "push-request",
        "hf-relay to hf-push for a wake (§11.3)",
        json!({}),
        Some("push-request"),
        Some(
            &m(vec![
                (1, C::Raw(tokens[0].clone())),
                (2, b(&head3)),
                (3, b(&mbid_b)),
            ])
            .enc(),
        ),
        json!({}),
    ));
    v.push(ok(
        "push-result",
        "outcome 1 sent (§11.3)",
        json!({}),
        Some("push-result"),
        Some(&m(vec![(1, u(1))]).enc()),
        json!({}),
    ));
    v.push(ok(
        "mailbox-list",
        "server mailbox listing (§8.10)",
        json!({}),
        Some("mailbox-list"),
        Some(
            &C::A(vec![m(vec![
                (1, b(&tid)),
                (2, u(2)),
                (3, u((head1.len() + chunk1.len()) as u64)),
                (4, u(NOW + DAY)),
            ])])
            .enc(),
        ),
        json!({}),
    ));
}

fn run_3(v: &mut Vec<Value>) {
    v.push(ok(
        "presence-header",
        "HF-Quota-Status of a 200 presence answer (§8.11)",
        json!({"tier": 1, "left": 150_000_000u64, "resets": NOW + DAY}),
        None,
        None,
        json!({"HF-Quota-Status": format!("1,150000000,{}", NOW + DAY)}),
    ));
    let pow_bad = m(vec![
        (1, u(1)),
        (2, u(4096)),
        (3, u(1)),
        (4, u(1)),
        (5, u(13)),
    ])
    .enc();
    v.push(bad(
        "pow-params-bits-13",
        "pow parameters asking for 13 bits (§8.5 rule 3)",
        json!({}),
        Some("pow-params"),
        Some(&pow_bad),
        "relay unavailable",
    ));
    let pow_mem = m(vec![
        (1, u(1)),
        (2, u(65537)),
        (3, u(1)),
        (4, u(1)),
        (5, u(7)),
    ])
    .enc();
    v.push(bad(
        "pow-params-memory",
        "pow parameters asking for 65537 KiB (§8.5 rule 3)",
        json!({}),
        Some("pow-params"),
        Some(&pow_mem),
        "relay unavailable",
    ));
}

fn run_4(g: &Gen, v: &[Value]) {
    g.write(
        "relay-api",
        "wire.md §8, §11.3, §12",
        "Relay API bodies and headers.",
        v,
    );
}
