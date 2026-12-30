//! Deterministic CBOR encoder.

#[derive(Clone)]
pub enum C {
    U(u64),
    B(Vec<u8>),
    T(String),
    A(Vec<C>),
    M(Vec<(u64, C)>),
    Bool(bool),
    /// Pre-encoded bytes, used only to build non-deterministic negative vectors.
    Raw(Vec<u8>),
}

/// Writes a CBOR head: the major type and the shortest encoding of `n`.
pub fn head(o: &mut Vec<u8>, major: u8, n: u64) {
    let mt = major << 5;
    if let Ok(small) = u8::try_from(n) {
        if small < 24 {
            o.push(mt | small);
        } else {
            o.extend([mt | 0x18, small]);
        }
    } else if let Ok(v) = u16::try_from(n) {
        o.push(mt | 0x19);
        o.extend(v.to_be_bytes());
    } else if let Ok(v) = u32::try_from(n) {
        o.push(mt | 0x1a);
        o.extend(v.to_be_bytes());
    } else {
        o.push(mt | 0x1b);
        o.extend(n.to_be_bytes());
    }
}

impl C {
    pub fn enc(&self) -> Vec<u8> {
        let mut o = Vec::new();
        self.put(&mut o);
        o
    }
    pub fn put(&self, o: &mut Vec<u8>) {
        match self {
            C::U(n) => head(o, 0, *n),
            C::B(b) => {
                head(o, 2, b.len() as u64);
                o.extend(b);
            }
            C::T(s) => {
                head(o, 3, s.len() as u64);
                o.extend(s.as_bytes());
            }
            C::A(v) => {
                head(o, 4, v.len() as u64);
                for x in v {
                    x.put(o);
                }
            }
            C::M(kv) => {
                let mut kv = kv.clone();
                kv.sort_by_key(|e| e.0);
                assert!(kv.windows(2).all(|w| w[0].0 < w[1].0), "duplicate map key");
                head(o, 5, kv.len() as u64);
                for (k, v) in kv {
                    head(o, 0, k);
                    v.put(o);
                }
            }
            C::Bool(b) => o.push(if *b { 0xf5 } else { 0xf4 }),
            C::Raw(r) => o.extend(r),
        }
    }
}

pub fn u(n: u64) -> C {
    C::U(n)
}
pub fn b(x: &[u8]) -> C {
    C::B(x.to_vec())
}
pub fn t(s: &str) -> C {
    C::T(s.to_string())
}
pub fn m(kv: Vec<(u64, C)>) -> C {
    C::M(kv)
}
pub fn with(map: &C, kv: Vec<(u64, C)>) -> C {
    let C::M(old) = map else { unreachable!() };
    let mut out: Vec<_> = old
        .iter()
        .filter(|(k, _)| kv.iter().all(|(k2, _)| k2 != k))
        .cloned()
        .collect();
    out.extend(kv);
    C::M(out)
}

/// Parses one item written by [`C::enc`] (no tags, floats or indefinite lengths): items of other
/// families are taken apart with it and changed with [`with`].
pub fn parse(x: &[u8]) -> C {
    let (c, rest) = parse_at(x);
    assert!(rest.is_empty(), "trailing bytes");
    c
}

fn parse_at(bytes: &[u8]) -> (C, &[u8]) {
    let (major, info) = (bytes[0] >> 5, bytes[0] & 31);
    let width = match info {
        0..=23 => 0,
        24 => 1,
        25 => 2,
        26 => 4,
        _ => 8,
    };
    let arg = if width == 0 {
        u64::from(info)
    } else {
        bytes[1..=width]
            .iter()
            .fold(0, |acc, byte| (acc << 8) | u64::from(*byte))
    };
    let mut rest = &bytes[1 + width..];
    let len = usize::try_from(arg).unwrap_or(usize::MAX);
    match major {
        0 => (C::U(arg), rest),
        2 => (C::B(rest[..len].to_vec()), &rest[len..]),
        3 => (
            C::T(String::from_utf8_lossy(&rest[..len]).into_owned()),
            &rest[len..],
        ),
        4 => {
            let mut items = Vec::new();
            for _ in 0..arg {
                let (item, after) = parse_at(rest);
                items.push(item);
                rest = after;
            }
            (C::A(items), rest)
        }
        5 => {
            let mut entries = Vec::new();
            for _ in 0..arg {
                let (C::U(k), after) = parse_at(rest) else {
                    unreachable!()
                };
                let (value, after) = parse_at(after);
                entries.push((k, value));
                rest = after;
            }
            (C::M(entries), rest)
        }
        _ => (C::Bool(info == 21), rest),
    }
}
