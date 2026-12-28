//! `packed-refs` file parser and lookup table.

use std::collections::BTreeMap;

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use crate::RefError;
use crate::format::is_valid_refname;

/// Parsed contents of a git `packed-refs` file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackedRefs {
    entries: BTreeMap<Vec<u8>, (ObjectId, Option<ObjectId>)>,
    fully_peeled: bool,
}

impl PackedRefs {
    /// Parses a `packed-refs` file for `format` from raw bytes.
    ///
    /// Supports optional leading `#` comment lines (including `# pack-refs with:
    /// ...` capability headers), `<hex-oid> <refname>` records with `\n` or
    /// `\r\n` endings, and optional `^<hex-oid>` peel lines immediately
    /// following a reference record.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidPackedRefs`] if a peel line appears before any
    /// reference or twice for the same reference, if a `#` comment appears after
    /// reference entries have started, or if a record line is malformed or has an
    /// invalid reference name. Returns [`RefError::InvalidObjectId`] if any
    /// object ID hex string is invalid for `format`.
    pub fn parse(format: ObjectFormat, data: &[u8]) -> Result<Self, RefError> {
        let mut entries: BTreeMap<Vec<u8>, (ObjectId, Option<ObjectId>)> = BTreeMap::new();
        let mut fully_peeled = false;
        let mut in_header = true;
        let mut last_ref: Option<Vec<u8>> = None;
        let mut peeled_seen = false;

        for (idx, raw_line) in split_lines(data).enumerate() {
            let line_num = idx + 1;
            let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);

            if line.is_empty() {
                return Err(RefError::InvalidPackedRefs {
                    line: line_num,
                    reason: "unexpected empty line",
                });
            }

            if let Some(comment) = line.strip_prefix(b"#") {
                if !in_header {
                    return Err(RefError::InvalidPackedRefs {
                        line: line_num,
                        reason: "comment line after reference entries",
                    });
                }
                if let Some(traits) = comment.strip_prefix(b" pack-refs with:")
                    && traits
                        .split(|b| b.is_ascii_whitespace())
                        .any(|t| t == b"fully-peeled")
                {
                    fully_peeled = true;
                }
                continue;
            }

            in_header = false;

            if let Some(peeled_hex) = line.strip_prefix(b"^") {
                let Some(ref_name) = last_ref.as_ref() else {
                    return Err(RefError::InvalidPackedRefs {
                        line: line_num,
                        reason: "peeled entry without preceding reference",
                    });
                };
                if peeled_seen {
                    return Err(RefError::InvalidPackedRefs {
                        line: line_num,
                        reason: "duplicate peeled entry for reference",
                    });
                }
                let peeled_oid = ObjectId::from_hex(format, peeled_hex)?;
                if let Some(entry) = entries.get_mut(ref_name) {
                    entry.1 = Some(peeled_oid);
                }
                peeled_seen = true;
                continue;
            }

            let Some(space) = line.iter().position(|&b| b == b' ') else {
                return Err(RefError::InvalidPackedRefs {
                    line: line_num,
                    reason: "missing space between object ID and reference name",
                });
            };
            let hex = &line[..space];
            let name = &line[space + 1..];
            let oid = ObjectId::from_hex(format, hex)?;
            if !is_valid_refname(name) {
                return Err(RefError::InvalidPackedRefs {
                    line: line_num,
                    reason: "invalid reference name",
                });
            }
            let name_vec = name.to_vec();
            entries.insert(name_vec.clone(), (oid, None));
            last_ref = Some(name_vec);
            peeled_seen = false;
        }

        Ok(Self {
            entries,
            fully_peeled,
        })
    }

    /// Looks up a reference by full name, returning its object ID and optional
    /// peeled object ID.
    pub fn get(&self, name: &[u8]) -> Option<(ObjectId, Option<ObjectId>)> {
        self.entries.get(name).copied()
    }

    /// Iterates over all packed references in byte-sorted name order, yielding
    /// `(name, oid, peeled)`.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], ObjectId, Option<ObjectId>)> {
        self.entries
            .iter()
            .map(|(name, &(oid, peeled))| (name.as_slice(), oid, peeled))
    }

    /// Returns the number of packed references.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if there are no packed references.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` if the `packed-refs` header included `fully-peeled`.
    pub const fn is_fully_peeled(&self) -> bool {
        self.fully_peeled
    }
}

/// Splits `data` on `\n`, omitting a single empty trailing slice produced by a
/// final newline.
fn split_lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let trimmed = data.strip_suffix(b"\n").unwrap_or(data);
    let empty = data.is_empty();
    trimmed.split(|&b| b == b'\n').skip(usize::from(empty))
}

