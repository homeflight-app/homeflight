//! Vectors: manifest.

use crate::prelude::*;

pub struct Manifest {
    pub head2: Vec<u8>,
    pub head3: Vec<u8>,
}

pub fn run(g: &Gen, init: &super::init::Init, transfer: &super::transfer::Transfer) -> Manifest {
    let mut v = Vec::new();
    run_1(init, transfer, &mut v);
    run_2(init, transfer, &mut v);
    run_3(init, transfer, &mut v);
    run_4(init, transfer, &mut v);
    let head2 = run_4b(g, init, transfer, &mut v);
    let (head3, m3, header3) = run_5(g, init, transfer, &mut v);
    super::kinds::run(init, transfer, &m3, &header3, &mut v);
    g.write("manifest", "wire.md §4.3, §4.6, §7, §11.4", "Signed manifests, their padded plaintext and the head carrying them. \
        age objects are fixed ciphertexts (also in age/): decrypt age_object with age_identity and compare with padded_plaintext.", v);
    Manifest { head2, head3 }
}

fn run_1(init: &super::init::Init, transfer: &super::transfer::Transfer, v: &mut Vec<Value>) {
    let b1_created = init.b1_created;
    let chunk1 = transfer.chunk1.clone();
    let expires = transfer.expires;
    let file1 = transfer.file1.clone();
    let file2 = transfer.file2.clone();
    let folder = transfer.folder;
    let head1 = transfer.head1.clone();
    let id_a = init.id_a.clone();
    let id_b = init.id_b.clone();
    let pq_b1 = &init.pq_b1;
    let sm = transfer.sm.clone();
    let sm_age = transfer.sm_age.clone();
    let sm_pt = transfer.sm_pt.clone();
    let tid = transfer.tid;
    let tok_ba = init.tok_ba;
    // manifest family
    let manifest_inputs = json!({
        "sender_identity_seed": h(&seed("identity A")), "sender_identity_pk": h(&pk(&id_a)),
        "recipient_identity_pk": h(&pk(&id_b)), "recipient_prekey": pq_b1.public, "recipient_prekey_identity": pq_b1.secret,
        "transfer_id": h(&tid), "folder_id": h(&folder), "created": NOW, "expires": expires, "prekey_created": b1_created,
        "files": [{"name": "hello.txt", "content": h(&file1)}, {"name": "data.bin", "content": h(&file2)}],
        "chunk_object_1": h(&chunk1), "send_token": h(&tok_ba), "now": NOW});
    v.push(parts(ok("manifest-kind1", "signed kind-1 manifest: cbor is the signed-manifest; age_object is head key 2 and decrypts to padded_plaintext (§4.3)",
        manifest_inputs.clone(), Some("signed-manifest"), Some(&sm.enc),
        json!({"signature": sig_out("homeflight/v1/manifest", &id_a, &sm), "manifest_hash": h(&sm.hash()),
               "signed_manifest_length": sm.enc.len(), "padded_plaintext": h(&sm_pt), "age_object": h(&sm_age),
               "age_identity": pq_b1.secret, "head": h(&head1), "head_length": head1.len()})),
        &[("manifest", &sm.body), ("head", &head1), ("object-zero", &head1)]));
    // Negative padding and limit vectors.
    let mut nz = sm_pt.clone();
    *nz.last_mut().must() = 1;
    v.push(bad(
        "padding-nonzero",
        "manifest plaintext whose last padding byte is 1 (§4.3)",
        json!({"plaintext": h(&nz)}),
        None,
        None,
        "rejected",
    ));
    let mut long = sm_pt.clone();
    long.push(0);
    v.push(bad(
        "padding-length",
        "manifest plaintext one zero byte longer than padme(item length) (§4.3)",
        json!({"plaintext": h(&long)}),
        None,
        None,
        "rejected",
    ));
}

fn run_2(init: &super::init::Init, transfer: &super::transfer::Transfer, v: &mut Vec<Value>) {
    let file1 = transfer.file1.clone();
    let entry_list = transfer.files.clone();
    let header = transfer.header.clone();
    let id_a = init.id_a.clone();
    let manifest = transfer.manifest.clone();
    let bad_manifest = |name: &str, desc: &str, mf: C, rule_err: &str, v: &mut Vec<Value>| {
        let s = Signed::new(&id_a, "homeflight/v1/manifest", &mf);
        v.push(parts(
            bad(
                name,
                desc,
                json!({"now": NOW, "header": h(&header.enc())}),
                Some("signed-manifest"),
                Some(&s.enc),
                rule_err,
            ),
            &[("manifest", &s.body)],
        ));
    };
    bad_manifest(
        "chunk-size-1mib",
        "chunk_size 1 MiB instead of 16 MiB (§4.3 key 11)",
        with(&manifest, vec![(11, u(MIB))]),
        "rejected",
        v,
    );
    let long_name = "a".repeat(256);
    bad_manifest(
        "name-256-bytes",
        "file name of 256 bytes (§4.3 limits)",
        with(
            &manifest,
            vec![(
                10,
                C::A(vec![
                    fe(&long_name, &file1, "text/plain", NOW - 3600),
                    entry_list[1].clone(),
                ]),
            )],
        ),
        "rejected",
        v,
    );
    bad_manifest(
        "no-files",
        "kind-1 manifest with an empty files array (§4.3 key 10)",
        with(&manifest, vec![(10, C::A(vec![]))]),
        "rejected",
        v,
    );
}

