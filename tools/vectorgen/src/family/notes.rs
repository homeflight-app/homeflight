//! Vectors: notes (kind 3, wire.md §4.8), their limits (§13) and `receive-prefs` (§7.4), in `notes.json`.

use super::limits::{edge, max, text};
use crate::prelude::*;

const DOMAIN: &str = "homeflight/v1/manifest";

/// The manifest of a kind-3 transfer from A to B, without its key 15.
fn base(init: &super::init::Init, tid: &[u8; 16]) -> C {
    m(vec![
        (1, b(tid)),
        (2, u(3)),
        (3, b(&pk(&init.id_a))),
        (4, b(&init.dev_b)),
        (5, u(NOW)),
        (6, u(NOW + 3 * DAY)),
        (7, u(0)),
        (8, u(init.b1_created)),
    ])
}

/// `base` carrying `note`.
fn manifest(init: &super::init::Init, tid: &[u8; 16], note: C) -> C {
    with(&base(init, tid), vec![(15, note)])
}

fn header(init: &super::init::Init, tid: &[u8; 16]) -> C {
    m(vec![
        (1, u(1)),
        (2, b(tid)),
        (3, u(0)),
        (4, u(init.b1_created)),
        (5, u(0)),
        (6, b(&tag(&init.tok_ba, tid))),
    ])
}

fn signed(init: &super::init::Init, mf: &C) -> Signed {
    Signed::new(&init.id_a, DOMAIN, mf)
}

fn text_note(body: C) -> C {
    m(vec![(1, u(1)), (2, body)])
}

fn link_note(url: C) -> C {
    m(vec![(1, u(2)), (3, url)])
}

/// One accepted note: the signed manifest, its note and, sealed to the prekey, the head of a push.
fn accepted(
    v: &mut Vec<Value>,
    g: &Gen,
    init: &super::init::Init,
    (name, desc, note): (&str, &str, C),
) {
    let tid = rnd16(&format!("notes {name}"));
    let s = signed(init, &manifest(init, &tid, note.clone()));
    let pt = pad(&s.enc);
    let age = g.seal(&format!("notes-{name}"), &init.pq_b1, &pt);
    let head = m(vec![(1, header(init, &tid)), (2, b(&age))]).enc();
    let max_len = head.len() - grease_len(&age) + GREASE_MAX;
    assert!(max_len <= 2700);
    let inputs = json!({"transfer_id": h(&tid), "send_token": h(&init.tok_ba), "now": NOW});
    let outputs = json!({"signature": sig_out(DOMAIN, &init.id_a, &s), "manifest_hash": h(&s.hash()),
        "padded_plaintext": h(&pt), "age_object": h(&age), "age_identity": init.pq_b1.secret,
        "head": h(&head), "head_length": head.len(), "age_grease_bytes": grease_len(&age),
        "head_length_max": max_len});
    let vector = ok(name, desc, inputs, Some("signed-manifest"), Some(&s.enc), outputs);
    v.push(parts(vector, &[("manifest", &s.body), ("note", &note.enc()), ("head", &head)]));
}

/// A rejection whose only difference from an accepted vector is the rule under test: the header carries
/// the manifest's own `transfer_id`, so `open` reaches the rule instead of failing on §4.6 step 5.
fn rejected(
    v: &mut Vec<Value>,
    init: &super::init::Init,
    tid: &[u8; 16],
    (name, desc, mf, error): (&str, &str, C, &str),
) {
    let s = signed(init, &mf);
    let inputs = json!({"now": NOW, "header": h(&header(init, tid).enc())});
    let vector = bad(name, desc, inputs, Some("signed-manifest"), Some(&s.enc), error);
    v.push(parts(vector, &[("manifest", &s.body)]));
}

/// Accepted at the limit and rejected one byte past it, for a signed manifest holding `note(n)`.
fn limit(
    v: &mut Vec<Value>,
    init: &super::init::Init,
    names: (&str, &str),
    n: u64,
    note: impl Fn(u64) -> C,
) {
    let tid = rnd16("notes limits");
    let rule = "signed-manifest";
    let what = format!("kind-3 note {}, bytes,", names.1);
    edge(v, (names.0, rule, &what), max(n), "bad-request", |len| {
        signed(init, &manifest(init, &tid, note(len))).enc
    });
}

fn limits(v: &mut Vec<Value>, init: &super::init::Init) {
    limit(v, init, ("note-text", "text"), 64 * 1024, |n| {
        text_note(text("", n))
    });
    limit(v, init, ("note-url", "URL"), 4096, |n| {
        link_note(text("https://", n))
    });
    let titled = |n| with(&text_note(t("hello")), vec![(4, text("", n))]);
    limit(v, init, ("note-title", "title"), 256, titled);
}

type Case<'a> = (&'a str, &'a str, &'a dyn Fn(&[u8; 16]) -> C, &'a str);

