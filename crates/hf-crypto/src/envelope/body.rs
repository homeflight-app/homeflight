//! The files inside a body (wire.md §4.4 rule 1): where each file's bytes are, and their BLAKE3.

use hf_proto::common::Hash32;
use hf_proto::limits::CHUNK_SIZE;

use crate::Error;

/// A saved position of [`Files`].
pub(crate) struct Mark {
    index: usize,
    left: u64,
    hasher: blake3::Hasher,
    hashes: usize,
}

/// A cursor over the files of a body, in manifest order, hashing each file as its bytes go by.
pub(crate) struct Files {
    sizes: Vec<u64>,
    index: usize,
    left: u64,
    hasher: blake3::Hasher,
    hashes: Vec<Hash32>,
}

impl Files {
    pub(crate) fn new(sizes: Vec<u64>) -> Self {
        let left = sizes.first().copied().unwrap_or(0);
        let mut files = Files {
            sizes,
            index: 0,
            left,
            hasher: blake3::Hasher::new(),
            hashes: Vec::new(),
        };
        files.settle();
        files
    }

    /// Closes every file that has no bytes left, empty files included.
    fn settle(&mut self) {
        while self.index < self.sizes.len() && self.left == 0 {
            self.hashes.push(*self.hasher.finalize().as_bytes());
            self.hasher.reset();
            self.index += 1;
            self.left = self.sizes.get(self.index).copied().unwrap_or(0);
        }
    }

    /// Takes the file bytes at the start of `data`, giving each piece to `out` with its file index, and
    /// returns how many bytes it took: fewer than `data.len()` only once every file is complete.
    pub(crate) fn feed(
        &mut self,
        data: &[u8],
        out: &mut impl FnMut(usize, &[u8]) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        let mut pos = 0;
        while pos < data.len() && self.index < self.sizes.len() {
            let rest = &data[pos..];
            let n = usize::try_from(self.left).map_or(rest.len(), |l| l.min(rest.len()));
            let piece = &rest[..n];
            self.hasher.update(piece);
            out(self.index, piece)?;
            self.left -= n as u64;
            pos += n;
            self.settle();
        }
        Ok(pos)
    }

    /// Where the cursor is, to go back to with [`Files::reset`] if the bytes fed after it are refused.
    pub(crate) fn mark(&self) -> Mark {
        Mark {
            index: self.index,
            left: self.left,
            hasher: self.hasher.clone(),
            hashes: self.hashes.len(),
        }
    }

    /// Back to `mark`, as if nothing had been fed since.
    pub(crate) fn reset(&mut self, mark: Mark) {
        self.index = mark.index;
        self.left = mark.left;
        self.hasher = mark.hasher;
        self.hashes.truncate(mark.hashes);
    }

    /// Bytes still to come before every file is complete.
    pub(crate) fn remaining(&self) -> u64 {
        let later: u64 = self.sizes.iter().skip(self.index + 1).sum();
        if self.index < self.sizes.len() {
            self.left + later
        } else {
            0
        }
    }

    /// The BLAKE3 of every file, once every file is complete.
    pub(crate) fn hashes(&self) -> Option<&[Hash32]> {
        (self.index == self.sizes.len()).then_some(&self.hashes)
    }

    /// How many bytes of each file the first `done` chunks carry: the files are laid end to end and each
    /// chunk carries [`CHUNK_SIZE`] bytes of the stream (padding is not on disk).
    pub(crate) fn committed(&self, done: u64) -> Vec<u64> {
        let mut left = done.saturating_mul(CHUNK_SIZE);
        self.sizes
            .iter()
            .map(|&size| {
                let n = left.min(size);
                left -= n;
                n
            })
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::Files;

    #[test]
    fn splits_across_files_and_hashes_empty_ones() {
        let mut files = Files::new(vec![0, 3, 0, 2]);
        let mut seen = Vec::new();
        let mut out = |i: usize, p: &[u8]| {
            seen.push((i, p.to_vec()));
            Ok(())
        };
        assert_eq!(files.remaining(), 5);
        let mark = files.mark();
        assert_eq!(files.feed(b"abcd", &mut |_, _| Ok(())).unwrap(), 4);
        files.reset(mark);
        assert_eq!(files.feed(b"ab", &mut out).unwrap(), 2);
        assert!(files.hashes().is_none());
        assert_eq!(files.remaining(), 3);
        assert_eq!(files.feed(b"cde\0\0", &mut out).unwrap(), 3);
        assert_eq!(
            seen,
            vec![(1, b"ab".to_vec()), (1, b"c".to_vec()), (3, b"de".to_vec())]
        );
        assert_eq!(files.remaining(), 0);
        let hashes = files.hashes().unwrap();
        assert_eq!(hashes[0], *blake3::hash(b"").as_bytes());
        assert_eq!(hashes[1], *blake3::hash(b"abc").as_bytes());
        assert_eq!(hashes[3], *blake3::hash(b"de").as_bytes());
    }
}
