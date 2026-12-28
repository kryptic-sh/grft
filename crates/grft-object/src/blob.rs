/// A parsed git blob: raw, uninterpreted bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blob<'a>(&'a [u8]);

impl<'a> Blob<'a> {
    /// Wraps `data` as a git blob.
    pub const fn new(data: &'a [u8]) -> Self {
        Self(data)
    }

    /// The raw bytes of the blob.
    pub const fn as_bytes(&self) -> &'a [u8] {
        self.0
    }

    /// The length of the blob in bytes.
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the blob contains no bytes.
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::Blob;

    #[test]
    fn blob_exposes_bytes_and_lengths() {
        let empty = Blob::new(b"");
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.as_bytes(), b"");

        let binary = Blob::new(b"a\0b\xff");
        assert!(!binary.is_empty());
        assert_eq!(binary.len(), 4);
        assert_eq!(binary.as_bytes(), b"a\0b\xff");
    }
}
