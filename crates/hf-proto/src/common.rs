//! Shared building blocks (wire.md §2, `common.cddl`): integer-keyed maps with `crit`, `signed<T>` and the
//! exact bytes to sign and hash.

use crate::Error;
use crate::cbor::{Reader, write_array_head, write_bytes, write_map_head, write_uint};
use crate::limits::MAX_CRIT_KEYS;

/// A 16-byte identifier (`id16`).
pub type Id16 = [u8; 16];
/// A 32-byte hash (`hash32`).
pub type Hash32 = [u8; 32];
/// An Ed25519 public key.
pub type PublicKey = [u8; 32];
/// An Ed25519 signature.
pub type Signature = [u8; 64];
/// A send token (§8.2).
pub type SendToken = [u8; 16];

/// What a decoder keeps of an extensible map besides its known fields, so that it re-encodes byte for byte.
/// Decoders ignore unknown keys (§2.2 rule 1); they are kept only to be written back. Only the decoder fills
/// it, so an encoder cannot emit a duplicate or unchecked key through it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ext {
    crit: Vec<u64>,
    unknown: Vec<(u64, Vec<u8>)>,
}

impl Ext {
    /// Key 0, `crit`, as received (only in maps whose schema has it). Never empty when present: an empty
    /// `crit` is malformed (`crit = [1*16 uint]`), so empty means absent.
    #[must_use]
    pub fn crit(&self) -> &[u64] {
        &self.crit
    }

    /// Unknown non-critical keys with the encoded bytes of their values, in key order.
    #[must_use]
    pub fn unknown(&self) -> &[(u64, Vec<u8>)] {
        &self.unknown
    }
}

/// A message with a CBOR encoding.
pub trait Message: Sized {
    /// Reads one item.
    ///
    /// # Errors
    /// The §12 error of the first rule the item breaks.
    fn read(r: &mut Reader<'_>) -> Result<Self, Error>;

    /// Appends the deterministic encoding.
    fn write(&self, out: &mut Vec<u8>);
}

/// A message signed as the body of a `signed<T>` (§2.3).
///
/// The rule: [`Signable::bytes_to_sign`] is only for *producing* a signature over a value built locally.
/// Verification always uses the bytes received, [`Signed::signed_bytes`], and never re-encodes the decoded
/// value (§2.3 rule 2): the two need not be equal.
pub trait Signable: Message {
    /// The domain string of §14.
    const DOMAIN: &'static str;
    /// The largest encoded `signed<Self>` accepted (§13).
    const MAX_SIGNED: u64;

    /// `DOMAIN || 0x00 || encoding`: the bytes a signer signs for this value. Never used to verify.
    fn bytes_to_sign(&self) -> Vec<u8> {
        let mut body = Vec::new();
        self.write(&mut body);
        signing_input(Self::DOMAIN, &body)
    }
}

/// `domain || 0x00 || body` (§2.3 rules 2 and 3).
#[must_use]
pub fn signing_input(domain: &str, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(domain.len() + 1 + body.len());
    out.extend_from_slice(domain.as_bytes());
    out.push(0);
    out.extend_from_slice(body);
    out
}

/// Reads an integer-keyed map (§2.1 rule 6, §2.2). `crit_known` is `Some(known keys)` when the schema has
/// key 0: then a `crit` listing a key outside it fails with `CriticalUnknown`. `field` reads the value of a
/// known key and returns `true`, or returns `false` for a key it does not know, which is skipped (checked)
/// and kept in `ext`. Keys MUST be strictly increasing.
///
/// # Errors
/// `BadRequest` on a malformed map, `CriticalUnknown` as above, or any error of `field`.
pub fn read_map<'b>(
    r: &mut Reader<'b>,
    crit_known: Option<&[u64]>,
    ext: &mut Ext,
    mut field: impl FnMut(u64, &mut Reader<'b>) -> Result<bool, Error>,
) -> Result<(), Error> {
    let n = r.map()?;
    let mut previous = None;
    for _ in 0..n {
        let key = r.uint()?;
        if previous.is_some_and(|p| key <= p) {
            return Err(Error::BadRequest);
        }
        previous = Some(key);
        match crit_known {
            Some(known) if key == 0 => ext.crit = read_crit(r, known)?,
            _ => {
                if !field(key, r)? {
                    let raw = r.skip()?;
                    ext.unknown.push((key, raw.to_vec()));
                }
            }
        }
    }
    r.leave();
    Ok(())
}

fn read_crit(r: &mut Reader<'_>, known: &[u64]) -> Result<Vec<u64>, Error> {
    // An empty `crit` would decode like an absent one and not re-encode: it is malformed.
    let crit = r.array(1, MAX_CRIT_KEYS, 1, Reader::uint)?;
    if crit.iter().all(|k| known.contains(k)) {
        Ok(crit)
    } else {
        Err(Error::CriticalUnknown)
    }
}

/// Fails with `BadRequest` unless every bit of `required` is in `seen`. Bit `k` stands for key `k`.
///
/// # Errors
/// `BadRequest` when a required key is missing (§2.2 rule 3).
pub fn require(seen: u64, required: u64) -> Result<(), Error> {
    if seen & required == required {
        Ok(())
    } else {
        Err(Error::BadRequest)
    }
}

/// Builds an integer-keyed map: fields are added in any order and written sorted, with `crit` and the
/// unknown keys of an [`Ext`].
#[derive(Default)]
pub struct MapWriter {
    entries: Vec<(u64, Vec<u8>)>,
}

impl MapWriter {
    /// Adds key `key` with the value written by `value`.
    pub fn field(&mut self, key: u64, value: impl FnOnce(&mut Vec<u8>)) -> &mut Self {
        let mut bytes = Vec::new();
        value(&mut bytes);
        self.entries.push((key, bytes));
        self
    }

