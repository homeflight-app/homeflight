//! Vectors: strict Ed25519 edge cases of `signatures.json` that `verify_strict` alone does not cover
//! (§2.3 rule 4): a non-canonical key, a non-canonical `R` and a small-order `R`.

use crate::prelude::*;

/// `y = p + 3` (`f0ff…ff7f`): decodes to a point that is not of small order, but is not its canonical
/// encoding.
fn non_canonical() -> [u8; 32] {
    let mut x = [0xff; 32];
    x[0] = 0xf0;
    x[31] = 0x7f;
    let point = VerifyingKey::from_bytes(&x).must();
    assert!(!point.is_weak());
    assert_ne!(point.to_edwards().compress().to_bytes(), x);
    x
}

/// `y = p - 1` (`ecff…ff7f`): the point `(0, -1)`, of order 2.
fn order_two() -> [u8; 32] {
    let mut x = [0xff; 32];
    x[0] = 0xec;
    x[31] = 0x7f;
    assert!(VerifyingKey::from_bytes(&x).must().is_weak());
    x
}

fn neg(name: &str, desc: &str, pkey: [u8; 32], msg: &[u8], sig: [u8; 64], v: &mut Vec<Value>) {
    let domain = "homeflight/v1/prekey";
    assert!(!verify(&pkey, domain, msg, &sig), "{name} must not verify");
    let item = C::A(vec![b(msg), b(&sig)]).enc();
    v.push(bad(
        name,
        desc,
        json!({"domain": domain, "public_key": h(&pkey), "message": h(msg), "signature": h(&sig)}),
        Some("signed-prekey"),
        Some(&item),
        "rejected",
    ));
}

fn with_r(mut out: [u8; 64], r: [u8; 32]) -> [u8; 64] {
    out[..32].copy_from_slice(&r);
    out
}

fn card(init: &super::init::Init, resend: &super::resend::Resend, v: &mut Vec<Value>) {
    let card = m(vec![
        (1, b(&pk(&init.id_b))),
        (2, u(1)),
        (3, t("Zoë’s phone")),
        (4, u(7)),
        (5, C::A(vec![u(1), u(2), u(18), u(19)])),
        (6, u(3)),
        (7, u(50 * MIB)),
        (8, resend.spo.c()),
        (9, m(vec![(1, b(&pk(&init.node_b))), (2, u(init.b1_created))])),
        (
            10,
            C::A(vec![m(vec![
                (1, t(ORIGIN)),
                (2, b(&init.mbid_b)),
                (3, b(&pk(&init.mb_b))),
            ])]),
        ),
        (13, u(NOW)),
    ]);
    let card = Signed::new(&init.id_b, "homeflight/v1/card", &card);
    v.push(parts(
        ok(
            "card-platform-7-wake-3",
            "card with platform 7 and wake 3: unknown values of open enumerations are kept and re-encoded byte for byte (§2.2 rule 4, §3.3)",
            json!({"signer_seed": h(&init.id_b.to_bytes())}),
            Some("signed-card"),
            Some(&card.enc),
            json!({
                "domain": "homeflight/v1/card",
                "signer_public_key": h(&pk(&init.id_b)),
                "message": h(&card.body),
                "signed_message": h(&tbs("homeflight/v1/card", &card.body)),
                "signature": h(&card.sig),
                "platform": 7,
                "wake": 3
            }),
        ),
        &[("card", &card.body)],
    ));
}

pub fn run(init: &super::init::Init, resend: &super::resend::Resend, v: &mut Vec<Value>) {
    card(init, resend, v);
    let nc = non_canonical();
    let body = m(vec![
        (1, b(&nc)),
        (2, u(init.b1_created)),
        (3, t(&init.pq_b1.public)),
    ])
    .enc();
    let sig = sign(&init.id_b, "homeflight/v1/prekey", &body);
    neg(
        "non-canonical-key",
        "prekey naming a key encoded with y = p + 3, which decodes to a point that is not of small order: rejected for the encoding, before any signature check (§2.3 rule 4)",
        nc,
        &body,
        sig,
        v,
    );
    neg(
        "non-canonical-r",
        "valid signature with R replaced by the encoding y = p + 3 (§2.3 rule 4)",
        pk(&init.id_b),
        &resend.spo.body,
        with_r(resend.spo.sig, nc),
        v,
    );
    neg(
        "small-order-r",
        "valid signature with R replaced by the point (0, -1), of order 2 (§2.3 rule 4)",
        pk(&init.id_b),
        &resend.spo.body,
        with_r(resend.spo.sig, order_two()),
        v,
    );
}
