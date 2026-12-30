//! age objects with exactly one `age::pq` recipient (wire.md §1, §4.3, §4.4).

use std::io::{self, Read, Write};
use std::iter;
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};

use age::stream::StreamWriter;
use zeroize::Zeroizing;

use crate::Error;

/// How much plaintext goes into age, or comes out of it, at a time: one STREAM segment.
pub(crate) const PIECE: usize = 64 * 1024;

/// The `age::pq` recipient of a prekey string (§3.2 rule 3).
pub(crate) fn recipient(s: &str) -> Result<age::pq::Recipient, Error> {
    age::pq::Recipient::from_str(s).map_err(|_| Error::Rejected)
}

/// The ciphertext age has written and nobody has taken yet: at most one segment and the age header.
#[derive(Clone, Default)]
struct Spill(Arc<Mutex<Vec<u8>>>);

impl Write for Spill {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Spill {
    /// Hands what age wrote to `out` and forgets it.
    fn drain(&self, out: &mut impl FnMut(&[u8]) -> Result<(), Error>) -> Result<(), Error> {
        let mut bytes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let got = out(&bytes);
        bytes.clear();
        got
    }
}

/// One age object being written: its plaintext goes in as it arrives and its ciphertext goes out to the
/// caller a segment at a time, so that neither side ever holds the whole object.
pub(crate) struct ObjectWriter {
    stream: StreamWriter<Spill>,
    spill: Spill,
    len: u64,
}

impl ObjectWriter {
    /// A new object with its own file key, sealed to `to`. Its age header goes out with the first write.
    pub(crate) fn new(to: &age::pq::Recipient) -> Result<Self, Error> {
        let encryptor = age::Encryptor::with_recipients(iter::once(to as &dyn age::Recipient))
            .map_err(|_| Error::Internal)?;
        let spill = Spill::default();
        let stream = encryptor
            .wrap_output(spill.clone())
            .map_err(|_| Error::Internal)?;
        Ok(ObjectWriter {
            stream,
            spill,
            len: 0,
        })
    }

    /// Plaintext bytes written so far.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Encrypts `data`, giving `out` the ciphertext as it is produced.
    pub(crate) fn write(
        &mut self,
        data: &[u8],
        out: &mut impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        for piece in data.chunks(PIECE) {
            self.stream.write_all(piece).map_err(|_| Error::Internal)?;
            self.len += piece.len() as u64;
            self.spill.drain(out)?;
        }
        Ok(())
    }

    /// Ends the object, giving `out` its last bytes.
    pub(crate) fn finish(
        self,
        out: &mut impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.stream.finish().map_err(|_| Error::Internal)?;
        self.spill.drain(out)
    }
}

/// `plaintext` as one age object sealed to `to`.
pub(crate) fn seal(to: &age::pq::Recipient, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
    let mut object = Vec::with_capacity(plaintext.len() + PIECE);
    let mut out = |b: &[u8]| {
        object.extend_from_slice(b);
        Ok(())
    };
    let mut w = ObjectWriter::new(to)?;
    w.write(plaintext, &mut out)?;
    w.finish(&mut out)?;
    Ok(object)
}

/// A reader of the plaintext of `object`, opened with `identity`. age checks each 64 KiB segment before it
/// returns its bytes, and the end of the object last.
pub(crate) fn reader<'o>(
    identity: &age::pq::Identity,
    object: &'o [u8],
) -> Result<impl Read + 'o, Error> {
    let decryptor = age::Decryptor::new(object).map_err(|_| Error::Rejected)?;
    decryptor
        .decrypt(iter::once(identity as &dyn age::Identity))
        .map_err(|_| Error::Rejected)
}

/// The plaintext of `object` opened with `identity`, refused once it passes `max` bytes, so that no more
/// than `max + 1` bytes are ever held. Zeroized when dropped.
pub(crate) fn open(
    identity: &age::pq::Identity,
    object: &[u8],
    max: u64,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut plaintext = Zeroizing::new(Vec::new());
    reader(identity, object)?
        .take(max.saturating_add(1))
        .read_to_end(&mut plaintext)
        .map_err(|_| Error::Rejected)?;
    if plaintext.len() as u64 > max {
        return Err(Error::Rejected);
    }
    Ok(plaintext)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use serde_json::Value;

    use super::{open, recipient, seal};
    use crate::envelope::PrekeySecret;

    fn vectors() -> Vec<Value> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/vectors/age.json");
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        doc["vectors"].as_array().unwrap().clone()
    }

    fn bytes(v: &Value) -> Vec<u8> {
        hex::decode(v.as_str().unwrap()).unwrap()
    }

    fn try_open(identity: &str, object: &[u8]) -> Option<Vec<u8>> {
        let key = PrekeySecret::from_secret(identity).unwrap();
        open(&key.0, object, 1 << 20).ok().map(|p| p.to_vec())
    }

    #[test]
    fn age_vectors() {
        for v in vectors() {
            let name = v["name"].as_str().unwrap();
            match name {
                "pq-decrypt" => {
                    let out = &v["outputs"];
                    let id = out["age_identity"].as_str().unwrap();
                    let key = PrekeySecret::from_secret(id).unwrap();
                    assert_eq!(key.recipient(), out["recipient"].as_str().unwrap());
                    let got = try_open(id, &bytes(&out["age_object"]));
                    assert_eq!(got, Some(bytes(&out["plaintext"])), "{name}");
                }
                "pq-wrong-identity" | "pq-truncated" => {
                    let inp = &v["inputs"];
                    let got = try_open(
                        inp["age_identity"].as_str().unwrap(),
                        &bytes(&inp["age_object"]),
                    );
                    assert_eq!(got, None, "{name}");
                }
                // The X25519 recipient is the `hf-push` sealed box (§11), not an envelope.
                "x25519-decrypt" => {}
                _ => panic!("unknown age vector {name}"),
            }
        }
    }

    #[test]
    fn round_trip_and_limit() {
        let key = PrekeySecret::generate();
        let to = recipient(&key.recipient()).unwrap();
        let object = seal(&to, b"twelve bytes").unwrap();
        assert_eq!(
            open(&key.0, &object, 12).unwrap().as_slice(),
            b"twelve bytes"
        );
        assert!(open(&key.0, &object, 11).is_err());
        assert!(recipient("age1notarecipient").is_err());
    }
}