    /// Adds an unsigned integer field.
    pub fn uint(&mut self, key: u64, v: u64) -> &mut Self {
        self.field(key, |o| write_uint(o, v))
    }

    /// Adds a byte string field.
    pub fn bytes(&mut self, key: u64, v: &[u8]) -> &mut Self {
        self.field(key, |o| write_bytes(o, v))
    }

    /// Writes the map with the fields, `ext.crit` as key 0 when not empty, and `ext.unknown`.
    pub fn finish(&mut self, ext: &Ext, out: &mut Vec<u8>) {
        if !ext.crit.is_empty() {
            self.field(0, |o| {
                write_array_head(o, ext.crit.len());
                ext.crit.iter().for_each(|k| write_uint(o, *k));
            });
        }
        self.entries.extend(ext.unknown.iter().cloned());
        // For unsigned keys, numeric order is the bytewise order of their encodings.
        self.entries.sort_by_key(|(k, _)| *k);
        write_map_head(out, self.entries.len());
        for (k, v) in &self.entries {
            write_uint(out, *k);
            out.extend_from_slice(v);
        }
    }
}

/// `signed<T> = [body: bstr .cbor T, sig: ed25519-sig]` (§2.3), as received: nobody has checked the
/// signature yet. `body` keeps the exact bytes received; verifiers use them and never re-encode the value.
/// The fields are private, so the value is always the decoding (or, for a local value, the source) of
/// `body`. The value is reachable through [`Signed::unverified`], whose name says what it is, or, once
/// `hf-crypto` has checked the signature, through [`Signed::verify_with`] as a [`Verified`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed<T> {
    body: Vec<u8>,
    value: T,
    sig: Signature,
}

/// A `signed<T>` decoded and checked by everything that needs no cryptography, whose signature nobody has
/// checked yet: every decoder of a signed type returns one (§2.3).
pub type Unverified<T> = Signed<T>;

/// A `signed<T>` whose signature `hf-crypto` has checked through [`Signed::verify_with`]. Only that
/// function builds one; it derefs to the value. Functions that act on the content of a signed item take it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified<T>(Signed<T>);

impl<T> core::ops::Deref for Verified<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0.value
    }
}

impl<T> Verified<T> {
    /// The signed item, for its body, signature and hash.
    #[must_use]
    pub fn signed(&self) -> &Signed<T> {
        &self.0
    }

    /// Gives the signed item back.
    #[must_use]
    pub fn into_signed(self) -> Signed<T> {
        self.0
    }
}

/// The capability that [`Signed::verify_with`] asks for. Only `hf-crypto` makes one (and `hf-proto`'s own
/// tests); a test of `hf-crypto` fails when any other crate's source names [`VerifyCap::for_hf_crypto`].
#[doc(hidden)]
#[derive(Debug)]
pub struct VerifyCap(());

impl VerifyCap {
    /// For `hf-crypto` only.
    #[doc(hidden)]
    #[must_use]
    pub const fn for_hf_crypto() -> Self {
        VerifyCap(())
    }
}

impl<T> Signed<T> {
    /// A decoded value with the body and signature it was read from. Only decoders call it.
    pub(crate) fn from_parts(body: &[u8], value: T, sig: Signature) -> Self {
        Signed {
            body: body.to_vec(),
            value,
            sig,
        }
    }

