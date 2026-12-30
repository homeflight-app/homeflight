//! Vectors: common.

use crate::prelude::*;

pub fn run(g: &Gen, init: &super::init::Init) {
    let mut v = Vec::new();
    run_1(init, &mut v);
    run_2(&mut v);
    run_3(g, &mut v);
}

fn run_1(init: &super::init::Init, v: &mut Vec<Value>) {
    let dev_b = init.dev_b;
    let id_b = init.id_b.clone();
    let mb_b = init.mb_b.clone();
    let mbid_b = init.mbid_b;
    let relay_tok = init.relay_tok;
    let tok_ba = init.tok_ba;
    let tok_hash = init.tok_hash;
    // ===== common =====
    v.push(ok(
        "device-id",
        "device id of identity B (§3.1)",
        json!({"identity_pk": h(&pk(&id_b))}),
        None,
        None,
        json!({"device_id": h(&dev_b)}),
    ));
    v.push(ok(
        "mailbox-id",
        "mailbox id of B's mailbox key (§8.1)",
        json!({"mailbox_pk": h(&pk(&mb_b))}),
        None,
        None,
        json!({"mailbox_id": h(&mbid_b), "path_form": h(&mbid_b)}),
    ));
    v.push(ok("relay-token", "relay token, HF-Token header and token hash of a send token (§8.2)",
        json!({"send_token": h(&tok_ba)}), None, None,
        json!({"relay_token": h(&relay_tok), "hf_token_header": b64(&relay_tok), "token_hash": h(&tok_hash)})));
    let maxt = u((1 << 40) - 1).enc();
    v.push(ok(
        "time-max",
        "largest time, 2^40 - 1",
        json!({"time": (1u64 << 40) - 1}),
        Some("time"),
        Some(&maxt),
        json!({}),
    ));
    let t40 = u(1 << 40).enc();
    v.push(bad(
        "time-2^40",
        "a time of 2^40 is out of range (§2.1 rule 5)",
        json!({"time": 1u64 << 40}),
        Some("time"),
        Some(&t40),
        "bad-request",
    ));
    let oh = m(vec![(1, b(&rnd16("transfer 1"))), (2, u(0)), (3, u(1000))]);
    let oh_ext = with(&oh, vec![(9, t("ignored"))]).enc();
    v.push(ok(
        "unknown-noncritical-key",
        "object-header with an unknown key 9 not listed in crit: ignored (§2.2 rule 1)",
        json!({}),
        Some("object-header"),
        Some(&oh_ext),
        json!({"transfer_id": h(&rnd16("transfer 1")), "n": 0, "length": 1000}),
    ));
}

fn run_2(v: &mut Vec<Value>) {
    // Non-deterministic encodings of pull-done {1: 5}, whose deterministic form is a1 01 05.
    for (name, raw, why) in [
        (
            "non-shortest-int",
            "a1011805",
            "argument 5 encoded in two bytes",
        ),
        ("indefinite-map", "bf0105ff", "indefinite-length map"),
        ("tagged-value", "a101c105", "tag 1 on the value"),
        ("float-value", "a101f94500", "float 5.0 instead of uint"),
        ("duplicate-key", "a201050106", "key 1 twice"),
    ] {
        let raw = hex::decode(raw).must();
        v.push(bad(
            name,
            &format!("pull-done with {why}: not core deterministic CBOR (§2.1 rule 1)"),
            json!({}),
            Some("pull-done"),
            Some(&raw),
            "bad-request",
        ));
    }
    let oh = m(vec![(1, b(&rnd16("transfer 1"))), (2, u(0)), (3, u(1000))]);
    for (raw, why) in [
        ("f818", "two-byte simple value 24"),
        ("f820", "two-byte simple value 32"),
        ("f7", "undefined"),
        ("e0", "unassigned simple value 0"),
    ] {
        let item = with(&oh, vec![(9, C::Raw(hex::decode(raw).must()))]).enc();
        v.push(bad(
            &format!("simple-{raw}"),
            &format!("object-header whose unknown key 9 holds {why}: only f4, f5, f6 are allowed, also in skipped values (§2.1 rules 1 and 3)"),
            json!({}),
            Some("object-header"),
            Some(&item),
            "bad-request",
        ));
    }
    let mut uns = vec![0xa3, 0x02, 0x00, 0x01, 0x50];
    uns.extend(rnd16("transfer 1"));
    uns.extend([0x03, 0x19, 0x03, 0xe8]);
    v.push(bad(
        "unsorted-keys",
        "object-header with key 2 before key 1 (§2.1 rule 1)",
        json!({}),
        Some("object-header"),
        Some(&uns),
        "bad-request",
    ));
    let big = m((1..=65).map(|k| (k, u(0))).collect()).enc();
    v.push(bad(
        "map-65-entries",
        "pull-done with 65 entries (keys 1..65): over the 64-entry limit (§2.1 rule 2)",
        json!({}),
        Some("pull-done"),
        Some(&big),
        "bad-request",
    ));
}

fn run_3(g: &Gen, v: &mut [Value]) {
    g.write(
        "common",
        "wire.md §2, §3.1, §8.1, §8.2, §13",
        "Derived identifiers, the time limit and the deterministic encoding.",
        v.to_owned(),
    );
}
