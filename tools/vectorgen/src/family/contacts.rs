//! Vectors: contacts.

use crate::prelude::*;

pub fn run(
    g: &Gen,
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    wake: &super::wake::Wake,
) {
    let mut v = Vec::new();
    run_2(init, relaystruct, wake, &mut v);
    run_3(g, init, relaystruct, wake, &mut v);
}

fn run_2(
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    wake: &super::wake::Wake,
    v: &mut Vec<Value>,
) {
    let rel_id = wake.rel_id;
    let scard = relaystruct.scard.clone();
    let tok_ab = init.tok_ab;
    let tok_ba = init.tok_ba;
    let tr = m(vec![
        (1, u(21)),
        (2, b(&rel_id)),
        (3, b(&rnd16("rotated send token 2"))),
        (4, u(1)),
    ]);
    v.push(ok(
        "token-rotate",
        "the contact's new token toward the paired device, number 1 (§3.5 rule 5)",
        json!({}),
        Some("token-rotate"),
        Some(&tr.enc()),
        json!({}),
    ));
    v.push(bad(
        "token-rotate-stale",
        "a token-rotate with number 1 arriving after the one with number 2: ignored (§3.5 rule 5)",
        json!({"held_number": 2}),
        Some("token-rotate"),
        Some(&tr.enc()),
        "ignored",
    ));
    let rs = m(vec![
        (1, u(15)),
        (2, b(&rel_id)),
        (3, u(2)),
        (4, scard.c()),
        (5, b(&tok_ab)),
        (6, b(&tok_ba)),
        (8, C::Bool(true)),
        (9, u(3)),
    ]);
    v.push(ok(
        "relation-sync",
        "a person relation shared with own devices, counter 3 (§3.5 rule 2)",
        json!({}),
        Some("relation-sync"),
        Some(&rs.enc()),
        json!({}),
    ));
    v.push(ok(
        "relation-sync-accepted",
        "the same relation once the user accepted the person: key 10 (§3.5 rule 4)",
        json!({}),
        Some("relation-sync"),
        Some(&with(&rs, vec![(10, C::Bool(true))]).enc()),
        json!({}),
    ));
}

fn run_3(
    g: &Gen,
    init: &super::init::Init,
    relaystruct: &super::relaystruct::Relaystruct,
    wake: &super::wake::Wake,
    v: &mut Vec<Value>,
) {
    let rel_id = wake.rel_id;
    let scard = relaystruct.scard.clone();
    let tok_ab = init.tok_ab;
    let tok_ba = init.tok_ba;
    let rs = m(vec![
        (1, u(15)),
        (2, b(&rel_id)),
        (3, u(2)),
        (4, scard.c()),
        (5, b(&tok_ab)),
        (6, b(&tok_ba)),
        (8, C::Bool(true)),
        (9, u(3)),
    ]);
    v.push(bad(
        "relation-sync-stale",
        "relation-sync with counter 3 when counter 3 is already held: ignored (§3.5 rule 2)",
        json!({"held_counter": 3}),
        Some("relation-sync"),
        Some(&rs.enc()),
        "ignored",
    ));
    let rs_tomb = with(&rs, vec![(8, C::Bool(false)), (9, u(1))]).enc();
    v.push(ok("relation-sync-tombstone-low-counter",
        "a tombstone with counter 1 when counter 3 is held: applied whatever its counter (§3.5 rules 2, 6)",
        json!({"held_counter": 3}), Some("relation-sync"), Some(&rs_tomb), json!({"active": false})));
    let rs_nocount = {
        let C::M(kv) = &rs else { unreachable!() };
        C::M(kv.iter().filter(|e| e.0 != 9).cloned().collect()).enc()
    };
    v.push(bad(
        "relation-sync-no-counter",
        "relation-sync without key 9 (§7.2 type 15)",
        json!({}),
        Some("relation-sync"),
        Some(&rs_nocount),
        "bad-request",
    ));
    g.write(
        "contacts",
        "wire.md §3.5, §7.2",
        "Control maps that carry token rotations and relation syncs to contacts and own devices.",
        v.clone(),
    );
}
