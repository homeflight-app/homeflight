//! Strict CBOR reading and writing (wire.md §2.1): core deterministic encoding only, no indefinite lengths,
//! tags or floats, bounded depth, and every length checked before anything is allocated for it.

use crate::Error;
use crate::limits::{MAX_ARRAY_ELEMENTS, MAX_DEPTH, MAX_EMBEDDING, MAX_MAP_ENTRIES, TIME_LIMIT};
use minicbor::Decoder;

const UINT: u8 = 0;
const NINT: u8 = 1;
const BYTES: u8 = 2;
const TEXT: u8 = 3;
const ARRAY: u8 = 4;
const MAP: u8 = 5;
const SIMPLE: u8 = 7;
/// The simple values version 1 allows: `false`, `true` and `null`, one byte each (wire.md §2.1 rule 1).
const SIMPLE_ALLOWED: core::ops::RangeInclusive<u8> = 20..=22;

/// The initial byte and argument of an item.
#[derive(Clone, Copy)]
struct Head {
    major: u8,
    arg: u64,
    len: usize,
}

/// A strict reader over one buffer. It never allocates; callers allocate only after the checks it makes.
pub struct Reader<'b> {
    d: Decoder<'b>,
    depth: u32,
    /// The depth budget this reader started with; [`Reader::leave`] never raises `depth` above it.
    top: u32,
    embedding: u32,
}

fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |acc, b| (acc << 8) | u64::from(*b))
}

fn usize_of(n: u64) -> Result<usize, Error> {
    usize::try_from(n).map_err(|_| Error::BadRequest)
}

impl<'b> Reader<'b> {
    /// A reader for a top-level item.
    #[must_use]
    pub fn new(bytes: &'b [u8]) -> Self {
        Reader {
            d: Decoder::new(bytes),
            depth: MAX_DEPTH,
            top: MAX_DEPTH,
            embedding: 0,
        }
    }

    /// A reader for an item carried inside a byte string read by `self` (§2.1 rule 4): it starts with the
    /// depth left at this point and one more level of embedding.
    ///
    /// # Errors
    /// `BadRequest` when the embedding limit is reached.
    pub fn embedded(&self, bytes: &'b [u8]) -> Result<Reader<'b>, Error> {
        if self.embedding >= MAX_EMBEDDING {
            return Err(Error::BadRequest);
        }
        Ok(Reader {
            d: Decoder::new(bytes),
            depth: self.depth,
            top: self.depth,
            embedding: self.embedding + 1,
        })
    }

    /// Current offset in the buffer.
    #[must_use]
    pub fn position(&self) -> usize {
        self.d.position()
    }

    /// The whole buffer.
    #[must_use]
    pub fn input(&self) -> &'b [u8] {
        self.d.input()
    }

    fn remaining(&self) -> usize {
        self.input().len().saturating_sub(self.position())
    }