#[cfg(test)]
mod tests {
    use grft_hash::{
        ObjectFormat,
        ObjectId,
    };

    use super::PackedRefs;
    use crate::RefError;

    // Genuine git 2.56.1 `packed-refs` output for SHA-1 and SHA-256.
    const SHA1_MAIN: &str = "e1f5b055e00c45e03bb5cbec13038a05a205f4d6";
    const SHA1_TAG: &str = "0a8678053c0b631c830e520216eb184aeddfb282";
    const SHA256_MAIN: &str = "41db4112790a5078349326922a45a8b62169dad05a7c5d6c9f19746ae46f9363";
    const SHA256_TAG: &str = "513ebf41221f2cd719785fe6926c71ad9bd8293eb32a730ce6b549e59947102c";

    #[test]
    fn packed_refs_parses_sha1_and_sha256_with_peeled_tags() {
        for (format, main_hex, tag_hex) in [
            (ObjectFormat::Sha1, SHA1_MAIN, SHA1_TAG),
            (ObjectFormat::Sha256, SHA256_MAIN, SHA256_TAG),
        ] {
            let input = format!(
                "# pack-refs with: peeled fully-peeled sorted \n\
                 {main_hex} refs/heads/main\n\
                 {main_hex} refs/tags/lightweight\n\
                 {tag_hex} refs/tags/v1.0\n\
                 ^{main_hex}\n"
            );
            let packed = PackedRefs::parse(format, input.as_bytes()).unwrap();
            let main_oid = ObjectId::from_hex(format, main_hex.as_bytes()).unwrap();
            let tag_oid = ObjectId::from_hex(format, tag_hex.as_bytes()).unwrap();

            assert!(packed.is_fully_peeled());
            assert_eq!(packed.len(), 3);
            assert!(!packed.is_empty());
            assert_eq!(packed.get(b"refs/heads/main"), Some((main_oid, None)));
            assert_eq!(packed.get(b"refs/tags/lightweight"), Some((main_oid, None)));
            assert_eq!(
                packed.get(b"refs/tags/v1.0"),
                Some((tag_oid, Some(main_oid)))
            );
            assert_eq!(packed.get(b"refs/heads/missing"), None);

            let collected: Vec<_> = packed.iter().collect();
            assert_eq!(
                collected,
                vec![
                    (&b"refs/heads/main"[..], main_oid, None),
                    (&b"refs/tags/lightweight"[..], main_oid, None),
                    (&b"refs/tags/v1.0"[..], tag_oid, Some(main_oid)),
                ]
            );
        }
    }

    #[test]
    fn empty_and_crlf_packed_refs_parse() {
        let empty = PackedRefs::parse(ObjectFormat::Sha1, b"").unwrap();
        assert!(empty.is_empty());
        assert!(!empty.is_fully_peeled());

        let crlf = format!("# pack-refs with: peeled\r\n{SHA1_MAIN} refs/heads/main\r\n");
        let packed = PackedRefs::parse(ObjectFormat::Sha1, crlf.as_bytes()).unwrap();
        assert!(!packed.is_fully_peeled());
        assert_eq!(packed.len(), 1);
    }

    #[test]
    fn malformed_packed_refs_are_rejected() {
        let orphan_peel = format!("^{SHA1_MAIN}\n");
        assert!(matches!(
            PackedRefs::parse(ObjectFormat::Sha1, orphan_peel.as_bytes()),
            Err(RefError::InvalidPackedRefs { line: 1, .. })
        ));

        let double_peel = format!("{SHA1_TAG} refs/tags/v1.0\n^{SHA1_MAIN}\n^{SHA1_MAIN}\n");
        assert!(matches!(
            PackedRefs::parse(ObjectFormat::Sha1, double_peel.as_bytes()),
            Err(RefError::InvalidPackedRefs { line: 3, .. })
        ));

        let late_comment = format!("{SHA1_MAIN} refs/heads/main\n# comment\n");
        assert!(matches!(
            PackedRefs::parse(ObjectFormat::Sha1, late_comment.as_bytes()),
            Err(RefError::InvalidPackedRefs { line: 2, .. })
        ));

        let bad_ref = format!("{SHA1_MAIN} refs/heads/../bad\n");
        assert!(matches!(
            PackedRefs::parse(ObjectFormat::Sha1, bad_ref.as_bytes()),
            Err(RefError::InvalidPackedRefs { line: 1, .. })
        ));

        assert!(matches!(
            PackedRefs::parse(ObjectFormat::Sha1, b"nothex refs/heads/main\n"),
            Err(RefError::InvalidObjectId(_))
        ));
    }
}
