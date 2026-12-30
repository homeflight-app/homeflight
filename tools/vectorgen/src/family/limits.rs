//! Vectors: limits (wire.md §13). For each limit, an item exactly at it, accepted, and one past it, rejected.
//! Encoded sizes are reached with an unknown key 99 holding zero bytes; a signed item is signed again.

use crate::prelude::*;

const PAD_KEY: u64 = 99;

/// A limit and the first value past it: `(n, n + 1)` for a largest value, `(n, n - 1)` for a least one.
pub fn max(n: u64) -> (u64, u64) {
    (n, n + 1)
}
pub fn min(n: u64) -> (u64, u64) {
    (n, n - 1)
}

/// An accept vector built by `make` at the limit and a reject vector built at the value past it.
pub fn edge(
    v: &mut Vec<Value>,
    (name, rule, what): (&str, &str, &str),
    (limit, past): (u64, u64),
    error: &str,
    make: impl Fn(u64) -> Vec<u8>,
) {
    let inputs = |value| json!({"limit": limit, "value": value});
    let at = make(limit);
    let over = make(past);
    let desc = format!("{what} at its limit, {limit}");
    v.push(ok(
        &format!("{name}-at-limit"),
        &desc,
        inputs(limit),
        Some(rule),
        Some(&at),
        json!({}),
    ));
    let desc = format!("{what} one past its limit: {past}");
    v.push(bad(
        &format!("{name}-past-limit"),
        &desc,
        inputs(past),
        Some(rule),
        Some(&over),
        error,
    ));
}

/// `build(pad)` with the pad that makes it exactly `n` bytes long.
pub fn fit(n: u64, build: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let n = usize::try_from(n).must();
    let est = n.saturating_sub(build(0).len());
    (est.saturating_sub(8)..=est + 8)
        .map(build)
        .find(|x| x.len() == n)
        .must()
}

/// `map` with key 99 holding `pad` zero bytes.
pub fn padded(map: &C, pad: usize) -> C {
    with(map, vec![(PAD_KEY, b(&vec![0; pad]))])
}

/// Encoded size of an unsigned map.
pub fn size(v: &mut Vec<Value>, names: (&str, &str, &str), limit: u64, map: &C) {
    edge(v, names, max(limit), "bad-request", |n| {
        fit(n, |p| padded(map, p).enc())
    });
}

/// Encoded size of a `signed<T>`: the pad is in the body, signed again with `key`.
pub fn size_signed(
    v: &mut Vec<Value>,
    names: (&str, &str, &str),
    limit: u64,
    (key, domain): (&SigningKey, &str),
    body: &C,
) {
    edge(v, names, max(limit), "bad-request", |n| {
        fit(n, |p| Signed::new(key, domain, &padded(body, p)).enc)
    });
}

/// The value at key `k` of a map.
pub fn key(map: &C, k: u64) -> C {
    let C::M(kv) = map else { unreachable!() };
    kv.iter()
        .find(|(x, _)| *x == k)
        .map(|(_, c)| c.clone())
        .must()
}

/// A text of `n` bytes: `prefix` followed by `a`s.
pub fn text(prefix: &str, n: u64) -> C {
    let n = usize::try_from(n).must();
    t(&format!("{prefix}{}", "a".repeat(n - prefix.len())))
}

pub fn run(
    g: &Gen,
    init: &super::init::Init,
    rs: &super::relaystruct::Relaystruct,
    resend: &super::resend::Resend,
    wake: &super::wake::Wake,
) {
    let mut v = Vec::new();
    signed_sizes(&mut v, init, rs);
    sizes(&mut v, g, wake);
    super::limits2::fields(&mut v, g, init, rs, resend);
    super::limits2::lists(&mut v, g, rs);
    g.write(
        "limits",
        "§13",
        "Each limit of §13 that a decoder enforces: an item exactly at the limit (accept) and one just past \
         it (reject). Encoded sizes are reached with an unknown key 99 holding zero bytes; signed items are \
         signed again by the key of the item they were taken from. Text fields are padded with 'a'.",
        v,
    );
}

fn signed_sizes(
    v: &mut Vec<Value>,
    init: &super::init::Init,
    rs: &super::relaystruct::Relaystruct,
) {
    let hold = m(vec![
        (1, b(&rnd16("limits hold transfer"))),
        (2, b(&pk(&init.id_a))),
        (3, rs.scard.c()),
        (4, b(&rnd16("limits hold token"))),
        (6, u(NOW + DAY)),
        (7, u(2)),
        (8, u(4096)),
        (9, b(&init.dev_b)),
    ]);
    let names = ("hold-size", "signed-hold", "encoded signed-hold");
    size_signed(
        v,
        names,
        16 * 1024,
        (&init.id_a, "homeflight/v1/hold"),
        &hold,
    );
    let names = (
        "push-keys-size",
        "signed-push-keys",
        "encoded signed-push-keys",
    );
    let push = (&init.push_sign, "homeflight/v1/push-keys");
    size_signed(v, names, 16 * 1024, push, &parse(&rs.sk_push.body));
}

fn sizes(v: &mut Vec<Value>, g: &Gen, wake: &super::wake::Wake) {
    let wake_token = parse(&wake.tokens[0]);
    size(
        v,
        ("wake-token-size", "wake-token", "encoded wake token"),
        2048,
        &wake_token,
    );
    let invite = m(vec![
        (1, t(ORIGIN)),
        (2, b(&rnd16("limits nameplate"))),
        (3, b(&seed("limits psk"))),
        (4, u(NOW + 600)),
        (5, u(2)),
    ]);
    size(v, ("invite-size", "invite", "encoded invite"), 512, &invite);
    let relay = |name| parse(&g.cbor("relay-api", name));
    let request = 2048 + 2700 + 64;
    let names = ("push-request-size", "push-request", "encoded push-request");
    size(v, names, request, &relay("push-request"));
    let names = ("push-result-size", "push-result", "encoded push-result");
    size(v, names, request, &relay("push-result"));
    let names = (
        "watch-request-size",
        "watch-request",
        "encoded watch-request",
    );
    size(v, names, request, &relay("watch-request"));
    let names = ("wake-request-size", "wake-request", "encoded wake-request");
    size(v, names, request, &relay("wake-request"));
    let names = ("relay-error-size", "relay-error", "encoded relay-error");
    size(v, names, 256, &relay("relay-error-auth"));
    let names = ("capabilities-size", "capabilities", "encoded capabilities");
    size(v, names, 16 * 1024 + 2048, &relay("capabilities"));
}
