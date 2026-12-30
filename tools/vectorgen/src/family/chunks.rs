//! Vectors: chunks.

use crate::prelude::*;

pub fn run(g: &Gen, init: &super::init::Init, transfer: &super::transfer::Transfer) {
    let mut v = Vec::new();
    run_1(g, init, transfer, &mut v);
    run_2(transfer, &mut v);
    run_3(g, init, &mut v);
}

fn run_1(
    g: &Gen,
    init: &super::init::Init,
    transfer: &super::transfer::Transfer,
    v: &mut Vec<Value>,
) {
    let body = transfer.body.clone();
    let chunk1 = transfer.chunk1.clone();
    let file1 = transfer.file1.clone();
    let file2 = transfer.file2.clone();
    let padded = transfer.padded;
    let pq_b1 = &init.pq_b1;
    // ===== Chunks =====
    v.push(ok("body-and-chunk", "body of transfer 1: files concatenated and padded to padme(313) = 320, one chunk object (§4.4)",
        json!({"files": [h(&file1), h(&file2)], "chunk_size": 16 * MIB}), None, None,
        json!({"body_plaintext": h(&body), "chunk_object_1": h(&chunk1), "chunk_hash_1": h(&hash(&chunk1)),
               "age_identity": pq_b1.secret, "file_hashes": [h(&hash(&file1)), h(&hash(&file2))]})));
    for p in [
        0u64,
        1,
        320,
        16 * MIB,
        16 * MIB + 1,
        48 * MIB + 5,
        256 << 30,
    ] {
        let n = p.div_ceil(16 * MIB);
        let last = if n == 0 { 0 } else { p - (n - 1) * 16 * MIB };
        v.push(ok(
            &format!("chunk-count-{p}"),
            "chunk count and length of the last chunk plaintext (§4.4, §4.6 step 9)",
            json!({"padded_size": p}),
            None,
            None,
            json!({"chunk_count": n, "last_chunk_length": last}),
        ));
    }
    v.push(bad(
        "chunk-count-over-limit",
        "padded_size 256 GiB + 1 needs 16385 chunks, above 16384 (§4.3)",
        json!({"padded_size": (256u64 << 30) + 1}),
        None,
        None,
        "rejected",
    ));
    let mut tampered = chunk1.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    v.push(bad(
        "chunk-hash-mismatch",
        "chunk object 1 with its last byte flipped: BLAKE3 differs from chunks[0] (§4.6 step 9)",
        json!({"chunk_object": h(&tampered), "expected_hash": h(&hash(&chunk1))}),
        None,
        None,
        "chunk-retry",
    ));
    let short = g.seal("chunk-short", pq_b1, &body[..319]);
    v.push(bad("chunk-plaintext-length", "a chunk object that decrypts to 319 bytes where padded_size is 320 (§4.6 step 9)",
        json!({"chunk_object": h(&short), "age_identity": pq_b1.secret, "padded_size": padded, "chunk_count": 1}), None, None, "chunk-retry"));
}

fn run_2(transfer: &super::transfer::Transfer, v: &mut Vec<Value>) {
    let chunk1 = transfer.chunk1.clone();
    let head1 = transfer.head1.clone();
    let tid = transfer.tid;
    let ohead = |n: u64, len: u64| m(vec![(1, b(&tid)), (2, u(n)), (3, u(len))]).enc();
    v.push(ok(
        "object-header-head",
        "iroh object header for object 0 of transfer 1 (§6.2 rule 3)",
        json!({"transfer_id": h(&tid), "n": 0, "length": head1.len()}),
        Some("object-header"),
        Some(&ohead(0, head1.len() as u64)),
        json!({}),
    ));
    v.push(ok(
        "object-header-chunk",
        "iroh object header for chunk 1 of transfer 1 (§6.2 rule 3)",
        json!({"transfer_id": h(&tid), "n": 1, "length": chunk1.len()}),
        Some("object-header"),
        Some(&ohead(1, chunk1.len() as u64)),
        json!({}),
    ));
    v.push(bad(
        "object-header-head-too-large",
        "object 0 declared at 4 MiB + 1 (§6.1)",
        json!({}),
        Some("object-header"),
        Some(&ohead(0, 4 * MIB + 1)),
        "too-large",
    ));
    v.push(bad(
        "object-header-chunk-too-large",
        "chunk object declared at 16 MiB + 16 KiB + 1 (§4.4 rule 5, §6.1)",
        json!({}),
        Some("object-header"),
        Some(&ohead(1, 16 * MIB + 16 * 1024 + 1)),
        "too-large",
    ));
    v.push(ok(
        "object-header-n-16384",
        "object header for the last possible chunk, n = 16384 (§6.1)",
        json!({}),
        Some("object-header"),
        Some(&ohead(16384, 0)),
        json!({}),
    ));
    v.push(bad(
        "object-header-n-16385",
        "object header with n = 16385, above 16384 chunks (§4.3, §6.1)",
        json!({}),
        Some("object-header"),
        Some(&ohead(16385, 0)),
        "bad-request",
    ));
}

fn run_3(g: &Gen, init: &super::init::Init, v: &mut Vec<Value>) {
    v.push(ok(
        "pull-request",
        "holder pull request from B (§6.2 rule 6)",
        json!({}),
        Some("pull-request"),
        Some(&m(vec![(1, b(&init.dev_b))]).enc()),
        json!({}),
    ));
    v.push(ok(
        "pull-done",
        "end of a pull with 2 objects (§6.2 rule 6)",
        json!({}),
        Some("pull-done"),
        Some(&m(vec![(1, u(2))]).enc()),
        json!({}),
    ));
    g.write(
        "chunks",
        "wire.md §4.4, §4.6 step 9, §6.1, §6.2",
        "Body layout, chunk hashing and object framing.",
        v.clone(),
    );
}