fn run_3(init: &super::init::Init, transfer: &super::transfer::Transfer, v: &mut Vec<Value>) {
    let chunk1 = transfer.chunk1.clone();
    let header = transfer.header.clone();
    let id_a = init.id_a.clone();
    let manifest = transfer.manifest.clone();
    let bad_manifest = |name: &str, desc: &str, mf: C, rule_err: &str, v: &mut Vec<Value>| {
        let s = Signed::new(&id_a, "homeflight/v1/manifest", &mf);
        v.push(parts(
            bad(
                name,
                desc,
                json!({"now": NOW, "header": h(&header.enc())}),
                Some("signed-manifest"),
                Some(&s.enc),
                rule_err,
            ),
            &[("manifest", &s.body)],
        ));
    };
    padded_size_mismatch(init, transfer, v);
    bad_manifest(
        "chunks-count-mismatch",
        "two chunk hashes while the header says chunk_count 1 (§4.6 step 5)",
        with(
            &manifest,
            vec![(12, C::A(vec![b(&hash(&chunk1)), b(&hash(b"x"))]))],
        ),
        "rejected",
        v,
    );
    bad_manifest(
        "created-future",
        "created 48 h + 1 s after now (§4.6 step 6)",
        with(
            &manifest,
            vec![(5, u(NOW + 2 * DAY + 1)), (6, u(NOW + 2 * DAY + 2))],
        ),
        "rejected",
        v,
    );
    bad_manifest(
        "wait-too-long",
        "expires - created = 7 days + 1 s (§4.6 step 6)",
        with(&manifest, vec![(6, u(NOW + 7 * DAY + 1))]),
        "rejected",
        v,
    );
}

/// Header and manifest both say 336, so only the Padmé check fails.
fn padded_size_mismatch(
    init: &super::init::Init,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) {
    let s = Signed::new(
        &init.id_a,
        "homeflight/v1/manifest",
        &with(&transfer.manifest, vec![(13, u(336))]),
    );
    let header = with(&transfer.header, vec![(3, u(336))]);
    v.push(parts(
        bad(
            "padded-size-mismatch",
            "only failure: padded_size 336 in header and manifest, but padme(313) = 320 (§4.6 step 5)",
            json!({"now": NOW, "header": h(&header.enc())}),
            Some("signed-manifest"),
            Some(&s.enc),
            "rejected",
        ),
        &[("manifest", &s.body)],
    ));
}

fn run_4(init: &super::init::Init, transfer: &super::transfer::Transfer, v: &mut Vec<Value>) {
    let b1_created = init.b1_created;
    let dev_a = init.dev_a;
    let header = transfer.header.clone();
    let id_a = init.id_a.clone();
    let manifest = transfer.manifest.clone();
    let bad_manifest = |name: &str, desc: &str, mf: C, rule_err: &str, v: &mut Vec<Value>| {
        let s = Signed::new(&id_a, "homeflight/v1/manifest", &mf);
        v.push(parts(
            bad(
                name,
                desc,
                json!({"now": NOW, "header": h(&header.enc())}),
                Some("signed-manifest"),
                Some(&s.enc),
                rule_err,
            ),
            &[("manifest", &s.body)],
        ));
    };
    // now and created are chosen so that every other step 6 rule holds.
    let s = Signed::new(
        &id_a,
        "homeflight/v1/manifest",
        &with(
            &manifest,
            vec![
                (5, u(b1_created + 7 * DAY + 3600)),
                (6, u(b1_created + 14 * DAY + 1)),
            ],
        ),
    );
    v.push(parts(
        bad(
            "expires-past-age-rule",
            "only failure: expires = prekey_created + 14 days + 1 s; now = prekey_created + 6 days, \
             created = prekey_created + 7 days + 1 h, so created <= now + 48 h and expires - created <= 7 days (§4.6 step 6)",
            json!({"now": b1_created + 6 * DAY, "header": h(&header.enc())}),
            Some("signed-manifest"),
            Some(&s.enc),
            "rejected",
        ),
        &[("manifest", &s.body)],
    ));
    bad_manifest(
        "wrong-recipient",
        "recipient is A's device id, not B's (§4.3 key 4)",
        with(&manifest, vec![(4, b(&dev_a))]),
        "rejected",
        v,
    );
    let tid_x = rnd16("transfer other");
    bad_manifest(
        "transfer-id-mismatch",
        "manifest transfer id differs from header key 2 (§4.6 step 5)",
        with(&manifest, vec![(1, b(&tid_x))]),
        "rejected",
        v,
    );
}

