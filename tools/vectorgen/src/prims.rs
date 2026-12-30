//! Fixed inputs and primitives.

use crate::prelude::*;

pub const NOW: u64 = 1_797_120_000; // 2026-12-13T00:00:00Z
pub const DAY: u64 = 86_400;
pub const MIB: u64 = 1 << 20;
pub const ORIGIN: &str = "https://relay.example.org";

pub fn seed(label: &str) -> [u8; 32] {
    blake3::derive_key("homeflight test vectors 2026-12-13 seed", label.as_bytes())
}
pub fn rnd16(label: &str) -> [u8; 16] {
    seed(label)[..16].try_into().must()
}
pub fn ed(label: &str) -> SigningKey {
    SigningKey::from_bytes(&seed(label))
}
pub fn pk(k: &SigningKey) -> [u8; 32] {
    k.verifying_key().to_bytes()
}
pub fn dk(ctx: &str, input: &[u8]) -> [u8; 32] {
    blake3::derive_key(&format!("homeflight 2026-12-13 {ctx}"), input)
}
pub fn id16(ctx: &str, input: &[u8]) -> [u8; 16] {
    dk(ctx, input)[..16].try_into().must()
}
pub fn hash(x: &[u8]) -> [u8; 32] {
    *blake3::hash(x).as_bytes()
}
pub fn h(x: &[u8]) -> String {
    hex::encode(x)
}
pub fn b64(x: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(x)
}
pub fn tbs(domain: &str, msg: &[u8]) -> Vec<u8> {
    [domain.as_bytes(), &[0], msg].concat()
}
pub fn sign(k: &SigningKey, domain: &str, msg: &[u8]) -> [u8; 64] {
    k.sign(&tbs(domain, msg)).to_bytes()
}
/// Whether `x` is the canonical encoding of a point that is not of small order (§2.3 rule 4).
fn strict_point(x: &[u8; 32]) -> bool {
    VerifyingKey::from_bytes(x)
        .is_ok_and(|p| !p.is_weak() && p.to_edwards().compress().to_bytes() == *x)
}
pub fn verify(pk: &[u8; 32], domain: &str, msg: &[u8], sig: &[u8; 64]) -> bool {
    strict_point(pk)
        && strict_point(sig[..32].try_into().must())
        && VerifyingKey::from_bytes(pk)
            .and_then(|v| v.verify_strict(&tbs(domain, msg), &Signature::from_bytes(sig)))
            .is_ok()
}

/// A `signed<T>` and the values a vector needs from it.
#[derive(Clone)]
pub struct Signed {
    pub body: Vec<u8>,
    pub sig: [u8; 64],
    pub enc: Vec<u8>,
}
impl Signed {
    pub fn new(k: &SigningKey, domain: &str, body: &C) -> Signed {
        let body = body.enc();
        let sig = sign(k, domain, &body);
        let enc = C::A(vec![b(&body), b(&sig)]).enc();
        Signed { body, sig, enc }
    }
    pub fn c(&self) -> C {
        C::Raw(self.enc.clone())
    }
    pub fn hash(&self) -> [u8; 32] {
        hash(&[&self.body[..], &self.sig].concat())
    }
}

pub fn padme(l: u64) -> u64 {
    if l < 2 {
        return l;
    }
    let e = 63 - u64::from(l.leading_zeros());
    let s = 64 - u64::from(e.leading_zeros());
    let mask = (1u64 << (e - s)) - 1;
    (l + mask) & !mask
}
pub fn pad(x: &[u8]) -> Vec<u8> {
    let mut v = x.to_vec();
    let len = u64::try_from(x.len()).must();
    v.resize(usize::try_from(padme(len)).must(), 0);
    v
}

/// Sender tag of a send token for a transfer id.
pub fn tag(tok: &[u8], tid: &[u8]) -> [u8; 32] {
    *blake3::keyed_hash(&dk("sender tag", tok), tid).as_bytes()
}