    /// Fails unless every byte has been read.
    ///
    /// # Errors
    /// `BadRequest` on trailing bytes.
    pub fn finish(&self) -> Result<(), Error> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(Error::BadRequest)
        }
    }

    fn peek(&self) -> Result<Head, Error> {
        let input = self.input();
        let p = self.position();
        let b = *input.get(p).ok_or(Error::BadRequest)?;
        let (major, ai) = (b >> 5, b & 0x1f);
        let len = match ai {
            0..=23 => 1,
            24 => 2,
            25 => 3,
            26 => 5,
            27 => 9,
            _ => return Err(Error::BadRequest), // indefinite lengths and reserved values
        };
        let arg = if len == 1 {
            u64::from(ai)
        } else {
            be(input.get(p + 1..p + len).ok_or(Error::BadRequest)?)
        };
        let shortest = match len {
            2 => arg >= 24,
            3 => arg > 0xff,
            5 => arg > 0xffff,
            9 => arg > 0xffff_ffff,
            _ => true,
        };
        // Floats, the two-byte form, `undefined` and unassigned simple values are all refused (RFC 8949 §3.3).
        let bad_simple = major == SIMPLE && !SIMPLE_ALLOWED.contains(&ai);
        if !shortest || bad_simple || major == 6 {
            return Err(Error::BadRequest);
        }
        Ok(Head { major, arg, len })
    }

    fn expect(&mut self, major: u8) -> Result<u64, Error> {
        let h = self.peek()?;
        if h.major != major {
            return Err(Error::BadRequest);
        }
        self.d.set_position(self.position() + h.len);
        Ok(h.arg)
    }

    /// True if the next item is a map.
    #[must_use]
    pub fn at_map(&self) -> bool {
        self.peek().is_ok_and(|h| h.major == MAP)
    }

    /// An unsigned integer.
    ///
    /// # Errors
    /// `BadRequest` on any other item.
    pub fn uint(&mut self) -> Result<u64, Error> {
        self.expect(UINT)
    }

    /// A `time`: an unsigned integer below 2^40.
    ///
    /// # Errors
    /// `BadRequest` on any other item or a time out of range.
    pub fn time(&mut self) -> Result<u64, Error> {
        let t = self.uint()?;
        if t < TIME_LIMIT {
            Ok(t)
        } else {
            Err(Error::BadRequest)
        }
    }

    /// A byte string of `min..=max` bytes, borrowed from the buffer.
    ///
    /// # Errors
    /// `BadRequest` on any other item or a length out of range.
    pub fn bytes(&mut self, min: u64, max: u64) -> Result<&'b [u8], Error> {
        let h = self.peek()?;
        if h.major != BYTES || h.arg < min || h.arg > max {
            return Err(Error::BadRequest);
        }
        self.d.bytes().map_err(|_| Error::BadRequest)
    }

    /// A byte string of exactly `N` bytes.
    ///
    /// # Errors
    /// `BadRequest` on any other item or length.
    pub fn fixed<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let n = N as u64;
        self.bytes(n, n)?.try_into().map_err(|_| Error::BadRequest)
    }

    /// A UTF-8 text string of `min..=max` bytes, borrowed from the buffer.
    ///
    /// # Errors
    /// `BadRequest` on any other item, a length out of range or invalid UTF-8.
    pub fn text(&mut self, min: u64, max: u64) -> Result<&'b str, Error> {
        let h = self.peek()?;
        if h.major != TEXT || h.arg < min || h.arg > max {
            return Err(Error::BadRequest);
        }
        self.d.str().map_err(|_| Error::BadRequest)
    }

    fn enter(&mut self) -> Result<(), Error> {
        self.depth = self.depth.checked_sub(1).ok_or(Error::BadRequest)?;
        Ok(())
    }

    /// Reads an array of `min..=max` elements with `item`, each at least `item_min` encoded bytes. The
    /// count is checked against the limits and bytes left, and the capacity bounded by `left / item_min`.
    /// # Errors
    /// `BadRequest` on any other item, a count out of range, too deep a nesting, or an error of `item`.
    pub fn array<T>(
        &mut self,
        min: u64,
        max: u64,
        item_min: usize,
        mut item: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let n = self.array_len(min, max)?;
        let mut out = Vec::with_capacity(n.min(self.remaining() / item_min.max(1)));
        for _ in 0..n {
            out.push(item(self)?);
        }
        self.leave();
        Ok(out)
    }

    /// Reads an array head of `min..=max` elements and enters it. The caller reads the elements and then
    /// calls [`Reader::leave`].
    ///
    /// # Errors
    /// `BadRequest` on any other item, a count out of range or too deep a nesting.
    pub fn array_len(&mut self, min: u64, max: u64) -> Result<usize, Error> {
        let n = self.expect(ARRAY)?;
        let n_usize = usize_of(n)?;
        if n < min || n > max.min(MAX_ARRAY_ELEMENTS) || n_usize > self.remaining() {
            return Err(Error::BadRequest);
        }
        self.enter()?;
        Ok(n_usize)
    }

    /// Reads a map head and enters it. The caller reads the entries and then calls [`Reader::leave`].
    ///
    /// # Errors
    /// `BadRequest` on any other item, more than 64 entries or too deep a nesting.
    pub fn map(&mut self) -> Result<usize, Error> {
        let n = usize_of(self.expect(MAP)?)?;
        if n as u64 > MAX_MAP_ENTRIES || n > self.remaining() / 2 {
            return Err(Error::BadRequest);
        }
        self.enter()?;
        Ok(n)
    }

    /// Leaves an array or map entered with [`Reader::array_len`] or [`Reader::map`]. An unbalanced call
    /// cannot raise the depth budget above the one the reader started with.
    pub fn leave(&mut self) {
        self.depth = (self.depth + 1).min(self.top);
    }

    /// Reads one item of at most `max` encoded bytes with `read`. The item is skipped (and checked) first,
    /// so its length is known before anything in it is decoded or copied (§2.1 rule 9).
    /// # Errors
    /// As `read`, and `BadRequest` for a longer or malformed item.
    pub fn bounded<T>(
        &mut self,
        max: u64,
        read: impl FnOnce(&mut Reader<'b>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (depth, embedding) = (self.depth, self.embedding);
        let raw = self.skip()?;
        decode_nested(raw, max, depth, embedding, read)
    }

    /// Skips one item, checking every rule of §2.1 and §13 inside it, and returns its encoded bytes.
    ///
    /// # Errors
    /// `BadRequest` when the item breaks any of those rules.
    pub fn skip(&mut self) -> Result<&'b [u8], Error> {
        let start = self.position();
        let h = self.peek()?;
        match h.major {
            UINT | NINT | SIMPLE => self.d.set_position(start + h.len),
            BYTES => {
                self.bytes(0, u64::MAX)?;
            }
            TEXT => {
                self.text(0, u64::MAX)?;
            }
            ARRAY => {
                let n = self.array_len(0, MAX_ARRAY_ELEMENTS)?;
                for _ in 0..n {
                    self.skip()?;
                }
                self.leave();
            }
            _ => self.skip_map()?,
        }
        Ok(&self.input()[start..self.position()])
    }

    fn skip_map(&mut self) -> Result<(), Error> {
        let n = self.map()?;
        let mut previous: &[u8] = &[];
        for i in 0..n {
            let key = self.skip()?;
            if i > 0 && key <= previous {
                return Err(Error::BadRequest);
            }
            previous = key;
            self.skip()?;
        }
        self.leave();
        Ok(())
    }
}

