//! Vectors: limits (wire.md §13), the field lengths and element counts.

use super::limits::{edge, key, max, min, text};
use crate::prelude::*;

/// `signed` with its body changed by `change`, signed again with `key`.
fn resign(s: &Signed, (key, domain): (&SigningKey, &str), change: Vec<(u64, C)>) -> Vec<u8> {
    Signed::new(key, domain, &with(&parse(&s.body), change)).enc
}

pub fn fields(
    v: &mut Vec<Value>,
    g: &Gen,
    init: &super::init::Init,
    rs: &super::relaystruct::Relaystruct,
    resend: &super::resend::Resend,
) {
    let card = (&init.id_b, "homeflight/v1/card");
    let names = ("device-name", "signed-card", "card device name, bytes,");
    edge(v, names, max(64), "bad-request", |n| {
        resign(&rs.scard, card, vec![(3, text("", n))])
    });
    let relays = key(&parse(&rs.scard.body), 10);
    let C::A(entries) = relays else {
        unreachable!()
    };
    let names = (
        "relay-origin",
        "signed-card",
        "relay origin in a card, bytes,",
    );
    edge(v, names, max(256), "bad-request", |n| {
        let entry = with(&entries[0], vec![(1, text("https://", n))]);
        resign(&rs.scard, card, vec![(10, C::A(vec![entry]))])
    });
    more_fields(v, g, init, resend);
    relay_fields(v, g, rs);
}

fn more_fields(
    v: &mut Vec<Value>,
    g: &Gen,
    init: &super::init::Init,
    resend: &super::resend::Resend,
) {
    let prekey = (&init.id_b, "homeflight/v1/prekey");
    let names = (
        "age-recipient",
        "signed-prekey",
        "prekey age recipient, bytes,",
    );
    edge(v, names, max(4096), "bad-request", |n| {
        resign(&resend.spo, prekey, vec![(3, text("age1pq1", n))])
    });
    let manifest = parse(&g.cbor("manifest", "manifest-kind1"));
    let C::A(signed) = manifest else {
        unreachable!()
    };
    let C::B(body) = &signed[0] else {
        unreachable!()
    };
    let body = parse(body);
    let C::A(files) = key(&body, 10) else {
        unreachable!()
    };
    let names = ("media-type", "manifest", "file media type, bytes,");
    edge(v, names, max(127), "bad-request", |n| {
        let file = with(&files[0], vec![(3, text("text/", n))]);
        with(&body, vec![(10, C::A(vec![file]))]).enc()
    });
    let sync = parse(&g.cbor("contacts", "relation-sync"));
    let names = (
        "grant-label",
        "relation-sync",
        "folder label of a grant, bytes,",
    );
    edge(v, names, max(64), "bad-request", |n| {
        let grant = m(vec![(1, b(&rnd16("limits folder"))), (2, text("", n))]);
        with(&sync, vec![(7, grant)]).enc()
    });
    control_fields(v, init);
}

fn control_fields(v: &mut Vec<Value>, init: &super::init::Init) {
    let notice = |n| {
        let map = m(vec![
            (1, u(13)),
            (2, b(&rnd16("limits notice"))),
            (3, u(1)),
            (4, u(100)),
            (5, u(1)),
        ]);
        with(&map, vec![(6, text("image/", n))]).enc()
    };
    edge(
        v,
        (
            "notice-media-type",
            "wake-notice",
            "wake-notice media type, bytes,",
        ),
        max(64),
        "bad-request",
        notice,
    );
    let registration = |topic: u64, valid: u64| {
        m(vec![
            (1, u(14)),
            (2, u(2)),
            (3, t("fcm-registration-token")),
            (4, text("", topic)),
            (5, u(1)),
            (6, b(&init.mbid_b)),
            (7, t(ORIGIN)),
            (8, u(NOW)),
            (9, u(NOW + valid)),
        ])
        .enc()
    };
    let names = (
        "push-topic",
        "push-registration",
        "push-registration topic, bytes,",
    );
    edge(v, names, max(255), "bad-request", |n| registration(n, DAY));
    let names = (
        "push-registration-valid",
        "push-registration",
        "valid until minus issued, seconds,",
    );
    edge(v, names, max(7 * DAY), "bad-request", |n| {
        registration(8, n)
    });
}

