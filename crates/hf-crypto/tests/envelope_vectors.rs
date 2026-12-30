//! The envelope vectors of `manifest.json`, `chunks.json` and `resend.json` through [`Opener`]: the
//! accepted heads open and their chunks give the files back; every rejected manifest, sealed into a head
//! with the header its vector gives, is `Rejected`; chunks that fail step 9 never reach the output.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    missing_docs
)]

mod support;

use std::str::FromStr;

use hf_crypto::Error;
use hf_crypto::envelope::{ChunkSink, Opener, PrekeySecret, TagKey};
use hf_crypto::ids::device_id;
use hf_crypto::kdf::signed_hash;
use hf_crypto::keys::IdentityKey;
use hf_proto::common::{Id16, PublicKey, Verified};
use hf_proto::envelope::chunk::{chunk_count, chunk_len};
use hf_proto::envelope::header::{EnvelopeHeader, Head};
use hf_proto::envelope::manifest::{KIND_CONTROL, Manifest, SignedManifest};
use serde_json::Value;
use support::{arr, cbor, find, load, unhex};

/// Who opens a head: the receiver's prekey and device, the sender it expects and that sender's tag key.
struct Receiver {
    prekey: PrekeySecret,
    own: Id16,
    sender: PublicKey,
    token: [u8; 16],
    now: u64,
}

impl Receiver {
    fn open(&self, head: &[u8]) -> Result<Opener<'_>, Error> {
        let head = Head::receive(head)?;
        Opener::open(&head, &self.prekey, &self.own, self.now, |m| {
            (m.sender == self.sender).then_some(TagKey::Token(self.token))
        })
    }

    /// Opens `head`, feeds `chunks` in order and returns the manifest and each file's bytes.
    fn receive(
        &self,
        head: &[u8],
        chunks: &[Vec<u8>],
    ) -> Result<(Verified<Manifest>, Vec<Vec<u8>>), Error> {
        let mut opener = self.open(head)?;
        let mut out = Out::default();
        for (i, object) in chunks.iter().enumerate() {
            opener.chunk(i as u64 + 1, object, &mut out)?;
        }
        Ok((opener.finish()?, out.files))
    }
}

/// Keeps each file's committed bytes and counts what was written.
#[derive(Default)]
struct Out {
    files: Vec<Vec<u8>>,
    pending: Vec<(usize, Vec<u8>)>,
    written: usize,
}

impl Out {
    fn committed(&self) -> usize {
        self.files.iter().map(Vec::len).sum()
    }
}

impl ChunkSink for Out {
    fn write(&mut self, file: usize, data: &[u8]) -> Result<(), Error> {
        self.written += data.len();
        self.pending.push((file, data.to_vec()));
        Ok(())
    }

    fn commit(&mut self) -> Result<(), Error> {
        for (f, data) in self.pending.drain(..) {
            self.files.resize(self.files.len().max(f + 1), Vec::new());
            self.files[f].extend_from_slice(&data);
        }
        Ok(())
    }

    fn abort(&mut self) {
        self.pending.clear();
    }
}

fn kind1() -> Value {
    find("manifest", "manifest-kind1")
}

/// B receiving from A, as in `manifest-kind1`.
fn b_from_a(now: u64) -> Receiver {
    let k = &kind1()["inputs"];
    Receiver {
        prekey: PrekeySecret::from_secret(k["recipient_prekey_identity"].as_str().unwrap())
            .unwrap(),
        own: device_id(&arr(&k["recipient_identity_pk"])),
        sender: arr(&k["sender_identity_pk"]),
        token: arr(&k["send_token"]),
        now,
    }
}

fn kind1_files() -> Vec<Vec<u8>> {
    let files = &kind1()["inputs"]["files"];
    files
        .as_array()
        .unwrap()
        .iter()
        .map(|f| unhex(&f["content"]))
        .collect()
}

fn chunk1() -> Vec<u8> {
    unhex(&kind1()["inputs"]["chunk_object_1"])
}

/// `padded` sealed to B's prekey in a head with `header`.
fn head_with(header: &EnvelopeHeader, padded: &[u8]) -> Vec<u8> {
    let to = age::pq::Recipient::from_str(kind1()["inputs"]["recipient_prekey"].as_str().unwrap())
        .unwrap();
    let mut object = Vec::new();
    let encryptor =
        age::Encryptor::with_recipients(std::iter::once(&to as &dyn age::Recipient)).unwrap();
    let mut w = encryptor.wrap_output(&mut object).unwrap();
    std::io::Write::write_all(&mut w, padded).unwrap();
    w.finish().unwrap();
    Head {
        header: header.clone(),
        manifest: object,
        ..Head::default()
    }
    .encode()
}

