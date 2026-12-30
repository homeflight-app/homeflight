//! Vectors: manifest fields of the wrong kind and key 13 against the header (§4.6 step 5), in `manifest.json`.

use crate::prelude::*;

/// `m3` and `header3` are the accepted kind-2 wake notice of `manifest.json` and its header.
pub fn run(
    init: &super::init::Init,
    transfer: &super::transfer::Transfer,
    m3: &C,
    header3: &C,
    v: &mut Vec<Value>,
) {
    let C::M(kv) = m3 else { unreachable!() };
    let control = kv.iter().find(|e| e.0 == 14).must().1.clone();
    let mut push = |name: &str, desc: &str, mf: C, header: &C| {
        let s = Signed::new(&init.id_a, "homeflight/v1/manifest", &mf);
        v.push(parts(
            bad(
                name,
                desc,
                json!({"now": NOW, "header": h(&header.enc())}),
                Some("signed-manifest"),
                Some(&s.enc),
                "rejected",
            ),
            &[("manifest", &s.body)],
        ));
    };
    push(
        "kind1-control",
        "only failure: manifest-kind1 with key 14, a control map, added (§4.6 step 5)",
        with(&transfer.manifest, vec![(14, control)]),
        &transfer.header,
    );
    push(
        "kind2-folder-id",
        "only failure: the kind-2 wake notice with key 9, a folder id, added (§4.6 step 5)",
        with(m3, vec![(9, b(&transfer.folder))]),
        header3,
    );
    push(
        "kind2-padded-size",
        "only failure: the kind-2 wake notice with key 13 = 0, which equals header key 3 (§4.6 step 5)",
        with(m3, vec![(13, u(0))]),
        header3,
    );
    push(
        "kind3-padded-size-mismatch",
        "only failure: the wake notice as kind 3, unknown, with key 13 = 320 while header key 3 is 0 (§4.6 step 5)",
        with(m3, vec![(2, u(3)), (13, u(transfer.padded))]),
        header3,
    );
}
