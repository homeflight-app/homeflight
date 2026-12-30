//! Vectors: relayapi.

use crate::prelude::*;

pub struct Relayapi {
    pub pow_nonce: [u8; 16],
    pub v: Vec<Value>,
}

pub fn run(
    init: &super::init::Init,
    manifest: &super::manifest::Manifest,
    relaystruct: &super::relaystruct::Relaystruct,
    transfer: &super::transfer::Transfer,
) -> Relayapi {
    let mut v = Vec::new();
    run_1(init, relaystruct, &mut v);
    run_2(init, relaystruct, &mut v);
    run_3(init, &mut v);
    run_4(init, manifest, transfer, &mut v);
    run_5(&mut v);
    run_6(&mut v);
    let pow_nonce = pow_search(&pk(&init.mb_b), &relaystruct.regchal, 7);
    Relayapi { pow_nonce, v }
}

fn run_1(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    let mb_b = init.mb_b.clone();
    let owner_tbs = relaystruct.owner_tbs.clone();
    let pipe_path = relaystruct.pipe_path.clone();
    let sk_push = relaystruct.sk_push.clone();
    // ===== Relay API bodies =====
    let caps = m(vec![
        (1, C::A(vec![u(1)])),
        (2, C::Bool(false)),
        (
            3,
            m(vec![
                (1, u(1)),
                (2, u(4096)),
                (3, u(1)),
                (4, u(1)),
                (5, u(7)),
            ]),
        ),
        (4, sk_push.c()),
        (6, m(vec![(1, u(50)), (2, u(200_000_000))])),
        (7, t("https://iroh.relay.example.org")),
    ]);
    v.push(ok(
        "capabilities",
        "GET /v1/capabilities body (§8.13)",
        json!({}),
        Some("capabilities"),
        Some(&caps.enc()),
        json!({}),
    ));
    let osig = sign(&mb_b, "homeflight/v1/relay-request", &owner_tbs);
    v.push(ok("owner-request-pipe-get", "owner request headers of a pipe GET (§8.3)",
        json!({"method": "GET", "path": pipe_path, "origin": ORIGIN, "time": NOW, "body": ""}), None, None,
        json!({"owner_request_tbs": h(&owner_tbs), "HF-Key": b64(&pk(&mb_b)), "HF-Time": NOW.to_string(), "HF-Sig": b64(&osig)})));
}

fn run_2(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    let hello_tbs = relaystruct.hello_tbs.clone();
    let mb_b = init.mb_b.clone();
    let node_b = init.node_b.clone();
    let nonce32 = relaystruct.nonce32;
    let regchal = relaystruct.regchal;
    let tok_hash = init.tok_hash;
    v.push(bad(
        "owner-request-clock",
        "the same request checked 61 s later (§8.3)",
        json!({"now": NOW + 61}),
        None,
        None,
        "auth-failed",
    ));
    let lmsg = |ty: u64, body: C| C::A(vec![u(ty), body]).enc();
    let challenge = m(vec![(1, b(&nonce32)), (2, u(NOW)), (3, b(&regchal))]);
    v.push(ok(
        "live-challenge",
        "challenge (§8.4)",
        json!({}),
        Some("live-to-client"),
        Some(&lmsg(1, challenge)),
        json!({}),
    ));
    let pow_nonce = pow_search(&pk(&mb_b), &regchal, 7);
    let hello = m(vec![
        (1, b(&pk(&mb_b))),
        (2, b(&sign(&mb_b, "homeflight/v1/live-hello", &hello_tbs))),
        (3, b(&pk(&node_b))),
        (4, m(vec![(1, b(&regchal)), (2, b(&pow_nonce))])),
        (6, C::A(vec![b(&tok_hash)])),
        (7, b(&sign(&node_b, "homeflight/v1/node-proof", &hello_tbs))),
    ]);
    v.push(ok(
        "live-hello",
        "hello with proof of work and one token hash (§8.4 rule 2)",
        json!({"nonce": h(&nonce32)}),
        Some("live-to-relay"),
        Some(&lmsg(2, hello.clone())),
        json!({"live_hello_tbs": h(&hello_tbs)}),
    ));
    let hello_bad = with(
        &hello,
        vec![(2, b(&sign(&mb_b, "homeflight/v1/node-proof", &hello_tbs)))],
    );
    v.push(bad(
        "live-hello-wrong-domain",
        "hello whose key 2 was signed with domain homeflight/v1/node-proof (§8.4 rule 2)",
        json!({}),
        Some("live-to-relay"),
        Some(&lmsg(2, hello_bad)),
        "auth-failed",
    ));
}

