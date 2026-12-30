//! Vectors: pairing.

use crate::prelude::*;

pub fn run(
    g: &Gen,
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
) {
    let mut v = Vec::new();
    run_1(init, relaystruct, &mut v);
    run_2(g, &mut v);
}

fn run_1(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    v: &mut Vec<Value>,
) {
    let id_b = init.id_b.clone();
    let scard = relaystruct.scard.clone();
    let hh = seed("pair handshake hash");
    let bind = sign(&id_b, "homeflight/v1/pair-bind", &[&hh[..], &[2]].concat());
    let pp = m(vec![
        (1, u(1)),
        (2, scard.c()),
        (3, b(&bind)),
        (4, u(1)),
        (5, b(&rnd16("own-device relation B-D"))),
        (6, b(&rnd16("send token issued by B to D"))),
    ]);
    v.push(ok("pair-payload-own-device",
        "joiner B's own-device pair-payload (§9.5)",
        json!({"h": h(&hh), "role": 2}),
        Some("pair-payload"), Some(&pp.enc()),
        json!({"binding_signed_message": h(&tbs("homeflight/v1/pair-bind", &[&hh[..], &[2]].concat())), "binding": h(&bind)})));
}

fn run_2(g: &Gen, v: &mut Vec<Value>) {
    let closed = C::A(vec![u(4), m(vec![(1, u(23))])]).enc();
    v.push(ok(
        "pair-closed",
        "pair-closed frame with error code 23, unknown in v1: kept and re-encoded byte for byte (§2.2 rule 4, §12)",
        json!({}),
        Some("pair-relay-frame"),
        Some(&closed),
        json!({"code": 23}),
    ));
    let mut stat = seed("joiner static key");
    stat[31] |= 0x80;
    let mut cleared = stat;
    cleared[31] &= 0x7f;
    v.push(ok("pair-commitment-top-bit",
        "commitment of message 1 for a joiner static key whose top bit is set: BLAKE3 of the 32 bytes as received, not of the key with the bit cleared (§9.4 rule 4, T-PAIR-5)",
        json!({"joiner_static_public_key": h(&stat)}), None, None,
        json!({"commitment": h(&hash(&stat)), "not_the_commitment": h(&hash(&cleared))})));
    g.write(
        "pairing",
        "wire.md §9.4, §9.5",
        "Pairing items after the handshake and the handshake commitment.",
        v.clone(),
    );
}
