//! Loading `spec/vectors/*.json` as plain JSON.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::missing_panics_doc
)]

pub mod items;

use serde_json::Value;

/// The vectors of `spec/vectors/<file>.json`.
pub fn load(file: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../spec/vectors/{file}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).expect("vector file");
    let family: Value = serde_json::from_str(&text).expect("vector json");
    family["vectors"].as_array().expect("vectors").clone()
}

/// The vector called `name` in `file`.
pub fn find(file: &str, name: &str) -> Value {
    load(file)
        .into_iter()
        .find(|v| v["name"] == name)
        .unwrap_or_else(|| panic!("{file}: no vector {name}"))
}

/// Hex bytes at `v[a][b]`.
pub fn hex_at(v: &Value, a: &str, b: &str) -> Vec<u8> {
    unhex(&v[a][b])
}

/// Hex bytes of a JSON string.
pub fn unhex(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))).unwrap()
}

/// A fixed-size array from hex.
pub fn arr<const N: usize>(v: &Value) -> [u8; N] {
    unhex(v).try_into().unwrap()
}

/// The vector's `cbor`.
pub fn cbor(v: &Value) -> Vec<u8> {
    unhex(&v["cbor"])
}

/// Whether the vector expects acceptance.
pub fn accept(v: &Value) -> bool {
    v["expect"] == "accept"
}
