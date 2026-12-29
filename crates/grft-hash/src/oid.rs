use std::fmt;

use crate::ObjectFormat;

/// The longest ID any format has, in hex digits.
const MAX_HEX_LEN: usize = ObjectFormat::Sha256.hex_len();

/// The name of an object: its hash, and the format that made it.
///
/// Equality, ordering and hashing go by the format and then the bytes, so
/// a SHA-1 ID never equals a SHA-256 one, and all SHA-1 IDs sort before all
/// SHA-256 IDs.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(Repr);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Repr {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

/// Why bytes or hex do not make an [`ObjectId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ObjectIdError {
    #[error("a {format} object ID is {} bytes, not {len}", .format.raw_len())]
    RawLength { format: ObjectFormat, len: usize },
    #[error("a {format} object ID is {} hex digits, not {len}", .format.hex_len())]
    HexLength { format: ObjectFormat, len: usize },
    #[error("not a {format} object ID: byte {index} is not a hex digit")]
    InvalidHex { format: ObjectFormat, index: usize },
}

impl ObjectId {
    /// The all-zero ID of `format`.
    pub const fn null(format: ObjectFormat) -> Self {
        match format {
            ObjectFormat::Sha1 => Self::sha1([0; 20]),
            ObjectFormat::Sha256 => Self::sha256([0; 32]),
        }
    }

    /// The SHA-1 ID whose raw bytes are `bytes`.
    pub const fn sha1(bytes: [u8; 20]) -> Self {
        Self(Repr::Sha1(bytes))
    }

    /// The SHA-256 ID whose raw bytes are `bytes`.
    pub const fn sha256(bytes: [u8; 32]) -> Self {
        Self(Repr::Sha256(bytes))
    }

    /// The ID whose raw bytes are `bytes`, which must be exactly
    /// `format.raw_len()` long.
    pub fn from_bytes(format: ObjectFormat, bytes: &[u8]) -> Result<Self, ObjectIdError> {
        match format {
            ObjectFormat::Sha1 => bytes.try_into().map(Self::sha1),
            ObjectFormat::Sha256 => bytes.try_into().map(Self::sha256),
        }
        .map_err(|_| ObjectIdError::RawLength {
            format,
            len: bytes.len(),
        })
    }

    /// The ID spelled by `hex`: exactly `format.hex_len()` hex digits, in
    /// either case, as git takes a full object ID.
    pub fn from_hex(format: ObjectFormat, hex: &[u8]) -> Result<Self, ObjectIdError> {
        if hex.len() != format.hex_len() {
            return Err(ObjectIdError::HexLength {
                format,
                len: hex.len(),
            });
        }
        let mut id = Self::null(format);
        let digit = |c, index| hex_digit(c).ok_or(ObjectIdError::InvalidHex { format, index });
        let (pairs, _) = hex.as_chunks::<2>();
        for (i, (byte, &[high, low])) in id.bytes_mut().iter_mut().zip(pairs).enumerate() {
            *byte = (digit(high, 2 * i)? << 4) | digit(low, 2 * i + 1)?;
        }
        Ok(id)
    }

    /// The format that made this ID.
    pub const fn format(&self) -> ObjectFormat {
        match self.0 {
            Repr::Sha1(_) => ObjectFormat::Sha1,
            Repr::Sha256(_) => ObjectFormat::Sha256,
        }
    }

    /// The raw bytes, `self.format().raw_len()` of them.
    pub const fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            Repr::Sha1(bytes) => bytes,
            Repr::Sha256(bytes) => bytes,
        }
    }

    /// Whether this is its format's all-zero ID.
    pub fn is_null(&self) -> bool {
        self.as_bytes().iter().all(|&byte| byte == 0)
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        match &mut self.0 {
            Repr::Sha1(bytes) => bytes,
            Repr::Sha256(bytes) => bytes,
        }
    }
}

