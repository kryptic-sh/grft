use std::fmt;

use crate::ObjectId;

/// A hash algorithm git names objects with, as `extensions.objectFormat`
/// names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    /// git's name for the format: `sha1` or `sha256`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    /// The format git calls `name`. As in git, the match is exact: `SHA1`
    /// is not a name git knows.
    pub fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"sha1" => Some(Self::Sha1),
            b"sha256" => Some(Self::Sha256),
            _ => None,
        }
    }

    /// The length of an ID in bytes.
    pub const fn raw_len(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
        }
    }

    /// The length of an ID in hex digits.
    pub const fn hex_len(self) -> usize {
        self.raw_len() * 2
    }

    /// The all-zero ID, which git uses to mean "no object".
    pub const fn null_id(self) -> ObjectId {
        ObjectId::null(self)
    }
}

impl fmt::Display for ObjectFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::ObjectFormat;

    #[test]
    fn names_round_trip_and_are_case_sensitive() {
        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            assert_eq!(
                ObjectFormat::from_name(format.name().as_bytes()),
                Some(format)
            );
        }
        assert_eq!(ObjectFormat::Sha1.name(), "sha1");
        assert_eq!(ObjectFormat::Sha256.name(), "sha256");
        // `git init --object-format=SHA256` fails with "unknown hash
        // algorithm 'SHA256'".
        assert_eq!(ObjectFormat::from_name(b"SHA256"), None);
        assert_eq!(ObjectFormat::from_name(b"sha512"), None);
        assert_eq!(ObjectFormat::from_name(b""), None);
    }

    #[test]
    fn lengths() {
        assert_eq!(ObjectFormat::Sha1.raw_len(), 20);
        assert_eq!(ObjectFormat::Sha1.hex_len(), 40);
        assert_eq!(ObjectFormat::Sha256.raw_len(), 32);
        assert_eq!(ObjectFormat::Sha256.hex_len(), 64);
    }

    #[test]
    fn null_ids_are_all_zero_at_the_format_s_length() {
        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            let null = format.null_id();
            assert_eq!(null.format(), format);
            assert_eq!(null.as_bytes(), vec![0; format.raw_len()]);
            assert!(null.is_null());
        }
        assert_eq!(
            ObjectFormat::Sha1.null_id().to_string(),
            "0000000000000000000000000000000000000000"
        );
    }
}
