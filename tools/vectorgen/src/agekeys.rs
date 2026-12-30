//! age keys and the fixture store.

use crate::prelude::*;

pub fn bech(hrp: &str, data: &[u8]) -> String {
    age_core::primitives::bech32_encode(bech32::Hrp::parse(hrp).must(), data).to_uppercase()
}

pub struct AgeKey {
    pub secret: String,
    pub identity: Box<dyn age::Identity>,
    pub recipient: Box<dyn age::Recipient>,
    pub public: String,
}
pub fn pq_key(label: &str) -> AgeKey {
    let secret = bech("age-secret-key-pq-", &seed(label));
    let id = age::pq::Identity::from_str(&secret).must();
    let r = id.to_public();
    AgeKey {
        secret,
        public: r.to_string(),
        identity: Box::new(id),
        recipient: Box::new(r),
    }
}
pub fn x25519_key(label: &str) -> AgeKey {
    let secret = bech("age-secret-key-", &seed(label));
    let id = age::x25519::Identity::from_str(&secret).must();
    let r = id.to_public();
    AgeKey {
        secret,
        public: r.to_string(),
        identity: Box::new(id),
        recipient: Box::new(r),
    }
}
/// Bytes of the random "grease" stanza age 0.13 adds to every header (at most 190).
pub fn grease_len(ct: &[u8]) -> usize {
    let end = ct.windows(4).position(|w| w == b"\n---").must();
    let header = std::str::from_utf8(&ct[..=end]).must();
    let start = header
        .find("-grease")
        .map_or(header.len(), |i| header[..i].rfind("\n-> ").must() + 1);
    let stop = header[start..]
        .find("\n-> ")
        .map_or(header.len(), |i| start + i + 1);
    stop - start
}
pub const GREASE_MAX: usize = 190;

pub fn age_open(key: &AgeKey, ct: &[u8]) -> Option<Vec<u8>> {
    let d = age::Decryptor::new(ct).ok()?;
    let mut r = d.decrypt(std::iter::once(key.identity.as_ref())).ok()?;
    let mut v = Vec::new();
    r.read_to_end(&mut v).ok()?;
    Some(v)
}

pub struct Gen {
    pub out: PathBuf,
    /// Every vector written so far, with its family, for families built from others' items.
    pub seen: std::cell::RefCell<Vec<(String, Value)>>,
}
impl Gen {
    /// The age object for `pt` sealed to `key`: the stored fixture if it still opens to
    /// `pt`, otherwise a fresh encryption that is stored for the next runs.
    pub fn seal(&self, name: &str, key: &AgeKey, pt: &[u8]) -> Vec<u8> {
        let path = self.out.join("age").join(format!("{name}.age"));
        if let Ok(ct) = fs::read(&path)
            && age_open(key, &ct).as_deref() == Some(pt)
        {
            return ct;
        }
        let e = age::Encryptor::with_recipients(std::iter::once(key.recipient.as_ref())).must();
        let mut ct = Vec::new();
        let mut w = e.wrap_output(&mut ct).must();
        w.write_all(pt).must();
        w.finish().must();
        fs::create_dir_all(path.parent().must()).must();
        fs::write(&path, &ct).must();
        ct
    }
    pub fn write(&self, family: &str, spec: &str, notes: &str, vectors: impl Into<Vec<Value>>) {
        let vectors = vectors.into();
        let mut seen = self.seen.borrow_mut();
        seen.extend(vectors.iter().map(|v| (family.to_string(), v.clone())));
        let doc = json!({"family": family, "spec": spec, "notes": notes, "vectors": vectors});
        let text = serde_json::to_string_pretty(&doc).must() + "\n";
        fs::write(self.out.join(format!("{family}.json")), text).must();
    }
    /// The item of vector `name` of `family`, written earlier in this run.
    pub fn cbor(&self, family: &str, name: &str) -> Vec<u8> {
        let seen = self.seen.borrow();
        let (_, v) = seen
            .iter()
            .find(|(f, v)| f == family && v["name"] == name)
            .must();
        hex::decode(v["cbor"].as_str().must()).must()
    }
}
