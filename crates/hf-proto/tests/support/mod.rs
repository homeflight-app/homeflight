//! Loading `spec/vectors/*.json`.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::missing_panics_doc
)]

use serde::Deserialize;
use serde_json::Value;

/// One vector of a family file.
#[derive(Deserialize)]
pub struct Vector {
    pub name: String,
    pub expect: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub cddl: Option<String>,
    #[serde(default)]
    pub cbor: Option<String>,
    #[serde(default)]
    pub inputs: Value,
    #[serde(default)]
    pub outputs: Value,
    #[serde(default)]
    pub parts: Vec<Part>,
}

/// An item embedded in a vector.
#[derive(Deserialize)]
pub struct Part {
    pub cddl: String,
    pub cbor: String,
}

#[derive(Deserialize)]
struct Family {
    vectors: Vec<Vector>,
}

/// The vectors of `spec/vectors/<file>.json`.
pub fn load(file: &str) -> Vec<Vector> {
    let path = format!(
        "{}/../../spec/vectors/{file}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).expect("vector file");
    let family: Family = serde_json::from_str(&text).expect("vector json");
    assert!(!family.vectors.is_empty(), "{path} has no vectors");
    family.vectors
}

impl Vector {
    pub fn accept(&self) -> bool {
        match self.expect.as_str() {
            "accept" => true,
            "reject" => false,
            other => panic!("{}: unknown expect {other}", self.name),
        }
    }

    pub fn cbor(&self) -> Vec<u8> {
        hex::decode(self.cbor.as_ref().expect("cbor")).unwrap()
    }

    pub fn error(&self) -> &str {
        self.error.as_deref().expect("error")
    }

    pub fn input_hex(&self, key: &str) -> Vec<u8> {
        hex::decode(self.inputs[key].as_str().expect(key)).unwrap()
    }

    pub fn output_hex(&self, key: &str) -> Vec<u8> {
        hex::decode(self.outputs[key].as_str().expect(key)).unwrap()
    }

    pub fn input_u64(&self, key: &str) -> u64 {
        self.inputs[key].as_u64().expect(key)
    }

    pub fn output_u64(&self, key: &str) -> u64 {
        self.outputs[key].as_u64().expect(key)
    }

    /// Checks that `result` matches the vector: the round trip for an accept, the error name for a reject.
    pub fn check<T>(&self, result: Result<T, hf_proto::Error>, encode: impl Fn(&T) -> Vec<u8>) {
        match result {
            Ok(v) if self.accept() => {
                assert_eq!(
                    hex::encode(encode(&v)),
                    hex::encode(self.cbor()),
                    "{}",
                    self.name
                );
            }
            Ok(_) => panic!("{}: accepted, expected {}", self.name, self.error()),
            Err(e) if self.accept() => panic!("{}: rejected with {e}", self.name),
            Err(e) => assert_eq!(e.name(), self.error(), "{}", self.name),
        }
    }
}
