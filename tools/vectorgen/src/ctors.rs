//! Vector constructors.

use crate::prelude::*;

pub fn ok(
    name: &str,
    desc: &str,
    inputs: impl Into<Value>,
    rule: Option<&str>,
    cbor: Option<&[u8]>,
    outputs: impl Into<Value>,
) -> Value {
    let (inputs, outputs): (Value, Value) = (inputs.into(), outputs.into());
    json!({"name": name, "description": desc, "expect": "accept", "inputs": inputs,
           "cddl": rule, "cbor": cbor.map(h), "outputs": outputs})
}
pub fn bad(
    name: &str,
    desc: &str,
    inputs: impl Into<Value>,
    rule: Option<&str>,
    cbor: Option<&[u8]>,
    error: &str,
) -> Value {
    let inputs: Value = inputs.into();
    json!({"name": name, "description": desc, "expect": "reject", "inputs": inputs,
           "cddl": rule, "cbor": cbor.map(h), "error": error})
}
/// Adds embedded items (the body of a `signed<T>`, a control map) checked against their own rule.
pub fn parts(mut v: Value, p: &[(&str, &[u8])]) -> Value {
    v["parts"] = p
        .iter()
        .map(|(r, c)| json!({"cddl": r, "cbor": h(c)}))
        .collect();
    v
}
pub fn sig_out(domain: &str, k: &SigningKey, s: &Signed) -> Value {
    json!({"domain": domain, "signer_public_key": h(&pk(k)), "body": h(&s.body),
           "signed_message": h(&tbs(domain, &s.body)), "signature": h(&s.sig), "hash": h(&s.hash())})
}

/// A manifest file entry.
pub fn fe(name: &str, data: &[u8], media: &str, mtime: u64) -> C {
    m(vec![
        (1, t(name)),
        (2, u(data.len() as u64)),
        (3, t(media)),
        (4, u(mtime)),
        (5, b(&hash(data))),
    ])
}