pub const fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Lowercase hex, as git writes IDs.
impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut buf = [0; MAX_HEX_LEN];
        let bytes = self.as_bytes();
        let hex = &mut buf[..2 * bytes.len()];
        let (pairs, _) = hex.as_chunks_mut::<2>();
        for (pair, byte) in pairs.iter_mut().zip(bytes) {
            *pair = [
                DIGITS[usize::from(byte >> 4)],
                DIGITS[usize::from(byte & 0xf)],
            ];
        }
        // Every byte written is an ASCII hex digit.
        f.write_str(std::str::from_utf8(hex).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({}:{self})", self.format())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ObjectId,
        ObjectIdError,
    };
    use crate::ObjectFormat::{
        self,
        Sha1,
        Sha256,
    };

    // `printf 'hello\n' | git hash-object --stdin`, in a sha1 and a sha256
    // repository.
    const HELLO_SHA1: &str = "ce013625030ba8dba906f756967f9e9ca394464a";
    const HELLO_SHA256: &str = "2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4";

    fn hex(format: ObjectFormat, hex: &str) -> Result<ObjectId, ObjectIdError> {
        ObjectId::from_hex(format, hex.as_bytes())
    }

    #[test]
    fn hex_round_trips_in_both_formats() {
        for (format, text) in [(Sha1, HELLO_SHA1), (Sha256, HELLO_SHA256)] {
            let id = hex(format, text).unwrap();
            assert_eq!(id.format(), format);
            assert_eq!(id.as_bytes().len(), format.raw_len());
            assert_eq!(id.to_string(), text);
            assert!(!id.is_null());
        }
        assert_eq!(
            hex(Sha1, HELLO_SHA1).unwrap().as_bytes(),
            [
                0xce, 0x01, 0x36, 0x25, 0x03, 0x0b, 0xa8, 0xdb, 0xa9, 0x06, 0xf7, 0x56, 0x96, 0x7f,
                0x9e, 0x9c, 0xa3, 0x94, 0x46, 0x4a,
            ]
        );
    }

    #[test]
    fn uppercase_and_mixed_case_hex_are_taken_and_written_lowercase() {
        // git 2.56.1 takes `git cat-file -t` and `git rev-parse` of the
        // uppercased ID and of one with only its second half uppercased.
        for (format, text) in [(Sha1, HELLO_SHA1), (Sha256, HELLO_SHA256)] {
            let upper = text.to_ascii_uppercase();
            let mixed = format!("{}{}", &text[..20], &upper[20..]);
            for spelling in [upper, mixed] {
                let id = hex(format, &spelling).unwrap();
                assert_eq!(id, hex(format, text).unwrap());
                assert_eq!(id.to_string(), text);
            }
        }
    }

    #[test]
    fn hex_of_the_wrong_length_is_refused() {
        for (format, text) in [(Sha1, HELLO_SHA1), (Sha256, HELLO_SHA256)] {
            for len in [0, 1, text.len() - 1] {
                assert_eq!(
                    hex(format, &text[..len]),
                    Err(ObjectIdError::HexLength { format, len })
                );
            }
            assert_eq!(
                hex(format, &format!("{text}0")),
                Err(ObjectIdError::HexLength {
                    format,
                    len: text.len() + 1
                })
            );
        }
        // Each format's length belongs to that format only.
        assert_eq!(
            hex(Sha256, HELLO_SHA1),
            Err(ObjectIdError::HexLength {
                format: Sha256,
                len: 40
            })
        );
        assert_eq!(
            hex(Sha1, HELLO_SHA256),
            Err(ObjectIdError::HexLength {
                format: Sha1,
                len: 64
            })
        );
    }

    #[test]
    fn non_hex_characters_are_refused_at_their_index() {
        for (format, text) in [(Sha1, HELLO_SHA1), (Sha256, HELLO_SHA256)] {
            for bad in [b'g', b'G', b' ', b'x', b'-', b'\0', 0xff] {
                for index in [0, 1, text.len() - 1] {
                    let mut spelling = text.as_bytes().to_vec();
                    spelling[index] = bad;
                    assert_eq!(
                        ObjectId::from_hex(format, &spelling),
                        Err(ObjectIdError::InvalidHex { format, index })
                    );
                }
            }
        }
    }

    #[test]
    fn raw_bytes_must_be_the_format_s_length() {
        let id = hex(Sha1, HELLO_SHA1).unwrap();
        assert_eq!(ObjectId::from_bytes(Sha1, id.as_bytes()), Ok(id));
        assert_eq!(
            ObjectId::from_bytes(Sha256, id.as_bytes()),
            Err(ObjectIdError::RawLength {
                format: Sha256,
                len: 20
            })
        );
        let id = hex(Sha256, HELLO_SHA256).unwrap();
        assert_eq!(ObjectId::from_bytes(Sha256, id.as_bytes()), Ok(id));
        assert_eq!(
            ObjectId::from_bytes(Sha1, id.as_bytes()),
            Err(ObjectIdError::RawLength {
                format: Sha1,
                len: 32
            })
        );
        assert_eq!(
            ObjectId::from_bytes(Sha1, &[]),
            Err(ObjectIdError::RawLength {
                format: Sha1,
                len: 0
            })
        );
    }

    #[test]
    fn ids_of_different_formats_differ_even_with_the_same_leading_bytes() {
        let sha1 = ObjectFormat::Sha1.null_id();
        let sha256 = ObjectFormat::Sha256.null_id();
        assert_ne!(sha1, sha256);
        assert!(sha1 < sha256);
        let lower = hex(Sha1, "0000000000000000000000000000000000000001").unwrap();
        assert!(sha1 < lower);
    }

    #[test]
    fn debug_names_the_format() {
        assert_eq!(
            format!("{:?}", hex(Sha1, HELLO_SHA1).unwrap()),
            format!("ObjectId(sha1:{HELLO_SHA1})")
        );
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(
            ObjectIdError::HexLength {
                format: Sha256,
                len: 40
            }
            .to_string(),
            "a sha256 object ID is 64 hex digits, not 40"
        );
        assert_eq!(
            ObjectIdError::RawLength {
                format: Sha1,
                len: 32
            }
            .to_string(),
            "a sha1 object ID is 20 bytes, not 32"
        );
    }
}
