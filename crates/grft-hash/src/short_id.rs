use std::fmt;

use crate::ObjectFormat;
use crate::oid::{
    ObjectId,
    ObjectIdError,
    hex_digit,
};

/// Minimum number of hex digits accepted for an abbreviated object ID.
pub const MIN_SHORT_ID_LEN: usize = 4;

/// The longest ID any format has, in hex digits.
const MAX_HEX_LEN: usize = ObjectFormat::Sha256.hex_len();

/// An abbreviated (or full) object ID prefix carrying its [`ObjectFormat`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShortId {
    format: ObjectFormat,
    bytes: [u8; 32],
    hex_len: u8,
}

impl ShortId {
    /// Parses an abbreviated or full hex object ID in `format`.
    ///
    /// Accepts lowercase or uppercase ASCII hex digits of length
    /// `MIN_SHORT_ID_LEN..=format.hex_len()`. Matches git 2.56.1's SHA-1
    /// zero-padding rule: for [`ObjectFormat::Sha1`], a hex string of length
    /// `41..=64` whose digits past index 40 are all `0` resolves to the
    /// 40-digit SHA-1 ID; any non-`0` digit past 40 or length `>= 65` is
    /// rejected. [`ObjectFormat::Sha256`] accepts no padding beyond 64 digits.
    ///
    /// # Errors
    ///
    /// Returns [`ObjectIdError::HexLength`] if the length is below
    /// [`MIN_SHORT_ID_LEN`], exceeds the format's limit, or has non-zero
    /// trailing digits past 40 for SHA-1; returns [`ObjectIdError::InvalidHex`]
    /// if any byte is not an ASCII hex digit.
    pub fn from_hex(format: ObjectFormat, hex: &[u8]) -> Result<Self, ObjectIdError> {
        let len = hex.len();
        if !(MIN_SHORT_ID_LEN..=MAX_HEX_LEN).contains(&len) {
            return Err(ObjectIdError::HexLength { format, len });
        }

        for (index, &b) in hex.iter().enumerate() {
            if hex_digit(b).is_none() {
                return Err(ObjectIdError::InvalidHex { format, index });
            }
        }

        let effective_len = if format == ObjectFormat::Sha1 && len > format.hex_len() {
            if hex[format.hex_len()..].iter().any(|&b| b != b'0') {
                return Err(ObjectIdError::HexLength { format, len });
            }
            format.hex_len()
        } else {
            len
        };

        let mut bytes = [0u8; 32];
        for (i, &b) in hex[..effective_len].iter().enumerate() {
            let nibble = hex_digit(b).expect("validated as ASCII hex digit");
            if i % 2 == 0 {
                bytes[i / 2] = nibble << 4;
            } else {
                bytes[i / 2] |= nibble;
            }
        }

        Ok(Self {
            format,
            bytes,
            hex_len: effective_len as u8,
        })
    }

    /// Creates a [`ShortId`] from the leading `hex_len` digits of `oid`.
    ///
    /// # Errors
    ///
    /// Returns [`ObjectIdError::HexLength`] if `hex_len` is outside
    /// `MIN_SHORT_ID_LEN..=oid.format().hex_len()`.
    pub fn from_prefix(oid: &ObjectId, hex_len: usize) -> Result<Self, ObjectIdError> {
        let format = oid.format();
        if !(MIN_SHORT_ID_LEN..=format.hex_len()).contains(&hex_len) {
            return Err(ObjectIdError::HexLength {
                format,
                len: hex_len,
            });
        }

        let mut bytes = [0u8; 32];
        let full_bytes = hex_len / 2;
        bytes[..full_bytes].copy_from_slice(&oid.as_bytes()[..full_bytes]);
        if hex_len % 2 == 1 {
            bytes[full_bytes] = oid.as_bytes()[full_bytes] & 0xf0;
        }

        Ok(Self {
            format,
            bytes,
            hex_len: hex_len as u8,
        })
    }

