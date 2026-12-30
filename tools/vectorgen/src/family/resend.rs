//! Vectors: resend.

use crate::prelude::*;

pub struct Resend {
    pub spo: Signed,
}

pub fn run(g: &Gen, init: &super::init::Init, transfer: &super::transfer::Transfer) -> Resend {
    let mut v = Vec::new();
    run_1(g, init, transfer, &mut v);
    run_2(g, init, transfer, &mut v);
    let b1_created = init.b1_created;
    let id_b = init.id_b.clone();
    let pq_b1 = &init.pq_b1;
    let prekey_old = m(vec![
        (1, b(&pk(&id_b))),
        (2, u(b1_created)),
        (3, t(&pq_b1.public)),
    ]);
    let spo = Signed::new(&id_b, "homeflight/v1/prekey", &prekey_old);

    Resend { spo }
}

fn run_1(
    g: &Gen,
    init: &super::init::Init,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) {
    let b2_created = init.b2_created;
    let body = transfer.body.clone();
    let header = transfer.header.clone();
    let id_a = init.id_a.clone();
    let id_b = init.id_b.clone();
    let manifest = transfer.manifest.clone();
    let pq_b2 = &init.pq_b2;
    let tid = transfer.tid;
    // ===== Resend =====
    let prekey2 = m(vec![
        (1, b(&pk(&id_b))),
        (2, u(b2_created)),
        (3, t(&pq_b2.public)),
    ]);
    let sp2 = Signed::new(&id_b, "homeflight/v1/prekey", &prekey2);
    let rr = m(vec![(1, u(3)), (2, b(&tid)), (3, sp2.c()), (4, u(1))]).enc();
    v.push(parts(ok("resend-request", "B asks A to resend transfer 1 to its new prekey, resend number 1 (§4.7 rule 2)",
        json!({"transfer_id": h(&tid), "new_prekey_created": b2_created, "new_prekey": pq_b2.public}), Some("resend-request"), Some(&rr),
        json!({"prekey_signature": sig_out("homeflight/v1/prekey", &id_b, &sp2)})), &[("prekey", &sp2.body)]));
    let chunk1r = g.seal("chunk-1-resend", pq_b2, &body);
    let mr = with(
        &manifest,
        vec![
            (5, u(NOW + 3600)),
            (6, u(NOW + 3600 + 3 * DAY)),
            (7, u(1)),
            (8, u(b2_created)),
            (12, C::A(vec![b(&hash(&chunk1r))])),
        ],
    );
    let smr = Signed::new(&id_a, "homeflight/v1/manifest", &mr);
    let smr_pt = pad(&smr.enc);
    let smr_age = g.seal("manifest-1-resend", pq_b2, &smr_pt);
    let headerr = with(&header, vec![(4, u(b2_created))]);
    let rhead = m(vec![(1, headerr.clone()), (2, b(&smr_age))]).enc();
    v.push(parts(ok("resent-manifest", "A's resend 1 of transfer 1: same transfer id and sender tag, new prekey_created, re-sealed chunk (§4.7 rule 3)",
        json!({"now": NOW + 3600, "chunk_object_1": h(&chunk1r)}), Some("signed-manifest"), Some(&smr.enc),
        json!({"manifest_hash": h(&smr.hash()), "age_object": h(&smr_age), "age_identity": pq_b2.secret, "padded_plaintext": h(&smr_pt),
               "header": h(&headerr.enc()), "head": h(&rhead)})),
        &[("manifest", &smr.body), ("head", &rhead)]));
    let mr2 = with(&mr, vec![(7, u(2))]);
    let smr2 = Signed::new(&id_a, "homeflight/v1/manifest", &mr2);
    v.push(bad(
        "resend-number-not-requested",
        "repeated transfer id with resend 2 when B only asked for 1 (§4.7 rule 4)",
        json!({"requested": [1]}),
        Some("signed-manifest"),
        Some(&smr2.enc),
        "rejected",
    ));
}

fn run_2(
    g: &Gen,
    init: &super::init::Init,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) {
    let b1_created = init.b1_created;
    let id_b = init.id_b.clone();
    let pq_b1 = &init.pq_b1;
    let tid = transfer.tid;
    let prekey_old = m(vec![
        (1, b(&pk(&id_b))),
        (2, u(b1_created)),
        (3, t(&pq_b1.public)),
    ]);
    let spo = Signed::new(&id_b, "homeflight/v1/prekey", &prekey_old);
    let rr_old = m(vec![(1, u(3)), (2, b(&tid)), (3, spo.c()), (4, u(1))]).enc();
    v.push(bad("resend-request-old-prekey", "resend-request whose prekey is not later than the manifest's prekey_created: the sender ignores it (§4.7 rule 5)",
        json!({"manifest_prekey_created": b1_created}), Some("resend-request"), Some(&rr_old), "ignored"));
    g.write(
        "resend",
        "wire.md §4.7",
        "Resend after a deleted prekey.",
        v.clone(),
    );
}
