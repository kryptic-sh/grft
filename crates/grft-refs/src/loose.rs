//! Loose reference file parser.

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use crate::format::is_valid_refname;
use crate::{
    RefError,
    RefTarget,
};

/// Parses the contents of a loose reference file (`HEAD`, `FETCH_HEAD`,
/// `MERGE_HEAD`, `refs/heads/*`, etc.).
///
/// If `data` begins with `ref:`, skips ASCII spaces and tabs after `ref:`,
/// strips trailing ASCII whitespace (`\r`, `\n`, `' '`, `'\t'`), validates the
/// non-empty target ref name, and returns [`RefTarget::Symbolic`]. Otherwise,
/// reads the leading token up to the first ASCII whitespace byte (`' '`, `'\t'`,
/// `'\r'`, `'\n'`, `0x0b`, `0x0c`) and parses an exact [`ObjectId`] of
/// `format`, returning [`RefTarget::Direct`] (matching git's handling of
/// `FETCH_HEAD`, multi-line `MERGE_HEAD`, and trailing whitespace).
///
/// # Errors
///
/// Returns [`RefError::EmptySymrefTarget`] if a `ref:` line has no target,
/// [`RefError::InvalidRefname`] if a symbolic target violates refname rules, or
/// [`RefError::InvalidObjectId`] if a direct ref is not a valid hex object ID
/// for `format`.
pub fn parse_loose_ref(format: ObjectFormat, data: &[u8]) -> Result<RefTarget, RefError> {
    if let Some(after_prefix) = data.strip_prefix(b"ref:") {
        let start = after_prefix
            .iter()
            .position(|&b| !matches!(b, b' ' | b'\t'))
            .unwrap_or(after_prefix.len());
        let mut target = &after_prefix[start..];
        while let Some((&last, rest)) = target.split_last() {
            if matches!(last, b'\r' | b'\n' | b' ' | b'\t') {
                target = rest;
            } else {
                break;
            }
        }
        if target.is_empty() {
            return Err(RefError::EmptySymrefTarget);
        }
        if !is_valid_refname(target) {
            return Err(RefError::InvalidRefname {
                name: target.to_vec(),
            });
        }
        return Ok(RefTarget::Symbolic(target.to_vec()));
    }

    let end = data
        .iter()
        .position(|&b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0b' | b'\x0c'))
        .unwrap_or(data.len());
    let oid = ObjectId::from_hex(format, &data[..end])?;
    Ok(RefTarget::Direct(oid))
}

#[cfg(test)]
mod tests {
    use grft_hash::{
        ObjectFormat,
        ObjectId,
    };

    use super::parse_loose_ref;
    use crate::{
        RefError,
        RefTarget,
    };

    const SHA1_HEX: &str = "e1f5b055e00c45e03bb5cbec13038a05a205f4d6";
    const SHA256_HEX: &str = "41db4112790a5078349326922a45a8b62169dad05a7c5d6c9f19746ae46f9363";

    #[test]
    fn direct_loose_refs_parse_in_both_formats() {
        for (format, hex) in [
            (ObjectFormat::Sha1, SHA1_HEX),
            (ObjectFormat::Sha256, SHA256_HEX),
        ] {
            let expected = ObjectId::from_hex(format, hex.as_bytes()).unwrap();
            for suffix in ["", "\n", "\r\n", "   \n", "\t\x0b\x0c"] {
                let raw = format!("{hex}{suffix}");
                assert_eq!(
                    parse_loose_ref(format, raw.as_bytes()).unwrap(),
                    RefTarget::Direct(expected)
                );
            }
        }
    }

    #[test]
    fn fetch_head_and_multiline_merge_head_parse_leading_oid() {
        for (format, hex) in [
            (ObjectFormat::Sha1, SHA1_HEX),
            (ObjectFormat::Sha256, SHA256_HEX),
        ] {
            let expected = ObjectId::from_hex(format, hex.as_bytes()).unwrap();
            let fetch_head = format!(
                "{hex}\t\tbranch 'main' of https://example.com/repo.git\n\
                 {hex}\tnot-for-merge\tbranch 'other' of https://example.com/repo.git\n"
            );
            assert_eq!(
                parse_loose_ref(format, fetch_head.as_bytes()).unwrap(),
                RefTarget::Direct(expected)
            );

            let merge_head = format!("{hex}\n{hex}\n");
            assert_eq!(
                parse_loose_ref(format, merge_head.as_bytes()).unwrap(),
                RefTarget::Direct(expected)
            );
        }
    }

    #[test]
    fn symbolic_loose_refs_trim_spaces_and_newlines() {
        for raw in [
            &b"ref: refs/heads/main\n"[..],
            b"ref: \t refs/heads/main  \r\n",
            b"ref:refs/heads/main",
            b"ref: HEAD\n",
        ] {
            let target = parse_loose_ref(ObjectFormat::Sha1, raw).unwrap();
            assert!(matches!(target, RefTarget::Symbolic(_)));
        }
        assert_eq!(
            parse_loose_ref(ObjectFormat::Sha256, b"ref: \t refs/heads/main   \r\n").unwrap(),
            RefTarget::Symbolic(b"refs/heads/main".to_vec())
        );
    }

    #[test]
    fn empty_or_invalid_loose_refs_fail() {
        assert!(matches!(
            parse_loose_ref(ObjectFormat::Sha1, b"ref:   \n"),
            Err(RefError::EmptySymrefTarget)
        ));
        assert!(matches!(
            parse_loose_ref(ObjectFormat::Sha1, b"ref:"),
            Err(RefError::EmptySymrefTarget)
        ));
        assert!(matches!(
            parse_loose_ref(ObjectFormat::Sha1, b"ref: ../secret\n"),
            Err(RefError::InvalidRefname { .. })
        ));
        assert!(matches!(
            parse_loose_ref(ObjectFormat::Sha1, b"ref: refs/heads/a\nrefs/heads/b\n"),
            Err(RefError::InvalidRefname { .. })
        ));
        assert!(matches!(
            parse_loose_ref(ObjectFormat::Sha1, b""),
            Err(RefError::InvalidObjectId(_))
        ));
        assert!(matches!(
            parse_loose_ref(ObjectFormat::Sha1, b"not-a-hex-id\n"),
            Err(RefError::InvalidObjectId(_))
        ));
        assert!(matches!(
            parse_loose_ref(
                ObjectFormat::Sha1,
                format!("{SHA1_HEX}garbage\n").as_bytes()
            ),
            Err(RefError::InvalidObjectId(_))
        ));
        assert!(matches!(
            parse_loose_ref(
                ObjectFormat::Sha256,
                format!("{SHA256_HEX}garbage\n").as_bytes()
            ),
            Err(RefError::InvalidObjectId(_))
        ));
    }
}