    /// The hash format of this prefix.
    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    /// The number of hex digits in this prefix (`4..=format.hex_len()`).
    pub const fn hex_len(&self) -> usize {
        self.hex_len as usize
    }

    /// Whether this prefix specifies a complete object ID.
    pub const fn is_full(&self) -> bool {
        self.hex_len as usize == self.format.hex_len()
    }

    /// Converts a full-length prefix into an [`ObjectId`], returning `None`
    /// for abbreviated prefixes.
    pub fn to_full(self) -> Option<ObjectId> {
        if !self.is_full() {
            return None;
        }
        ObjectId::from_bytes(self.format, &self.bytes[..self.format.raw_len()]).ok()
    }

    /// Returns the raw zero-padded prefix bytes (`self.format().raw_len()` bytes).
    pub const fn as_padded_bytes(&self) -> &[u8] {
        match self.format {
            ObjectFormat::Sha1 => self.bytes.split_at(20).0,
            ObjectFormat::Sha256 => &self.bytes,
        }
    }

    /// Returns the first byte of the prefix (used for loose fanout directories
    /// and pack index fanout buckets).
    pub const fn prefix_byte(&self) -> u8 {
        self.bytes[0]
    }

    /// Returns whether `oid` has the same format and starts with this prefix.
    pub fn matches(&self, oid: &ObjectId) -> bool {
        oid.format() == self.format && self.matches_raw(oid.as_bytes())
    }

    /// Returns whether raw OID bytes (in `self.format()`) start with this prefix.
    pub fn matches_raw(&self, raw: &[u8]) -> bool {
        if raw.len() != self.format.raw_len() {
            return false;
        }
        let hex_len = usize::from(self.hex_len);
        let full_bytes = hex_len / 2;
        if raw[..full_bytes] != self.bytes[..full_bytes] {
            return false;
        }
        if hex_len % 2 == 1 && (raw[full_bytes] & 0xf0) != (self.bytes[full_bytes] & 0xf0) {
            return false;
        }
        true
    }
}

