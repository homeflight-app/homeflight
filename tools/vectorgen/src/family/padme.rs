//! Vectors: padme.

use crate::prelude::*;

pub fn run(g: &Gen) {
    // ===== Padmé =====
    let mut v = Vec::new();
    for l in [
        0u64,
        1,
        2,
        3,
        4,
        5,
        7,
        8,
        9,
        15,
        16,
        17,
        100,
        312,
        1000,
        1023,
        1024,
        1025,
        65_536,
        1_000_000,
        3 * MIB,
        16 * MIB,
        16 * MIB + 1,
        1 << 30,
        (1 << 30) + 1,
        10_000_000_000,
        256 << 30,
        (1 << 40) - 1,
    ] {
        v.push(ok(
            &format!("padme-{l}"),
            "Padmé length (§4.5)",
            json!({"length": l}),
            None,
            None,
            json!({"padded": padme(l)}),
        ));
    }
    g.write("padme", "wire.md §4.5", "padme(L) for chosen lengths.", v);
}
