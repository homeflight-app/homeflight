//! Vectors: control messages whose enumerations are open (wire.md §2.2 rule 4, §7.2, §12) and `folders`
//! (§7.5).

use crate::prelude::*;

pub fn run(g: &Gen) {
    let tid = rnd16("control open enumerations");
    let mut v = Vec::new();
    let decline = m(vec![(1, u(2)), (2, b(&tid)), (3, u(6))]).enc();
    v.push(ok(
        "decline-unknown-reason",
        "decline with reason 6, unknown in v1: kept as received (§2.2 rule 4, §7.2 type 2)",
        json!({"transfer_id": h(&tid), "reason": 6}),
        Some("decline"),
        Some(&decline),
        json!({"reason": 6}),
    ));
    let cancel = m(vec![(1, u(5)), (2, b(&tid)), (3, u(5))]).enc();
    v.push(ok(
        "cancel-unknown-reason",
        "cancel with reason 5, unknown in v1: kept as received (§2.2 rule 4, §7.2 type 5)",
        json!({"transfer_id": h(&tid), "reason": 5}),
        Some("cancel"),
        Some(&cancel),
        json!({"reason": 5}),
    ));
    let error = m(vec![(1, u(16)), (2, b(&tid)), (3, u(23))]).enc();
    v.push(ok(
        "error-unknown-code",
        "error control with code 23, unknown in v1: kept as received (§2.2 rule 4, §7.2 type 16, §12)",
        json!({"transfer_id": h(&tid), "code": 23}),
        Some("error-msg"),
        Some(&error),
        json!({"code": 23}),
    ));
    receipts(&mut v);
    held_notice(&mut v, &tid);
    folders(&mut v);
    g.write(
        "control",
        "wire.md §2.2, §7.2, §7.5, §12",
        "Control messages with values of an open enumeration that version 1 does not know, a guardian's \
         `ack` with a receipt (type 1), its `wake-notice` (type 13), and `folders` (type 24).",
        v,
    );
}

/// The `ack` with which a guardian passes on what the target of a hold signed to it.
fn receipts(v: &mut Vec<Value>) {
    let (target, guardian) = (ed("receipt target"), ed("receipt guardian"));
    let (tid, hash) = (rnd16("receipt transfer"), seed("receipt manifest hash"));
    let ack = |receipt: Option<C>| {
        let mut ack = vec![(1, u(1)), (2, b(&tid)), (3, b(&hash)), (4, u(NOW))];
        ack.extend(receipt.map(|receipt| (5, receipt)));
        m(ack)
    };
    let manifest = m(vec![
        (1, b(&rnd16("receipt envelope"))),
        (2, u(2)),
        (3, b(&pk(&target))),
        (4, b(&id16("device id", &pk(&guardian)))),
        (5, u(NOW)),
        (6, u(NOW + DAY)),
        (7, u(0)),
        (8, u(NOW)),
        (14, ack(None)),
    ]);
    let signed = Signed::new(&target, "homeflight/v1/manifest", &manifest);
    v.push(parts(
        ok(
            "ack-receipt",
            "ack of a guardian whose key 5 is the signed-manifest of the target's ack to it (§5.2 rule 10)",
            json!({"transfer_id": h(&tid), "manifest_hash": h(&hash), "target": h(&pk(&target)),
                   "guardian": h(&pk(&guardian))}),
            Some("ack"),
            Some(&ack(Some(b(&signed.enc))).enc()),
            json!({"signature": sig_out("homeflight/v1/manifest", &target, &signed)}),
        ),
        &[("signed-manifest", &signed.enc)],
    ));
    let cut = &signed.enc[..signed.enc.len() - 1];
    v.push(ok(
        "ack-receipt-cut",
        "ack whose receipt lacks its last byte: the ack is read, the receipt counts for nothing (§5.2 rule 10)",
        json!({"transfer_id": h(&tid)}),
        Some("ack"),
        Some(&ack(Some(b(cut))).enc()),
        json!({"receipt": false}),
    ));
    v.push(bad(
        "ack-receipt-not-bytes",
        "ack whose key 5 is an integer (§7.2 type 1)",
        json!({}),
        Some("ack"),
        Some(&ack(Some(u(1))).enc()),
        "bad-request",
    ));
}

/// A guardian's notice of what it holds for another.
fn held_notice(v: &mut Vec<Value>, tid: &[u8; 16]) {
    let notice = |sender: &[u8]| {
        m(vec![
            (1, u(13)),
            (2, b(tid)),
            (3, u(1)),
            (4, u(4096)),
            (5, u(2)),
            (7, b(sender)),
        ])
        .enc()
    };
    let sender = [0x5a; 32];
    v.push(ok(
        "wake-notice-held",
        "wake-notice of a guardian, with the identity that signed the hold in key 7 (§5.2 rule 9, §7.2 type 13)",
        json!({"transfer_id": h(tid), "sender": h(&sender)}),
        Some("wake-notice"),
        Some(&notice(&sender)),
        json!({"sender": h(&sender)}),
    ));
    v.push(bad(
        "wake-notice-held-short-sender",
        "wake-notice whose key 7 has 31 bytes (§7.2 type 13)",
        json!({}),
        Some("wake-notice"),
        Some(&notice(&sender[..31])),
        "bad-request",
    ));
}

fn folder(id: &[u8; 16], label: &str) -> C {
    m(vec![(1, b(id)), (2, t(label))])
}

fn folders_map(entries: Vec<C>) -> Vec<u8> {
    m(vec![(1, u(24)), (2, C::A(entries)), (3, u(NOW))]).enc()
}

fn folders(v: &mut Vec<Value>) {
    let a = rnd16("control folders first");
    let b = rnd16("control folders second");
    let good = folders_map(vec![folder(&a, "Photos"), folder(&b, "Documents")]);
    v.push(ok(
        "folders",
        "type 24 folders with two entries (§7.2, §7.5)",
        json!({"folder_ids": [h(&a), h(&b)], "labels": ["Photos", "Documents"], "issued": NOW}),
        Some("folders"),
        Some(&good),
        json!({"folders": 2}),
    ));
    let many = (0..65u8)
        .map(|n| {
            let mut id = [0u8; 16];
            id[0] = n;
            folder(&id, "f")
        })
        .collect();
    v.push(bad(
        "folders-too-many",
        "type 24 with 65 folders, one past the limit of 64 (§7.5, §13)",
        json!({}),
        Some("folders"),
        Some(&folders_map(many)),
        "bad-request",
    ));
    v.push(bad(
        "folders-empty-label",
        "type 24 with an empty folder label (§7.5)",
        json!({}),
        Some("folders"),
        Some(&folders_map(vec![folder(&a, "")])),
        "bad-request",
    ));
    v.push(bad(
        "folders-label-too-long",
        "type 24 with a 65-byte folder label, one past the limit of 64 (§7.5, §13)",
        json!({}),
        Some("folders"),
        Some(&folders_map(vec![folder(&a, &"a".repeat(65))])),
        "bad-request",
    ));
    v.push(bad(
        "folders-duplicate-id",
        "type 24 with two folders sharing one folder id (§7.5)",
        json!({}),
        Some("folders"),
        Some(&folders_map(vec![
            folder(&a, "Photos"),
            folder(&a, "Backup"),
        ])),
        "bad-request",
    ));
}