fn run_4b(
    g: &Gen,
    init: &super::init::Init,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) -> Vec<u8> {
    let a_created = init.a_created;
    let dev_a = init.dev_a;
    let id_b = init.id_b.clone();
    let pq_a = &init.pq_a;
    let sm = transfer.sm.clone();
    let tid = transfer.tid;
    let tok_ab = init.tok_ab;
    // Kind-2: B acknowledges transfer 1 to A.
    let tid2 = rnd16("transfer 2 ack");
    let ack = m(vec![
        (1, u(1)),
        (2, b(&tid)),
        (3, b(&sm.hash())),
        (4, u(NOW + 60)),
    ]);
    let m2 = m(vec![
        (1, b(&tid2)),
        (2, u(2)),
        (3, b(&pk(&id_b))),
        (4, b(&dev_a)),
        (5, u(NOW + 60)),
        (6, u(NOW + 60 + 3 * DAY)),
        (7, u(0)),
        (8, u(a_created)),
        (14, ack.clone()),
    ]);
    let sm2 = Signed::new(&id_b, "homeflight/v1/manifest", &m2);
    let ack_pt = pad(&sm2.enc);
    let ack_age = g.seal("manifest-ack", pq_a, &ack_pt);
    let header2 = m(vec![
        (1, u(1)),
        (2, b(&tid2)),
        (3, u(0)),
        (4, u(a_created)),
        (5, u(0)),
        (6, b(&tag(&tok_ab, &tid2))),
    ]);
    let head2 = m(vec![(1, header2.clone()), (2, b(&ack_age))]).enc();
    v.push(parts(ok("manifest-kind2-ack", "kind-2 manifest from B to A carrying an ack of transfer 1; ack key 3 is the manifest hash of manifest-kind1 (§7.1, §7.2)",
        json!({"sender_identity_pk": h(&pk(&id_b)), "recipient_prekey": pq_a.public, "transfer_id": h(&tid2), "send_token": h(&tok_ab), "now": NOW + 60}),
        Some("signed-manifest"), Some(&sm2.enc),
        json!({"signature": sig_out("homeflight/v1/manifest", &id_b, &sm2), "padded_plaintext": h(&ack_pt), "age_object": h(&ack_age),
               "age_identity": pq_a.secret, "header": h(&header2.enc()), "head": h(&head2), "head_length": head2.len()})),
        &[("manifest", &sm2.body), ("ack", &ack.enc()), ("head", &head2)]));
    head2
}

fn run_5(
    g: &Gen,
    init: &super::init::Init,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) -> (Vec<u8>, C, C) {
    let b1_created = init.b1_created;
    let dev_b = init.dev_b;
    let expires = transfer.expires;
    let id_a = init.id_a.clone();
    let l = transfer.l;
    let pq_b1 = &init.pq_b1;
    let tid = transfer.tid;
    let tok_ba = init.tok_ba;

    // Kind-2 wake-notice from A to B: the size of a push notice (§11.4).
    let tid3 = rnd16("transfer 3 wake notice");
    let wn = m(vec![
        (1, u(13)),
        (2, b(&tid)),
        (3, u(2)),
        (4, u(l)),
        (5, u(2)),
        (6, t("text/plain")),
    ]);
    let m3 = m(vec![
        (1, b(&tid3)),
        (2, u(2)),
        (3, b(&pk(&id_a))),
        (4, b(&dev_b)),
        (5, u(NOW)),
        (6, u(expires)),
        (7, u(0)),
        (8, u(b1_created)),
        (14, wn.clone()),
    ]);
    let sm3 = Signed::new(&id_a, "homeflight/v1/manifest", &m3);
    let notice_pt = pad(&sm3.enc);
    let notice_age = g.seal("manifest-wake-notice", pq_b1, &notice_pt);
    let header3 = m(vec![
        (1, u(1)),
        (2, b(&tid3)),
        (3, u(0)),
        (4, u(b1_created)),
        (5, u(0)),
        (6, b(&tag(&tok_ba, &tid3))),
    ]);
    let head3 = m(vec![(1, header3.clone()), (2, b(&notice_age))]).enc();
    let head3_max = head3.len() - grease_len(&notice_age) + GREASE_MAX;
    assert!(head3_max <= 2700);
    v.push(parts(ok("manifest-kind2-wake-notice", "kind-2 head carrying a wake-notice, sealed to an age::pq prekey; head_length must be at most 2700 (§11.4). \
        age 0.13 adds a random grease stanza of 0 to 190 bytes; head_length_max is the length with the largest one",
        json!({"transfer_id": h(&tid3), "send_token": h(&tok_ba), "now": NOW}), Some("signed-manifest"), Some(&sm3.enc),
        json!({"age_object": h(&notice_age), "age_identity": pq_b1.secret, "padded_plaintext": h(&notice_pt), "head": h(&head3),
               "head_length": head3.len(), "age_grease_bytes": grease_len(&notice_age), "head_length_max": head3_max,
               "push_payload_base64url_length": b64(&head3).len()})),
        &[("manifest", &sm3.body), ("wake-notice", &wn.enc()), ("head", &head3)]));
    (head3, m3, header3)
}
