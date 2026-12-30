//! `Opener::chunk` on mutated chunk objects of the `manifest-kind1` transfer. The first input byte picks the
//! manifest: bit 0 clear keeps the vector's chunk hash (a changed chunk must be refused before any write);
//! set, the manifest is signed again with the hash of the input, so that decryption, the length and padding
//! checks and the file hash run. Never panics; a refused chunk never commits; an accepted one commits once;
//! `finish` accepts only when the committed bytes hash to the file's BLAKE3.
#![no_main]

use std::str::FromStr;
use std::sync::OnceLock;

use hf_crypto::Error;
use hf_crypto::envelope::{ChunkSink, Opener, PrekeySecret, TagKey};
use hf_crypto::ids::device_id;
use hf_crypto::keys::IdentityKey;
use hf_proto::common::Id16;
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::envelope::manifest::SignedManifest;
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

const VECTORS: &str = include_str!("../../spec/vectors/manifest.json");

struct Fixture {
    inputs: Value,
    head: Vec<u8>,
    header: EnvelopeHeader,
    manifest: SignedManifest,
    chunk: Vec<u8>,
}

fn unhex(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().unwrap_or_default()).unwrap_or_default()
}

fn fixture() -> Option<&'static Fixture> {
    static F: OnceLock<Option<Fixture>> = OnceLock::new();
    F.get_or_init(|| {
        let family: Value = serde_json::from_str(VECTORS).ok()?;
        let v = family["vectors"]
            .as_array()?
            .iter()
            .find(|v| v["name"] == "manifest-kind1")?;
        let head = unhex(&v["outputs"]["head"]);
        Some(Fixture {
            header: Head::decode(&head).ok()?.header,
            manifest: SignedManifest::decode(&unhex(&v["cbor"])).ok()?,
            chunk: unhex(&v["inputs"]["chunk_object_1"]),
            inputs: v["inputs"].clone(),
            head,
        })
    })
    .as_ref()
}

/// `padded` sealed to the receiver's prekey in a head with `header`.
fn seal_head(f: &Fixture, padded: &[u8]) -> Option<Vec<u8>> {
    let to = age::pq::Recipient::from_str(f.inputs["recipient_prekey"].as_str()?).ok()?;
    let mut object = Vec::new();
    let enc = age::Encryptor::with_recipients(std::iter::once(&to as &dyn age::Recipient)).ok()?;
    let mut w = enc.wrap_output(&mut object).ok()?;
    std::io::Write::write_all(&mut w, padded).ok()?;
    w.finish().ok()?;
    Some(
        Head {
            header: f.header.clone(),
            manifest: object,
            ..Head::default()
        }
        .encode(),
    )
}

/// Records what the opener does; `pending` is what `write` got since the last `commit` or `abort`.
#[derive(Default)]
struct Recorder {
    pending: Vec<u8>,
    committed: Vec<u8>,
    commits: usize,
    aborts: usize,
    writes: usize,
}

impl ChunkSink for Recorder {
    fn write(&mut self, _: usize, data: &[u8]) -> Result<(), Error> {
        self.writes += 1;
        self.pending.extend_from_slice(data);
        Ok(())
    }

    fn commit(&mut self) -> Result<(), Error> {
        self.commits += 1;
        self.committed.append(&mut self.pending);
        Ok(())
    }

    fn abort(&mut self) {
        self.aborts += 1;
        self.pending.clear();
    }
}

fn run(f: &Fixture, head: &[u8], chunk: &[u8], hash_kept: bool) -> Option<()> {
    let k = &f.inputs;
    let prekey = PrekeySecret::from_secret(k["recipient_prekey_identity"].as_str()?).ok()?;
    let own = device_id(&unhex(&k["recipient_identity_pk"]).try_into().ok()?);
    let sender: [u8; 32] = unhex(&k["sender_identity_pk"]).try_into().ok()?;
    let token: [u8; 16] = unhex(&k["send_token"]).try_into().ok()?;
    let head = Head::receive(head).ok()?;
    let now = k["now"].as_u64()?;
    let mut opener = Opener::open(&head, &prekey, &own as &Id16, now, |m| {
        (m.sender == sender).then_some(TagKey::Token(token))
    })
    .ok()?;
    let mut sink = Recorder::default();
    let accepted = opener.chunk(1, chunk, &mut sink).is_ok();
    if accepted {
        assert_eq!((sink.commits, sink.aborts), (1, 0));
    } else {
        assert_eq!(sink.commits, 0, "commit of a refused chunk");
    }
    if hash_kept && chunk != f.chunk.as_slice() {
        assert!(
            !accepted && sink.writes == 0,
            "changed chunk reached the sink"
        );
    }
    if let Ok(done) = opener.finish() {
        let want = done.files.as_ref()?.first()?.hash;
        assert_eq!(*blake3::hash(&sink.committed).as_bytes(), want);
    }
    Some(())
}

fuzz_target!(|data: &[u8]| {
    let (Some(f), Some((mode, chunk))) = (fixture(), data.split_first()) else {
        return;
    };
    if mode & 1 == 0 {
        let _ = run(f, &f.head, chunk, true);
        return;
    }
    let Some(seed) = f.inputs["sender_identity_seed"]
        .as_str()
        .and_then(|s| hex::decode(s).ok())
    else {
        return;
    };
    let Ok(seed) = seed.try_into() else { return };
    let mut m = f.manifest.unverified().clone();
    m.chunks = Some(vec![*blake3::hash(chunk).as_bytes()]);
    let resigned = IdentityKey::from_seed(&seed).sign(m);
    if let Some(head) = seal_head(f, &resigned.encode_padded()) {
        let _ = run(f, &head, chunk, false);
    }
});
