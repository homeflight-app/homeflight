//! Vectors: envelope.

use crate::prelude::*;

pub fn run(g: &Gen, init: &super::init::Init, transfer: &super::transfer::Transfer) {
    let mut v = Vec::new();
    run_1(init, transfer, &mut v);
    run_2(g, transfer, &mut v);
}

fn run_1(init: &super::init::Init, transfer: &super::transfer::Transfer, v: &mut Vec<Value>) {
    let b1_created = init.b1_created;
    let header = transfer.header.clone();
    let padded = transfer.padded;
    let tid = transfer.tid;
    let tok_ba = init.tok_ba;
    // envelope-header family
    v.push(ok("header-kind1", "header of a kind-1 transfer of 313 bytes (padded 320) in one chunk, with its sender tag (§4.1, §4.2)",
        json!({"transfer_id": h(&tid), "send_token": h(&tok_ba), "padded_size": padded, "prekey_created": b1_created, "chunk_count": 1}),
        Some("envelope-header"), Some(&header.enc()),
        json!({"sender_tag_key": h(&dk("sender tag", &tok_ba)), "sender_tag": h(&tag(&tok_ba, &tid))})));
    let crit_unknown = with(&header, vec![(0, C::A(vec![u(99)])), (99, u(1))]).enc();
    v.push(bad(
        "crit-unknown",
        "header whose crit lists key 99, unknown to v1 (§2.2 rule 2)",
        json!({}),
        Some("envelope-header"),
        Some(&crit_unknown),
        "critical-unknown",
    ));
    let crit_known = with(&header, vec![(0, C::A(vec![u(2)]))]).enc();
    let key7 = with(&header, vec![(7, b(&tid))]).enc();
    v.push(bad(
        "header-key-7",
        "header carrying the reserved key 7: rejected, unlike an unknown key (§4.1)",
        json!({}),
        Some("envelope-header"),
        Some(&key7),
        "bad-request",
    ));
    v.push(ok("crit-known", "header whose crit lists key 2, which v1 knows: accepted by a decoder (senders MUST NOT do this) (§2.2 rule 2)",
        json!({}), Some("envelope-header"), Some(&crit_known), json!({})));
    let suite2 = with(&header, vec![(1, u(2))]).enc();
    v.push(bad(
        "suite-2",
        "suite 2 is not defined (§4.6 step 1)",
        json!({}),
        Some("envelope-header"),
        Some(&suite2),
        "unsupported-version",
    ));
    let short_tid = with(&header, vec![(2, b(&tid[..15]))]).enc();
    v.push(bad(
        "transfer-id-15-bytes",
        "transfer id of 15 bytes",
        json!({}),
        Some("envelope-header"),
        Some(&short_tid),
        "bad-request",
    ));
}

fn run_2(g: &Gen, transfer: &super::transfer::Transfer, v: &mut Vec<Value>) {
    let header = transfer.header.clone();
    let no_tag = {
        let C::M(kv) = &header else { unreachable!() };
        C::M(kv.iter().filter(|e| e.0 != 6).cloned().collect()).enc()
    };
    v.push(bad(
        "missing-sender-tag",
        "required key 6 missing (§2.2 rule 3)",
        json!({}),
        Some("envelope-header"),
        Some(&no_tag),
        "bad-request",
    ));
    let crit_empty = with(&header, vec![(0, C::A(vec![]))]).enc();
    v.push(bad(
        "crit-empty",
        "header with an empty crit: malformed, key 0 is omitted instead (§2.2 rule 2)",
        json!({}),
        Some("envelope-header"),
        Some(&crit_empty),
        "bad-request",
    ));
    let count2 = with(&header, vec![(5, u(2))]).enc();
    v.push(bad(
        "chunk-count-mismatch",
        "padded_size 320 with chunk_count 2: ceil(320 / 16 MiB) = 1 (§4.1)",
        json!({}),
        Some("envelope-header"),
        Some(&count2),
        "bad-request",
    ));
    let over = with(&header, vec![(3, u((16384 << 24) + 1)), (5, u(16385))]).enc();
    v.push(bad(
        "chunk-count-16385",
        "padded_size 256 GiB + 1 with its chunk_count 16385: above 16384 chunks (§4.1, §4.3)",
        json!({}),
        Some("envelope-header"),
        Some(&over),
        "bad-request",
    ));
    g.write(
        "envelope-header",
        "wire.md §4.1, §4.2, §2.2",
        "Clear header of object 0 and its sender tag.",
        v.clone(),
    );
}