/// Lowercase hex of length [`ShortId::hex_len`].
impl fmt::Display for ShortId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let hex_len = usize::from(self.hex_len);
        let mut buf = [0u8; MAX_HEX_LEN];
        for (i, slot) in buf[..hex_len].iter_mut().enumerate() {
            let byte = self.bytes[i / 2];
            let nibble = if i % 2 == 0 { byte >> 4 } else { byte & 0x0f };
            *slot = DIGITS[usize::from(nibble)];
        }
        f.write_str(std::str::from_utf8(&buf[..hex_len]).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for ShortId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ShortId({}:{self})", self.format)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MIN_SHORT_ID_LEN,
        ShortId,
    };
    use crate::{
        ObjectFormat,
        ObjectId,
        ObjectIdError,
    };

    const HELLO_SHA1: &str = "ce013625030ba8dba906f756967f9e9ca394464a";
    const HELLO_SHA256: &str = "2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4";

    #[test]
    fn short_id_parses_even_and_odd_lengths_in_both_formats() {
        for (format, full_hex) in [
            (ObjectFormat::Sha1, HELLO_SHA1),
            (ObjectFormat::Sha256, HELLO_SHA256),
        ] {
            let full_oid = ObjectId::from_hex(format, full_hex.as_bytes()).unwrap();
            for len in [MIN_SHORT_ID_LEN, 5, 7, 8, 13, format.hex_len()] {
                let slice = &full_hex[..len];
                let short = ShortId::from_hex(format, slice.as_bytes()).unwrap();
                assert_eq!(short.format(), format);
                assert_eq!(short.hex_len(), len);
                assert_eq!(short.is_full(), len == format.hex_len());
                assert_eq!(short.to_string(), slice);
                assert_eq!(short.prefix_byte(), full_oid.as_bytes()[0]);
                assert!(short.matches(&full_oid));
                assert_eq!(
                    short.to_full(),
                    (len == format.hex_len()).then_some(full_oid)
                );

                let upper = slice.to_ascii_uppercase();
                let short_upper = ShortId::from_hex(format, upper.as_bytes()).unwrap();
                assert_eq!(short_upper, short);
                assert_eq!(short_upper.to_string(), slice);

                assert_eq!(ShortId::from_prefix(&full_oid, len).unwrap(), short);
            }
        }
    }

    #[test]
    fn short_id_rejects_too_short_too_long_and_non_hex() {
        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            for len in 0..MIN_SHORT_ID_LEN {
                let hex = "a".repeat(len);
                assert_eq!(
                    ShortId::from_hex(format, hex.as_bytes()),
                    Err(ObjectIdError::HexLength { format, len })
                );
            }

            let too_long = "a".repeat(65);
            assert_eq!(
                ShortId::from_hex(format, too_long.as_bytes()),
                Err(ObjectIdError::HexLength { format, len: 65 })
            );

            assert_eq!(
                ShortId::from_hex(format, b"abgd"),
                Err(ObjectIdError::InvalidHex { format, index: 2 })
            );
        }
    }

    #[test]
    fn sha1_zero_padding_rule_accepts_41_to_64_trailing_zeros_and_rejects_others() {
        let full_oid = ObjectId::from_hex(ObjectFormat::Sha1, HELLO_SHA1.as_bytes()).unwrap();

        for len in 41..=64 {
            let mut padded = HELLO_SHA1.to_string();
            padded.push_str(&"0".repeat(len - 40));
            let short = ShortId::from_hex(ObjectFormat::Sha1, padded.as_bytes()).unwrap();
            assert_eq!(short.hex_len(), 40);
            assert!(short.is_full());
            assert_eq!(short.to_full(), Some(full_oid));
            assert_eq!(short.to_string(), HELLO_SHA1);

            let mut bad_tail = HELLO_SHA1.to_string();
            bad_tail.push_str(&"0".repeat(len - 41));
            bad_tail.push('1');
            assert_eq!(
                ShortId::from_hex(ObjectFormat::Sha1, bad_tail.as_bytes()),
                Err(ObjectIdError::HexLength {
                    format: ObjectFormat::Sha1,
                    len,
                })
            );
        }

        // 65 digits with trailing zeros is still rejected.
        let len_65 = format!("{HELLO_SHA1}{}", "0".repeat(25));
        assert_eq!(
            ShortId::from_hex(ObjectFormat::Sha1, len_65.as_bytes()),
            Err(ObjectIdError::HexLength {
                format: ObjectFormat::Sha1,
                len: 65,
            })
        );
    }

    #[test]
    fn short_id_matching_checks_format_and_odd_nibble_boundary() {
        let sha1_oid = ObjectId::from_hex(ObjectFormat::Sha1, HELLO_SHA1.as_bytes()).unwrap();
        let sha256_oid = ObjectId::from_hex(ObjectFormat::Sha256, HELLO_SHA256.as_bytes()).unwrap();

        let short_sha1 = ShortId::from_hex(ObjectFormat::Sha1, b"ce013").unwrap();
        assert!(short_sha1.matches(&sha1_oid));
        assert!(!short_sha1.matches(&sha256_oid));

        let mismatch_odd = ShortId::from_hex(ObjectFormat::Sha1, b"ce014").unwrap();
        assert!(!mismatch_odd.matches(&sha1_oid));

        let mismatch_even = ShortId::from_hex(ObjectFormat::Sha1, b"ce02").unwrap();
        assert!(!mismatch_even.matches(&sha1_oid));

        // Sha256 short ID does not match sha1 OID even with same leading bytes.
        let sha256_prefix = ShortId::from_hex(ObjectFormat::Sha256, b"ce013").unwrap();
        assert!(!sha256_prefix.matches(&sha1_oid));
    }
}