    /// The exact encoded bytes of the value, as received.
    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// The Ed25519 signature over [`Signed::signed_bytes`].
    #[must_use]
    pub fn sig(&self) -> &Signature {
        &self.sig
    }

    /// The decoded body, whose signature nobody has checked. For reading what a verifier needs (the
    /// signer's key, a sender tag) and for structural checks; anything that trusts the content takes a
    /// [`Verified`] instead.
    #[must_use]
    pub fn unverified(&self) -> &T {
        &self.value
    }

    /// Runs `verify` on the received message and returns it as [`Verified`] only if `verify` says it is
    /// valid. Only `hf-crypto` calls it, with its signature check, through [`VerifyCap`].
    ///
    /// # Errors
    /// `Rejected` when `verify` returns `false` (§4.6: the reason is not told).
    #[doc(hidden)]
    pub fn verify_with(
        self,
        _cap: &VerifyCap,
        verify: impl FnOnce(&Signed<T>) -> bool,
    ) -> Result<Verified<T>, Error> {
        if verify(&self) {
            Ok(Verified(self))
        } else {
            Err(Error::Rejected)
        }
    }
}

/// A local placeholder: the encoding of `T::default()` with a zero signature. Decoders overwrite it.
impl<T: Signable + Default> Default for Signed<T> {
    fn default() -> Self {
        Signed::new(T::default(), [0; 64])
    }
}

impl<T: Signable> Signed<T> {
    /// Wraps `value` with a signature made over `value.bytes_to_sign()`.
    #[must_use]
    pub fn new(value: T, sig: Signature) -> Self {
        let mut body = Vec::new();
        value.write(&mut body);
        Signed { body, value, sig }
    }

    /// `DOMAIN || 0x00 || body`, from the body as received: the bytes a verifier checks the signature over.
    #[must_use]
    pub fn signed_bytes(&self) -> Vec<u8> {
        signing_input(T::DOMAIN, &self.body)
    }

    /// `body || sig`: the input of the hash of a signed structure (§2.3 rule 5).
    #[must_use]
    pub fn hash_input(&self) -> Vec<u8> {
        let mut out = self.body.clone();
        out.extend_from_slice(&self.sig);
        out
    }

    /// Decodes a top-level `signed<T>` of at most [`Signable::MAX_SIGNED`] bytes.
    ///
    /// # Errors
    /// As [`Message::read`], and `BadRequest` for a longer buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        crate::cbor::decode_all(bytes, T::MAX_SIGNED, Self::read)
    }

    /// The deterministic encoding.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }
}

impl<T: Signable> Message for Signed<T> {
    /// Reads a `signed<T>`, top-level or embedded, of at most [`Signable::MAX_SIGNED`] bytes: the body's
    /// length is checked before it is decoded or copied (§2.1 rule 9).
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let start = r.position();
        r.array_len(2, 2)?;
        let body = r.bytes(0, T::MAX_SIGNED)?;
        let sig = r.fixed::<64>()?;
        let mut inner = r.embedded(body)?;
        r.leave();
        if (r.position() - start) as u64 > T::MAX_SIGNED {
            return Err(Error::BadRequest);
        }
        let value = T::read(&mut inner)?;
        inner.finish()?;
        Ok(Signed::from_parts(body, value, sig))
    }

    fn write(&self, out: &mut Vec<u8>) {
        write_array_head(out, 2);
        write_bytes(out, &self.body);
        write_bytes(out, &self.sig);
    }
}

/// Checks that `bytes` is one well-formed item under every rule of §2.1 and §13, without knowing its schema.
///
/// # Errors
/// `BadRequest` when it is not.
pub fn check_item(bytes: &[u8]) -> Result<(), Error> {
    crate::cbor::decode_all(bytes, u64::MAX, |r| r.skip().map(|_| ()))
}

/// Implements `decode(bytes)` and `encode()` for a [`Message`], with the largest encoded size accepted.
macro_rules! codec {
    ($t:ty, $max:expr) => {
        impl $t {
            /// Decodes one item that fills `bytes`, enforcing the limits of wire.md §13.
            ///
            /// # Errors
            /// The §12 error of the first rule the bytes break.
            pub fn decode(bytes: &[u8]) -> Result<Self, $crate::Error> {
                $crate::cbor::decode_all(bytes, $max, <Self as $crate::common::Message>::read)
            }

            /// The deterministic encoding.
            #[must_use]
            pub fn encode(&self) -> Vec<u8> {
                let mut out = Vec::new();
                $crate::common::Message::write(self, &mut out);
                out
            }
        }
    };
}
pub(crate) use codec;