fn shapes(v: &mut Vec<Value>, init: &super::init::Init) {
    let ok_note = text_note(t("hello"));
    let text_with_url = |tid: &[u8; 16]| {
        manifest(init, tid, with(&ok_note, vec![(3, t("https://example.org/"))]))
    };
    let link_with_text = |tid: &[u8; 16]| {
        manifest(init, tid, with(&link_note(t("https://example.org/")), vec![(2, t("hello"))]))
    };
    let cases: [Case; 10] = [
        ("note-unknown-type", "note type 3 is unknown: dropped and answered `unsupported` (§4.8, §7.3)",
         &|tid| manifest(init, tid, m(vec![(1, u(3)), (2, t("hello"))])), "unsupported"),
        ("note-unknown-type-other-shape", "note type 3 with key 2 as bytes: an unknown type is accepted whatever its other keys are (§2.2 rule 4, §4.8, §7.3)",
         &|tid| manifest(init, tid, m(vec![(1, u(3)), (2, b(&[0]))])), "unsupported"),
        ("note-text-with-url", "a type-1 note with key 3 (§4.8)", &text_with_url, "bad-request"),
        ("note-link-with-text", "a type-2 note with key 2 (§4.8)", &link_with_text, "bad-request"),
        ("note-text-empty", "a type-1 note with an empty text (§4.8)",
         &|tid| manifest(init, tid, text_note(t(""))), "bad-request"),
        ("note-link-without-url", "a type-2 note without key 3 (§4.8)",
         &|tid| manifest(init, tid, m(vec![(1, u(2))])), "bad-request"),
        ("kind3-without-note", "kind 3 without key 15 (§4.6 step 5)", &|tid| base(init, tid), "rejected"),
        ("kind3-with-chunks", "only failure: kind 3 with key 12, a chunk list (§4.6 step 5)",
         &|tid| with(&manifest(init, tid, ok_note.clone()), vec![(12, C::A(vec![]))]), "rejected"),
        ("kind3-with-control", "only failure: kind 3 with key 14, a control map (§4.6 step 5)",
         &|tid| with(&manifest(init, tid, ok_note.clone()), vec![(14, m(vec![(1, u(7))]))]), "rejected"),
        ("kind1-with-note", "only failure: a kind-1 manifest with key 15 (§4.6 step 5)",
         &|tid| with(&manifest(init, tid, ok_note.clone()), vec![(2, u(1))]), "rejected"),
    ];
    for (name, desc, mf, error) in cases {
        let tid = rnd16(&format!("notes {name}"));
        rejected(v, init, &tid, (name, desc, mf(&tid), error));
    }
}

fn prefs(v: &mut Vec<Value>, init: &super::init::Init) {
    let tid = rnd16("notes receive-prefs");
    let control = m(vec![
        (1, u(23)),
        (2, C::Bool(true)),
        (3, C::Bool(false)),
        (4, C::Bool(false)),
        (5, u(NOW - 60)),
    ]);
    let mf = with(&base(init, &tid), vec![(2, u(2)), (14, control.clone())]);
    let s = signed(init, &mf);
    let inputs = json!({"transfer_id": h(&tid), "now": NOW});
    let vector = ok("receive-prefs", "control type 23 in a kind-2 manifest: open links on, the rest off (§7.4)",
        inputs, Some("signed-manifest"), Some(&s.enc), json!({"signature": sig_out(DOMAIN, &init.id_a, &s)}));
    v.push(parts(vector, &[("manifest", &s.body), ("receive-prefs", &control.enc())]));
    let wrong = with(&control, vec![(2, u(1))]);
    let vector = bad("receive-prefs-not-boolean", "type 23 with key 2 = 1, not a boolean (§7.4)", json!({}),
        Some("receive-prefs"), Some(&wrong.enc()), "bad-request");
    v.push(vector);
}

pub fn run(g: &Gen, init: &super::init::Init) {
    let mut v = Vec::new();
    accepted(&mut v, g, init, ("note-text", "signed kind-3 manifest with a text note and its head, which must fit a push notice of 2700 bytes (§4.8, §11.4)",
        text_note(t("Código de la wifi: 4821 Ñandú ✓"))));
    accepted(&mut v, g, init, ("note-link", "signed kind-3 manifest with a link note and a title, and its head (§4.8, §11.4)",
        with(&link_note(t("https://www.example.org/mapa?lat=43.37&lon=-8.40")), vec![(4, t("Mapa"))])));
    limits(&mut v, init);
    shapes(&mut v, init);
    prefs(&mut v, init);
    g.write("notes", "§4.8, §7.4, §13", "Kind-3 notes in a signed manifest: accepted, at each limit of §13 \
        (text 64 KiB, URL 4096 bytes, title 256 bytes) and one byte past it, unknown note type and wrongly shaped \
        manifests; `receive-prefs`. Accepted heads are sealed with age (fixed ciphertexts in age/): decrypt \
        age_object with age_identity and compare with padded_plaintext.", v);
}
