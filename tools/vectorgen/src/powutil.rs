//! Argon2id proof-of-work helpers.

/// Argon2id output for the proof of work.
pub fn argon(mailbox_pk: &[u8], nonce: &[u8], challenge: &[u8], ad: &[u8]) -> [u8; 32] {
    use crate::must::Must;
    use argon2::{Algorithm, Argon2, AssociatedData, ParamsBuilder, Version};
    let mut pb = ParamsBuilder::new();
    pb.m_cost(4096).t_cost(1).p_cost(1).output_len(32);
    if !ad.is_empty() {
        pb.data(AssociatedData::new(ad).must());
    }
    let a = Argon2::new(Algorithm::Argon2id, Version::V0x13, pb.build().must());
    let mut out = [0u8; 32];
    a.hash_password_into(&[mailbox_pk, nonce].concat(), challenge, &mut out)
        .must();
    out
}
pub fn zero_bits(x: &[u8]) -> u32 {
    let mut n = 0;
    for &byte in x {
        n += byte.leading_zeros();
        if byte != 0 {
            break;
        }
    }
    n
}
/// First counter nonce whose Argon2id output has `bits` leading zero bits.
pub fn pow_search(mailbox_pk: &[u8], challenge: &[u8], bits: u32) -> [u8; 16] {
    use crate::must::Must;
    (0u128..=u128::MAX)
        .map(u128::to_be_bytes)
        .find(|n| zero_bits(&argon(mailbox_pk, n, challenge, b"homeflight/v1/pow")) >= bits)
        .must()
}