fn relay_fields(v: &mut Vec<Value>, g: &Gen, rs: &super::relaystruct::Relaystruct) {
    let frame = |n| C::A(vec![u(3), b(&vec![7; usize::try_from(n).must()])]).enc();
    edge(
        v,
        (
            "pair-relay-bytes",
            "pair-relay-frame",
            "peer bytes in a pair-relay-frame",
        ),
        max(65600),
        "bad-request",
        frame,
    );
    let fragment = |n| C::A(vec![C::Bool(true), b(&vec![7; usize::try_from(n).must()])]).enc();
    edge(
        v,
        ("pair-fragment", "pair-fragment", "bytes of a pair-fragment"),
        max(65000),
        "bad-request",
        fragment,
    );
    let fill = |n: u64| vec![9; usize::try_from(n).must()];
    let live = |n| {
        C::A(vec![
            u(1),
            m(vec![(1, b(&rs.nonce32)), (2, u(NOW)), (3, b(&fill(n)))]),
        ])
        .enc()
    };
    let names = (
        "reg-challenge-long",
        "live-to-client",
        "registration challenge, bytes,",
    );
    edge(v, names, max(64), "bad-request", live);
    let names = (
        "reg-challenge-short",
        "live-to-client",
        "registration challenge, bytes,",
    );
    edge(v, names, min(16), "bad-request", live);
    pow_fields(v);
    capability_fields(v, g);
}

fn pow_fields(v: &mut Vec<Value>) {
    let pow = |n| m(vec![(1, u(1)), (2, u(n)), (3, u(1)), (4, u(1)), (5, u(8))]).enc();
    edge(
        v,
        ("pow-memory", "pow-params", "proof-of-work memory, KiB,"),
        min(8),
        "bad-request",
        pow,
    );
}

fn capability_fields(v: &mut Vec<Value>, g: &Gen) {
    let caps = parse(&g.cbor("relay-api", "capabilities"));
    let names = (
        "relay-versions",
        "capabilities",
        "protocol versions in capabilities",
    );
    edge(v, names, max(8), "bad-request", |n| {
        with(&caps, vec![(1, C::A((1..=n).map(u).collect()))]).enc()
    });
    let names = ("iroh-relay-url", "capabilities", "iroh-relay URL, bytes,");
    edge(v, names, max(256), "bad-request", |n| {
        with(&caps, vec![(7, text("https://", n))]).enc()
    });
}

pub fn lists(v: &mut Vec<Value>, g: &Gen, rs: &super::relaystruct::Relaystruct) {
    let cards = |n| C::A((0..n).map(|_| rs.scard.c()).collect());
    let guardians = |n| m(vec![(1, u(19)), (2, cards(n)), (3, u(NOW))]).enc();
    edge(
        v,
        ("guardians", "guardians", "cards in a guardians message"),
        max(8),
        "bad-request",
        guardians,
    );
    self_token_life(v);
    let item = parse(&g.cbor("relay-api", "mailbox-list"));
    let C::A(items) = item else { unreachable!() };
    let list = |n| C::A((0..n).map(|_| items[0].clone()).collect()).enc();
    edge(
        v,
        ("mailbox-items", "mailbox-list", "items in a mailbox-list"),
        max(4096),
        "bad-request",
        list,
    );
}

fn self_token_life(v: &mut Vec<Value>) {
    // §11.2 rule 4: a self token lasts at most 7 days; `hf-push` answers a longer one with wrong-use.
    let body = |n| {
        let fields = vec![
            (1, u(2)),
            (2, t("fcm-token")),
            (3, t("project")),
            (4, u(1)),
            (8, u(NOW)),
        ];
        with(&m(fields), vec![(6, u(NOW + n)), (9, C::Bool(true))]).enc()
    };
    let names = (
        "self-wake-token-life",
        "wake-body",
        "self wake token expires minus minted, seconds,",
    );
    edge(v, names, max(7 * DAY), "outcome 6", body);
}
