//! Vectors: wake.

use crate::prelude::*;

pub struct Wake {
    pub rel_id: [u8; 16],
    pub tokens: Vec<Vec<u8>>,
}

pub fn run(
    g: &Gen,
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
) -> Wake {
    let mut v = Vec::new();
    let tokens = run_1(g, init, &mut v);
    run_2(init, &tokens, &mut v);
    run_3(g, init, relaystruct, &mut v);
    let rel_id = rnd16("relation A-B");
    Wake { rel_id, tokens }
}

fn run_1(g: &Gen, init: &super::init::Init, v: &mut Vec<Value>) -> Vec<Vec<u8>> {
    let mbid_b = init.mbid_b;
    let push_x = &init.push_x;
    // ===== Wake token sealed box =====
    let rel_id = rnd16("relation A-B");
    let wb_rel = m(vec![
        (1, u(2)),
        (2, t("fcm-registration-token-example")),
        (3, t("homeflight-example")),
        (4, u(1)),
        (5, b(&mbid_b)),
        (6, u(NOW + DAY)),
        (7, b(&rel_id)),
        (8, u(NOW)),
    ]);
    let wb_self = m(vec![
        (1, u(1)),
        (2, t(&"ab".repeat(32))),
        (3, t("app.homeflight.example")),
        (4, u(1)),
        (6, u(NOW + 7 * DAY)),
        (8, u(NOW)),
        (9, C::Bool(true)),
    ]);
    let mut tokens = Vec::new();
    for (name, wb, exp) in [
        ("relation", &wb_rel, NOW + DAY),
        ("self", &wb_self, NOW + 7 * DAY),
    ] {
        let pt = wb.enc();
        let ct = g.seal(&format!("wake-{name}"), push_x, &pt);
        let wt = m(vec![(1, u(1)), (2, u(exp)), (3, b(&ct))]).enc();
        assert!(wt.len() <= 1024);
        v.push(parts(ok(&format!("wake-token-{name}"), &format!("{name} wake token sealed to hf-push key 1 (§11.2)"),
            json!({"hf_push_key_id": 1, "hf_push_recipient": push_x.public}), Some("wake-token"), Some(&wt),
            json!({"wake_body": h(&pt), "age_object": h(&ct), "age_identity": push_x.secret, "length": wt.len()})),
            &[("wake-body", &pt)]));
        tokens.push(wt);
    }
    let both = with(&wb_self, vec![(5, b(&mbid_b)), (7, b(&rel_id))]).enc();
    v.push(bad(
        "wake-body-both-scopes",
        "wake-body with key 9 and keys 5 and 7: not a valid wake-body, outcome 4 before any other check (§11.2 rule 1, §11.3 rule 1)",
        json!({}),
        Some("wake-body"),
        Some(&both),
        "outcome 4",
    ));
    tokens
}

fn run_2(init: &super::init::Init, tokens: &[Vec<u8>], v: &mut Vec<Value>) {
    let mb_d = init.mb_d.clone();
    let mbid_b = init.mbid_b;
    let rel_id = rnd16("relation A-B");
    let wb_rel = m(vec![
        (1, u(2)),
        (2, t("fcm-registration-token-example")),
        (3, t("homeflight-example")),
        (4, u(1)),
        (5, b(&mbid_b)),
        (6, u(NOW + DAY)),
        (7, b(&rel_id)),
        (8, u(NOW)),
    ]);
    let long_rel = with(&wb_rel, vec![(6, u(NOW + DAY + 1))]).enc();
    v.push(bad(
        "relation-token-over-24h",
        "relation token whose expires is minted + 24 h + 1 s (§11.3 rule 1)",
        json!({"now": NOW}),
        Some("wake-body"),
        Some(&long_rel),
        "outcome 6",
    ));
    let old_rel = with(&wb_rel, vec![(6, u(NOW - DAY)), (8, u(NOW - 2 * DAY))]).enc();
    v.push(bad(
        "relation-token-minted-over-24h-ago",
        "relation token minted 48 h ago with expires = minted + 24 h, now passed: the outcome-6 checks pass, so outcome 2 (§11.3 rule 1)",
        json!({"now": NOW}),
        Some("wake-body"),
        Some(&old_rel),
        "outcome 2",
    ));
    let pr_self_mb = m(vec![(1, C::Raw(tokens[1].clone())), (3, b(&mbid_b))]).enc();
    v.push(bad(
        "self-token-with-mailbox",
        "push-request for a self token that names a mailbox (a wake, not a watch) (§11.3 rule 1)",
        json!({"now": NOW}),
        Some("push-request"),
        Some(&pr_self_mb),
        "outcome 6",
    ));
    let pr_rel_other = m(vec![
        (1, C::Raw(tokens[0].clone())),
        (3, b(&id16("mailbox id", &pk(&mb_d)))),
    ])
    .enc();
    v.push(bad(
        "relation-token-other-mailbox",
        "push-request whose mailbox is not the token's (§11.3 rule 1)",
        json!({"now": NOW}),
        Some("push-request"),
        Some(&pr_rel_other),
        "outcome 6",
    ));
}

fn run_3(
    g: &Gen,
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    let push_sign = init.push_sign.clone();
    let push_x = &init.push_x;
    let sk_push = relaystruct.sk_push.clone();
    let pk_long = Signed::new(
        &push_sign,
        "homeflight/v1/push-keys",
        &m(vec![
            (
                1,
                C::A(vec![m(vec![
                    (1, u(1)),
                    (2, t(&push_x.public)),
                    (3, u(NOW + 401 * DAY)),
                ])]),
            ),
            (2, u(NOW)),
        ]),
    );
    v.push(bad(
        "push-keys-not-after-401-days",
        "push key list with not after 401 days after issued (§11.1)",
        json!({"push_signing_pk": h(&pk(&push_sign))}),
        Some("signed-push-keys"),
        Some(&pk_long.enc),
        "rejected",
    ));
    v.push(ok(
        "signed-push-keys",
        "push key list of capabilities key 4 (§11.1)",
        json!({"push_signing_pk": h(&pk(&push_sign))}),
        Some("signed-push-keys"),
        Some(&sk_push.enc),
        json!({"signature": sig_out("homeflight/v1/push-keys", &push_sign, &sk_push)}),
    ));
    g.write(
        "wake-token",
        "wire.md §11",
        "Wake tokens sealed with age X25519 to hf-push, and the push key list.",
        v.clone(),
    );
}
