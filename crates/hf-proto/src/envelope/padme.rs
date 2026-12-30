//! Padmé padding length (wire.md §4.5).

/// `padme(len)`, or `None` if the result does not fit in a `u64`.
#[must_use]
pub fn padme(len: u64) -> Option<u64> {
    if len < 2 {
        return Some(len);
    }
    let e = 63 - u64::from(len.leading_zeros());
    let s = 63 - u64::from(e.leading_zeros()) + 1;
    let m = (1u64 << (e - s)) - 1;
    Some(len.checked_add(m)? & !m)
}

#[cfg(test)]
mod tests {
    use super::padme;

    #[test]
    fn overflow_is_none() {
        assert_eq!(padme(u64::MAX), None);
        assert_eq!(padme(1 << 63), Some(1 << 63));
    }
}
