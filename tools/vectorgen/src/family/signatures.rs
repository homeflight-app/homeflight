//! Vectors: signatures.

use crate::prelude::*;

pub fn run(
    g: &Gen,
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    resend: &super::resend::Resend,
    transfer: &super::transfer::Transfer,
) {
    let mut v = Vec::new();
    run_1(init, relaystruct, resend, transfer, &mut v);
    run_2(init, relaystruct, &mut v);
    run_3(init, relaystruct, &mut v);
    run_4(init, resend, &mut v);
    run_5(init, resend, &mut v);
    super::sigedge::run(init, resend, &mut v);
    g.write("signatures", "wire.md §2.3, §14", "Exact signed bytes for every v1 domain except pair-bind (in pairing.json) and hold.", v);
}

fn run_1(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    resend: &super::resend::Resend,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) {
    let id_a = init.id_a.clone();
    let id_b = init.id_b.clone();
    let scard = relaystruct.scard.clone();
    let sm = transfer.sm.clone();
    let spo = resend.spo.clone();
    // ===== Signatures and domains =====
    let sig_vec = |name: &str,
                   domain: &str,
                   k: &SigningKey,
                   msg: &[u8],
                   rule: Option<&str>,
                   item: Option<&[u8]>| {
        let s = sign(k, domain, msg);
        assert!(verify(&pk(k), domain, msg, &s));
        ok(
            name,
            &format!("signature with domain {domain} (§2.3, §14)"),
            json!({"signer_seed": h(&k.to_bytes())}),
            rule,
            item,
            json!({"domain": domain, "signer_public_key": h(&pk(k)), "message": h(msg), "signed_message": h(&tbs(domain, msg)), "signature": h(&s)}),
        )
    };
    v.push(sig_vec(
        "prekey",
        "homeflight/v1/prekey",
        &id_b,
        &spo.body,
        Some("signed-prekey"),
        Some(&spo.enc),
    ));
    v.push(parts(
        sig_vec(
            "card",
            "homeflight/v1/card",
            &id_b,
            &scard.body,
            Some("signed-card"),
            Some(&scard.enc),
        ),
        &[("card", &scard.body)],
    ));
    v.push(sig_vec(
        "manifest",
        "homeflight/v1/manifest",
        &id_a,
        &sm.body,
        Some("signed-manifest"),
        Some(&sm.enc),
    ));
}

fn run_2(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    run_2_a(init, relaystruct, v);
    run_2_b(init, relaystruct, v);
}

fn run_2_a(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    let hello_tbs = relaystruct.hello_tbs.clone();
    let mb_b = init.mb_b.clone();
    let owner_tbs = relaystruct.owner_tbs.clone();
    let sig_vec = |name: &str,
                   domain: &str,
                   k: &SigningKey,
                   msg: &[u8],
                   rule: Option<&str>,
                   item: Option<&[u8]>| {
        let s = sign(k, domain, msg);
        assert!(verify(&pk(k), domain, msg, &s));
        ok(
            name,
            &format!("signature with domain {domain} (§2.3, §14)"),
            json!({"signer_seed": h(&k.to_bytes())}),
            rule,
            item,
            json!({"domain": domain, "signer_public_key": h(&pk(k)), "message": h(msg), "signed_message": h(&tbs(domain, msg)), "signature": h(&s)}),
        )
    };
    v.push(sig_vec(
        "relay-request",
        "homeflight/v1/relay-request",
        &mb_b,
        &owner_tbs,
        None,
        None,
    ));
    v.push(sig_vec(
        "live-hello",
        "homeflight/v1/live-hello",
        &mb_b,
        &hello_tbs,
        None,
        None,
    ));
}

fn run_2_b(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    let hello_tbs = relaystruct.hello_tbs.clone();
    let node_b = init.node_b.clone();
    let sig_vec = |name: &str,
                   domain: &str,
                   k: &SigningKey,
                   msg: &[u8],
                   rule: Option<&str>,
                   item: Option<&[u8]>| {
        let s = sign(k, domain, msg);
        assert!(verify(&pk(k), domain, msg, &s));
        ok(
            name,
            &format!("signature with domain {domain} (§2.3, §14)"),
            json!({"signer_seed": h(&k.to_bytes())}),
            rule,
            item,
            json!({"domain": domain, "signer_public_key": h(&pk(k)), "message": h(msg), "signed_message": h(&tbs(domain, msg)), "signature": h(&s)}),
        )
    };
    v.push(sig_vec(
        "node-proof-hello",
        "homeflight/v1/node-proof",
        &node_b,
        &hello_tbs,
        None,
        None,
    ));
}