fn kind1_header() -> EnvelopeHeader {
    Head::decode(&unhex(&kind1()["outputs"]["head"]))
        .unwrap()
        .header
}

#[test]
fn kind1_head_and_chunk_give_the_files() {
    let v = kind1();
    let b = b_from_a(v["inputs"]["now"].as_u64().unwrap());
    let (manifest, files) = b
        .receive(&unhex(&v["outputs"]["head"]), &[chunk1()])
        .unwrap();
    assert_eq!(files, kind1_files());
    assert_eq!(
        signed_hash(manifest.signed()),
        arr::<32>(&v["outputs"]["manifest_hash"])
    );
    let body = find("chunks", "body-and-chunk");
    assert_eq!(
        *blake3::hash(&chunk1()).as_bytes(),
        arr::<32>(&body["outputs"]["chunk_hash_1"])
    );
    assert_eq!(unhex(&body["outputs"]["chunk_object_1"]), chunk1());
    let mut padded = files.concat();
    padded.resize(manifest.padded_size.unwrap() as usize, 0);
    assert_eq!(padded, unhex(&body["outputs"]["body_plaintext"]));
}

#[test]
fn kind1_head_refused_for_another_relation_device_or_prekey() {
    let head = unhex(&kind1()["outputs"]["head"]);
    let mut b = b_from_a(1_797_120_000);
    b.token[0] ^= 1;
    assert_eq!(b.open(&head).err(), Some(Error::Rejected), "token");
    let mut b = b_from_a(1_797_120_000);
    b.sender[0] ^= 1;
    assert_eq!(
        b.open(&head).err(),
        Some(Error::Rejected),
        "sender not a relation"
    );
    let mut b = b_from_a(1_797_120_000);
    b.own[0] ^= 1;
    assert_eq!(b.open(&head).err(), Some(Error::Rejected), "device");
    let mut b = b_from_a(1_797_120_000);
    b.prekey = PrekeySecret::generate();
    assert_eq!(b.open(&head).err(), Some(Error::Rejected), "prekey");
}

#[test]
fn chunk_hash_mismatch_is_refused_and_can_be_retried() {
    let v = find("chunks", "chunk-hash-mismatch");
    let b = b_from_a(1_797_120_000);
    let mut opener = b.open(&unhex(&kind1()["outputs"]["head"])).unwrap();
    let mut out = Out::default();
    let bad = unhex(&v["inputs"]["chunk_object"]);
    assert_eq!(opener.chunk(1, &bad, &mut out), Err(Error::Rejected));
    assert_eq!(out.written, 0, "refused before decrypting");
    assert_eq!(
        opener.chunk(2, &chunk1(), &mut out),
        Err(Error::Rejected),
        "index"
    );
    opener.chunk(1, &chunk1(), &mut out).unwrap();
    assert_eq!(out.committed(), 313);
    opener.finish().unwrap();
}

#[test]
fn chunk_plaintext_length_is_refused() {
    let v = find("chunks", "chunk-plaintext-length");
    let short = unhex(&v["inputs"]["chunk_object"]);
    // The kind-1 manifest with its chunk hash pointing at the short chunk, signed again by A, so that
    // only the length check can fail.
    let k = &kind1()["inputs"];
    let signed = SignedManifest::decode(&cbor(&kind1())).unwrap();
    let mut m = signed.unverified().clone();
    m.chunks = Some(vec![*blake3::hash(&short).as_bytes()]);
    let resigned = IdentityKey::from_seed(&arr(&k["sender_identity_seed"])).sign(m);
    let head = head_with(&kind1_header(), &resigned.encode_padded());
    let b = b_from_a(1_797_120_000);
    let mut opener = b.open(&head).unwrap();
    let mut out = Out::default();
    assert_eq!(opener.chunk(1, &short, &mut out), Err(Error::Rejected));
    assert_eq!(out.committed(), 0);
    assert_eq!(
        opener.finish().err(),
        Some(Error::Rejected),
        "no chunk accepted"
    );
}