/// Decodes exactly one item from `bytes` with `read`, after checking the length of the whole buffer.
///
/// # Errors
/// `BadRequest` when `bytes` is longer than `max_len` or has trailing bytes, or any error of `read`.
pub fn decode_all<'b, T>(
    bytes: &'b [u8],
    max_len: u64,
    read: impl FnOnce(&mut Reader<'b>) -> Result<T, Error>,
) -> Result<T, Error> {
    decode_nested(bytes, max_len, MAX_DEPTH, 0, read)
}

/// As [`decode_all`], for an item kept as bytes inside another one: its reader starts with the `depth`
/// left and the `embedding` used where the item sits (§2.1 rule 4).
/// # Errors
/// As [`decode_all`].
pub fn decode_nested<'b, T>(
    bytes: &'b [u8],
    max_len: u64,
    depth: u32,
    embedding: u32,
    read: impl FnOnce(&mut Reader<'b>) -> Result<T, Error>,
) -> Result<T, Error> {
    if bytes.len() as u64 > max_len {
        return Err(Error::BadRequest);
    }
    let mut r = Reader {
        d: Decoder::new(bytes),
        depth,
        top: depth,
        embedding,
    };
    let value = read(&mut r)?;
    r.finish()?;
    Ok(value)
}

/// Writes an item head with the shortest argument.
#[allow(clippy::cast_possible_truncation)] // each branch has checked that the value fits
pub fn write_head(out: &mut Vec<u8>, major: u8, arg: u64) {
    let m = major << 5;
    if arg < 24 {
        out.push(m | arg as u8);
    } else if arg <= 0xff {
        out.extend_from_slice(&[m | 0x18, arg as u8]);
    } else if arg <= 0xffff {
        out.push(m | 0x19);
        out.extend_from_slice(&(arg as u16).to_be_bytes());
    } else if arg <= 0xffff_ffff {
        out.push(m | 0x1a);
        out.extend_from_slice(&(arg as u32).to_be_bytes());
    } else {
        out.push(m | 0x1b);
        out.extend_from_slice(&arg.to_be_bytes());
    }
}

/// Writes an unsigned integer.
pub fn write_uint(out: &mut Vec<u8>, v: u64) {
    write_head(out, UINT, v);
}

/// Writes a byte string.
pub fn write_bytes(out: &mut Vec<u8>, b: &[u8]) {
    write_head(out, BYTES, b.len() as u64);
    out.extend_from_slice(b);
}

/// Writes a text string.
pub fn write_text(out: &mut Vec<u8>, s: &str) {
    write_head(out, TEXT, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// Writes an array head; the caller writes the elements.
pub fn write_array_head(out: &mut Vec<u8>, n: usize) {
    write_head(out, ARRAY, n as u64);
}

/// Writes a map head; the caller writes the entries in key order.
pub fn write_map_head(out: &mut Vec<u8>, n: usize) {
    write_head(out, MAP, n as u64);
}
