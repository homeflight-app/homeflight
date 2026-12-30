//! Vectors: relaystruct.

use crate::prelude::*;

pub struct Relaystruct {
    pub hello_tbs: Vec<u8>,
    pub nonce32: [u8; 32],
    pub owner_tbs: Vec<u8>,
    pub pipe_path: String,
    pub regchal: [u8; 32],
    pub scard: Signed,
    pub sk_push: Signed,
}

pub fn run(
    init: &super::init::Init,
    resend: &super::resend::Resend,
    transfer: &super::transfer::Transfer,
) -> Relaystruct {
    let mb_b = init.mb_b.clone();
    let mbid_b = init.mbid_b;
    let node_b = init.node_b.clone();
    let tid = transfer.tid;
    // ===== Relay structures used by several families =====
    let nonce32 = seed("live nonce 1");
    let regchal = seed("registration challenge 1");
    let sk_push = push_keys(init);
    let scard = card(init, resend);
    let hello_tbs = C::A(vec![b(&nonce32), t(ORIGIN), b(&pk(&mb_b)), b(&pk(&node_b))]).enc();
    let req_body: &[u8] = b"";
    let pipe_path = format!("/v1/pipe/{}/{}/1", h(&mbid_b), h(&tid));
    let owner_tbs = C::A(vec![
        t("GET"),
        t(&pipe_path),
        t(ORIGIN),
        u(NOW),
        b(&hash(req_body)),
    ])
    .enc();

    Relaystruct {
        hello_tbs,
        nonce32,
        owner_tbs,
        pipe_path,
        regchal,
        scard,
        sk_push,
    }
}

fn push_keys(init: &super::init::Init) -> Signed {
    let push_x = &init.push_x;
    let push_sign = init.push_sign.clone();
    Signed::new(
        &push_sign,
        "homeflight/v1/push-keys",
        &m(vec![
            (
                1,
                C::A(vec![m(vec![
                    (1, u(1)),
                    (2, t(&push_x.public)),
                    (3, u(NOW + 365 * DAY)),
                ])]),
            ),
            (2, u(NOW)),
        ]),
    )
}

fn card(init: &super::init::Init, resend: &super::resend::Resend) -> Signed {
    let b1_created = init.b1_created;
    let id_b = init.id_b.clone();
    let mb_b = init.mb_b.clone();
    let mbid_b = init.mbid_b;
    let node_b = init.node_b.clone();
    let spo = resend.spo.clone();
    let card_b = m(vec![
        (1, b(&pk(&id_b))),
        (2, u(1)),
        (3, t("Zoë’s phone")),
        (4, u(6)),
        (5, C::A(vec![u(1), u(2), u(18), u(19)])),
        (6, u(2)),
        (7, u(50 * MIB)),
        (8, spo.c()),
        (9, m(vec![(1, b(&pk(&node_b))), (2, u(b1_created))])),
        (
            10,
            C::A(vec![m(vec![
                (1, t(ORIGIN)),
                (2, b(&mbid_b)),
                (3, b(&pk(&mb_b))),
            ])]),
        ),
        (13, u(NOW)),
    ]);
    Signed::new(&id_b, "homeflight/v1/card", &card_b)
}
