//! Fixed devices, keys and tokens shared by every family.

use crate::prelude::*;

pub struct Init {
    pub id_a: SigningKey,
    pub id_b: SigningKey,
    pub mb_b: SigningKey,
    pub node_b: SigningKey,
    pub mb_d: SigningKey,
    pub push_sign: SigningKey,
    pub pq_b1: AgeKey,
    pub pq_b2: AgeKey,
    pub pq_a: AgeKey,
    pub push_x: AgeKey,
    pub dev_a: [u8; 16],
    pub dev_b: [u8; 16],
    pub mbid_b: [u8; 16],
    pub tok_ba: [u8; 16],
    pub tok_ab: [u8; 16],
    pub relay_tok: [u8; 32],
    pub tok_hash: [u8; 32],
    pub b1_created: u64,
    pub b2_created: u64,
    pub a_created: u64,
}

pub fn build() -> Init {
    // Devices: A sends to B. D is B's own desktop.
    let id_a = ed("identity A");
    let id_b = ed("identity B");
    let mb_b = ed("mailbox key B");
    let node_b = ed("iroh node key B");
    let mb_d = ed("mailbox key D");
    let push_sign = ed("push-key signing key");
    let pq_b1 = pq_key("prekey B 1");
    let pq_b2 = pq_key("prekey B 2");
    let pq_a = pq_key("prekey A");
    let push_x = x25519_key("hf-push key 1");
    let dev_a = id16("device id", &pk(&id_a));
    let dev_b = id16("device id", &pk(&id_b));
    let mbid_b = id16("mailbox id", &pk(&mb_b));
    let tok_ba = rnd16("send token issued by B to A");
    let tok_ab = rnd16("send token issued by A to B");
    let relay_tok = dk("relay token", &tok_ba);
    let tok_hash = dk("send token hash", &relay_tok);
    let (b1_created, b2_created, a_created) = (NOW - 2 * DAY, NOW + 3600, NOW - DAY);
    Init {
        id_a,
        id_b,
        mb_b,
        node_b,
        mb_d,
        push_sign,
        pq_b1,
        pq_b2,
        pq_a,
        push_x,
        dev_a,
        dev_b,
        mbid_b,
        tok_ba,
        tok_ab,
        relay_tok,
        tok_hash,
        b1_created,
        b2_created,
        a_created,
    }
}
