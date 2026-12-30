//! Vectors: age.

use crate::prelude::*;

pub fn run(g: &Gen, init: &super::init::Init) {
    let pq_b1 = &init.pq_b1;
    let pq_b2 = &init.pq_b2;
    let push_x = &init.push_x;
    // ===== age =====
    let mut v = Vec::new();
    let msg = b"homeflight age vector\n".to_vec();
    let ct_pq = g.seal("pq-hello", pq_b1, &msg);
    let ct_x = g.seal("x25519-hello", push_x, &msg);
    v.push(ok("pq-decrypt", "age::pq (mlkem768x25519) identity from a fixed 32-byte seed; decrypt the fixed ciphertext (§1)",
        json!({"identity_seed": h(&seed("prekey B 1"))}), None, None,
        json!({"age_identity": pq_b1.secret, "recipient": pq_b1.public, "age_object": h(&ct_pq), "plaintext": h(&msg)})));
    v.push(ok("x25519-decrypt", "age X25519 identity from a fixed seed (hf-push sealed box); decrypt the fixed ciphertext (§1)",
        json!({"identity_seed": h(&seed("hf-push key 1"))}), None, None,
        json!({"age_identity": push_x.secret, "recipient": push_x.public, "age_object": h(&ct_x), "plaintext": h(&msg)})));
    assert!(age_open(pq_b2, &ct_pq).is_none());
    v.push(bad(
        "pq-wrong-identity",
        "the pq ciphertext opened with another prekey: no identity matches",
        json!({"age_identity": pq_b2.secret, "age_object": h(&ct_pq)}),
        None,
        None,
        "rejected",
    ));
    let trunc = &ct_pq[..ct_pq.len() - 1];
    assert!(age_open(pq_b1, trunc).is_none());
    v.push(bad(
        "pq-truncated",
        "the pq ciphertext without its last byte",
        json!({"age_identity": pq_b1.secret, "age_object": h(trunc)}),
        None,
        None,
        "rejected",
    ));
    g.write("age", "wire.md §1, §4.3, §11.2", "age is randomised: these are decryption vectors of fixed ciphertexts (also stored in age/).", v);
}
