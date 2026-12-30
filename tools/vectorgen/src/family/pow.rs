//! Vectors: pow.

use crate::prelude::*;

pub fn run(
    g: &Gen,
    init: &super::init::Init,
    relayapi: &super::relayapi::Relayapi,
    relaystruct: &super::relaystruct::Relaystruct,
) {
    let mb_b = init.mb_b.clone();
    let pow_nonce = relayapi.pow_nonce;
    let regchal = relaystruct.regchal;
    // ===== Proof of work =====
    let mut v = Vec::new();
    let out_hash = argon(&pk(&mb_b), &pow_nonce, &regchal, b"homeflight/v1/pow");
    v.push(ok("pow-default", "first nonce (16-byte big-endian counter from 0) reaching 7 leading zero bits with the default parameters (§8.5)",
        json!({"mailbox_pk": h(&pk(&mb_b)), "challenge": h(&regchal), "memory_kib": 4096, "iterations": 1, "lanes": 1, "bits": 7,
               "associated_data": "homeflight/v1/pow", "search": "nonce = counter as 16-byte big-endian, counter = 0, 1, 2, ..."}),
        Some("pow-solution"), Some(&m(vec![(1, b(&regchal)), (2, b(&pow_nonce))]).enc()),
        json!({"nonce": h(&pow_nonce), "argon2id_output": h(&out_hash), "leading_zero_bits": zero_bits(&out_hash)})));
    let mut weak_nonce = [0u8; 16];
    let weak_out = loop {
        let o = argon(&pk(&mb_b), &weak_nonce, &regchal, b"homeflight/v1/pow");
        if zero_bits(&o) < 7 {
            break o;
        }
        weak_nonce[15] += 1;
    };
    v.push(bad("pow-too-few-bits", "a nonce whose output has fewer than 7 leading zero bits (§8.5 rule 4)",
        json!({"nonce": h(&weak_nonce), "argon2id_output": h(&weak_out), "leading_zero_bits": zero_bits(&weak_out)}),
        Some("pow-solution"), Some(&m(vec![(1, b(&regchal)), (2, b(&weak_nonce))]).enc()), "pow-invalid"));
    let no_ad = argon(&pk(&mb_b), &pow_nonce, &regchal, b"");
    v.push(bad(
        "pow-no-associated-data",
        "the found nonce evaluated without the associated data: a different output (§8.5 rule 2)",
        json!({"nonce": h(&pow_nonce)}),
        None,
        None,
        &format!("output {} differs", h(&no_ad)),
    ));
    g.write("pow", "wire.md §8.5", "Argon2id proof of work. Leading zero bits are counted from the most significant bit of the first output byte.", v);
}