fn run_3(init: &super::init::Init, v: &mut Vec<Value>) {
    let tok_hash = init.tok_hash;
    let lmsg = |ty: u64, body: C| C::A(vec![u(ty), body]).enc();
    let qstatus = m(vec![
        (1, u(1)),
        (2, u(0)),
        (3, u(200_000_000)),
        (4, u(NOW + DAY)),
    ]);
    v.push(ok(
        "live-welcome",
        "welcome with the quota status (§8.4)",
        json!({}),
        Some("live-to-client"),
        Some(&lmsg(3, m(vec![(2, qstatus.clone())]))),
        json!({}),
    ));
    v.push(ok(
        "live-tokens",
        "tokens message (§8.4)",
        json!({}),
        Some("live-to-relay"),
        Some(&lmsg(
            4,
            m(vec![(1, C::A(vec![b(&tok_hash)])), (2, C::A(vec![]))]),
        )),
        json!({}),
    ));
    let too_many = m(vec![
        (
            1,
            C::A((0..1025u32).map(|i| b(&hash(&i.to_be_bytes()))).collect()),
        ),
        (2, C::A(vec![])),
    ]);
    v.push(bad(
        "live-tokens-1025",
        "tokens message adding 1025 hashes (§8.4 rule 7)",
        json!({}),
        Some("live-to-relay"),
        Some(&lmsg(4, too_many)),
        "bad-request",
    ));
}

fn run_4(
    init: &super::init::Init,
    manifest: &super::manifest::Manifest,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) {
    let chunk1 = transfer.chunk1.clone();
    let dev_b = init.dev_b;
    let head2 = manifest.head2.clone();
    let tid = transfer.tid;
    let tok_hash = init.tok_hash;
    let lmsg = |ty: u64, body: C| C::A(vec![u(ty), body]).enc();
    v.push(ok(
        "live-pipe-offer",
        "pipe-offer for chunk 1 of transfer 1 (§8.6)",
        json!({}),
        Some("live-to-client"),
        Some(&lmsg(
            5,
            m(vec![
                (1, b(&tid)),
                (2, u(1)),
                (3, u(chunk1.len() as u64)),
                (4, b(&tok_hash)),
            ]),
        )),
        json!({}),
    ));
    v.push(ok(
        "live-query",
        "card query about B (§8.9)",
        json!({}),
        Some("live-to-client"),
        Some(&lmsg(
            6,
            m(vec![
                (1, u(7)),
                (2, u(2)),
                (3, b(&tok_hash)),
                (4, b(&dev_b)),
            ]),
        )),
        json!({}),
    ));
    v.push(ok(
        "live-query-reply",
        "query reply carrying a kind-2 head (§8.9)",
        json!({}),
        Some("live-to-relay"),
        Some(&lmsg(7, m(vec![(1, u(7)), (2, b(&head2))]))),
        json!({}),
    ));
}

fn run_5(v: &mut Vec<Value>) {
    let lmsg = |ty: u64, body: C| C::A(vec![u(ty), body]).enc();
    let qstatus = m(vec![
        (1, u(1)),
        (2, u(0)),
        (3, u(200_000_000)),
        (4, u(NOW + DAY)),
    ]);
    v.push(ok(
        "live-quota-status",
        "quota status (§8.4)",
        json!({}),
        Some("live-to-client"),
        Some(&lmsg(11, qstatus)),
        json!({}),
    ));
}

fn run_6(v: &mut Vec<Value>) {
    let lmsg = |ty: u64, body: C| C::A(vec![u(ty), body]).enc();
    v.push(ok(
        "live-error",
        "error pow-required (§8.4 rule 3)",
        json!({}),
        Some("live-to-client"),
        Some(&lmsg(12, m(vec![(1, u(10))]))),
        json!({}),
    ));
    v.push(ok(
        "relay-error-auth",
        "relay-error auth-failed with the relay time (§8.3, §12)",
        json!({}),
        Some("relay-error"),
        Some(&m(vec![(1, u(4)), (3, u(NOW))]).enc()),
        json!({}),
    ));
}