#[test]
fn every_rejected_manifest_is_rejected_when_sealed() {
    let k1 = kind1();
    let control = head_with(
        &kind1_header(),
        &SignedManifest::decode(&cbor(&k1)).unwrap().encode_padded(),
    );
    assert!(
        b_from_a(1_797_120_000).open(&control).is_ok(),
        "the harness accepts manifest-kind1"
    );
    let mut checked = 0;
    for v in load("manifest").iter().filter(|v| v["expect"] == "reject") {
        let name = v["name"].as_str().unwrap();
        let inputs = &v["inputs"];
        let (header, padded) = if inputs["plaintext"].is_string() {
            (kind1_header(), unhex(&inputs["plaintext"]))
        } else {
            let header = EnvelopeHeader::decode(&unhex(&inputs["header"])).unwrap();
            let body = cbor(v);
            let mut padded = body.clone();
            let len = hf_proto::envelope::padme::padme(body.len() as u64).unwrap();
            padded.resize(len as usize, 0);
            (header, padded)
        };
        let b = b_from_a(inputs["now"].as_u64().unwrap_or(1_797_120_000));
        assert_eq!(
            b.open(&head_with(&header, &padded)).err(),
            Some(Error::Rejected),
            "{name}"
        );
        checked += 1;
    }
    assert_eq!(checked, 16);
}

#[test]
fn kind2_heads_open_with_no_chunks() {
    let ack = find("manifest", "manifest-kind2-ack");
    let a = Receiver {
        prekey: PrekeySecret::from_secret(ack["outputs"]["age_identity"].as_str().unwrap())
            .unwrap(),
        own: device_id(&arr(&kind1()["inputs"]["sender_identity_pk"])),
        sender: arr(&ack["inputs"]["sender_identity_pk"]),
        token: arr(&ack["inputs"]["send_token"]),
        now: ack["inputs"]["now"].as_u64().unwrap(),
    };
    let mut opener = a.open(&unhex(&ack["outputs"]["head"])).unwrap();
    assert_eq!(opener.manifest().kind, KIND_CONTROL);
    assert_eq!(
        opener.chunk(1, &chunk1(), &mut Out::default()),
        Err(Error::Rejected),
        "kind 2 has no chunks"
    );
    assert!(opener.finish().unwrap().control.is_some());

    let notice = find("manifest", "manifest-kind2-wake-notice");
    let mut b = b_from_a(notice["inputs"]["now"].as_u64().unwrap());
    b.token = arr(&notice["inputs"]["send_token"]);
    let (m, files) = b.receive(&unhex(&notice["outputs"]["head"]), &[]).unwrap();
    assert_eq!(m.transfer_id, arr::<16>(&notice["inputs"]["transfer_id"]));
    assert!(files.is_empty());
}

#[test]
fn resent_manifest_opens_with_the_new_prekey() {
    let v = find("resend", "resent-manifest");
    let mut b = b_from_a(v["inputs"]["now"].as_u64().unwrap());
    b.prekey = PrekeySecret::from_secret(v["outputs"]["age_identity"].as_str().unwrap()).unwrap();
    let chunk = unhex(&v["inputs"]["chunk_object_1"]);
    let (m, files) = b.receive(&unhex(&v["outputs"]["head"]), &[chunk]).unwrap();
    assert_eq!(m.resend, 1);
    assert_eq!(m.transfer_id, arr::<16>(&kind1()["inputs"]["transfer_id"]));
    assert_eq!(
        signed_hash(m.signed()),
        arr::<32>(&v["outputs"]["manifest_hash"])
    );
    assert_eq!(files, kind1_files());
    // The original prekey no longer opens it.
    assert_eq!(
        b_from_a(b.now).open(&unhex(&v["outputs"]["head"])).err(),
        Some(Error::Rejected)
    );
}

#[test]
fn chunk_counts() {
    for v in load("chunks")
        .iter()
        .filter(|v| v["name"].as_str().unwrap().starts_with("chunk-count"))
    {
        let padded = v["inputs"]["padded_size"].as_u64().unwrap();
        if v["expect"] == "accept" {
            let n = v["outputs"]["chunk_count"].as_u64().unwrap();
            assert_eq!(chunk_count(padded), Ok(n));
            assert_eq!(
                chunk_len(padded, n).unwrap_or(0),
                v["outputs"]["last_chunk_length"].as_u64().unwrap()
            );
        } else {
            assert_eq!(chunk_count(padded), Err(Error::Rejected));
        }
    }
}
