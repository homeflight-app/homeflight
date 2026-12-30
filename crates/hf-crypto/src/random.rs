//! Random values from the operating system's generator, at their full length (wire.md §2.5).

use crate::Error;

/// `N` random bytes from the operating system's cryptographically secure generator.
///
/// # Errors
/// `Internal` when the operating system cannot provide them.
pub fn bytes<const N: usize>() -> Result<[u8; N], Error> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|_| Error::Internal)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn draws_differ() -> Result<(), crate::Error> {
        assert_ne!(super::bytes::<16>()?, super::bytes::<16>()?);
        Ok(())
    }
}