fn run_3(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    run_3_b(init, relaystruct, v);
}

fn run_3_b(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    let push_sign = init.push_sign.clone();
    let sk_push = relaystruct.sk_push.clone();
    let sig_vec = |name: &str,
                   domain: &str,
                   k: &SigningKey,
                   msg: &[u8],
                   rule: Option<&str>,
                   item: Option<&[u8]>| {
        let s = sign(k, domain, msg);
        assert!(verify(&pk(k), domain, msg, &s));
        ok(
            name,
            &format!("signature with domain {domain} (§2.3, §14)"),
            json!({"signer_seed": h(&k.to_bytes())}),
            rule,
            item,
            json!({"domain": domain, "signer_public_key": h(&pk(k)), "message": h(msg), "signed_message": h(&tbs(domain, msg)), "signature": h(&s)}),
        )
    };
    v.push(sig_vec(
        "push-keys",
        "homeflight/v1/push-keys",
        &push_sign,
        &sk_push.body,
        Some("signed-push-keys"),
        Some(&sk_push.enc),
    ));
}

fn run_4(init: &super::init::Init, resend: &super::resend::Resend, v: &mut Vec<Value>) {
    let id_b = init.id_b.clone();
    let spo = resend.spo.clone();
    // Negatives on the signed prekey.
    let neg = |name: &str,
               desc: &str,
               pkey: [u8; 32],
               domain: &str,
               msg: &[u8],
               sig: [u8; 64],
               v: &mut Vec<Value>| {
        assert!(!verify(&pkey, domain, msg, &sig), "{name} must not verify");
        let item = C::A(vec![b(msg), b(&sig)]).enc();
        v.push(bad(name, desc, json!({"domain": domain, "public_key": h(&pkey), "message": h(msg), "signature": h(&sig)}),
            Some("signed-prekey"), Some(&item), "rejected"));
    };
    let mut flipped = spo.sig;
    flipped[10] ^= 0x40;
    neg(
        "bad-signature",
        "signed prekey with one bit of the signature flipped",
        pk(&id_b),
        "homeflight/v1/prekey",
        &spo.body,
        flipped,
        v,
    );
    let wrong = sign(&id_b, "homeflight/v1/card", &spo.body);
    neg(
        "wrong-domain",
        "prekey body signed with domain homeflight/v1/card, verified with homeflight/v1/prekey",
        pk(&id_b),
        "homeflight/v1/prekey",
        &spo.body,
        wrong,
        v,
    );
    let nosep = id_b
        .sign(&[b"homeflight/v1/prekey".as_slice(), &spo.body].concat())
        .to_bytes();
    neg(
        "missing-separator",
        "prekey signed over domain || body without the 0x00 separator",
        pk(&id_b),
        "homeflight/v1/prekey",
        &spo.body,
        nosep,
        v,
    );
}

fn run_5(init: &super::init::Init, resend: &super::resend::Resend, v: &mut Vec<Value>) {
    let id_b = init.id_b.clone();
    let spo = resend.spo.clone();
    // Negatives on the signed prekey.
    let neg = |name: &str,
               desc: &str,
               pkey: [u8; 32],
               domain: &str,
               msg: &[u8],
               sig: [u8; 64],
               v: &mut Vec<Value>| {
        assert!(!verify(&pkey, domain, msg, &sig), "{name} must not verify");
        let item = C::A(vec![b(msg), b(&sig)]).enc();
        v.push(bad(name, desc, json!({"domain": domain, "public_key": h(&pkey), "message": h(msg), "signature": h(&sig)}),
            Some("signed-prekey"), Some(&item), "rejected"));
    };
    let mut nc = spo.sig;
    let ell =
        hex::decode("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010").must();
    let mut carry = 0u16;
    for i in 0..32 {
        let s = u16::from(nc[32 + i]) + u16::from(ell[i]) + carry;
        nc[32 + i] = s.to_le_bytes()[0];
        carry = s >> 8;
    }
    neg(
        "non-canonical-s",
        "valid signature with S replaced by S + L (§2.3 rule 4)",
        pk(&id_b),
        "homeflight/v1/prekey",
        &spo.body,
        nc,
        v,
    );
    let mut ident = [0u8; 32];
    ident[0] = 1;
    let mut weak = [0u8; 64];
    weak[0] = 1;
    neg(
        "small-order-key",
        "public key and R are the identity point, S = 0: verifies under cofactored rules, rejected by strict verification (§2.3 rule 4)",
        ident,
        "homeflight/v1/prekey",
        &spo.body,
        weak,
        v,
    );
}
