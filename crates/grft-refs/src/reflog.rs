//! Git reflog parser (`logs/<ref>`).

use grft_hash::{
    ObjectFormat,
    ObjectId,
};
use grft_object::Identity;

use crate::RefError;

/// An owned identity and timestamp recorded in a [`ReflogEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReflogIdentity {
    /// The display name bytes before ` <email>`.
    pub name: Vec<u8>,
    /// The email address bytes inside `<...>`.
    pub email: Vec<u8>,
    /// Unix timestamp in seconds.
    pub timestamp: i64,
    /// Raw 5-byte timezone offset (`[+-]HHMM`).
    pub tz_offset: Vec<u8>,
}

impl From<Identity<'_>> for ReflogIdentity {
    fn from(ident: Identity<'_>) -> Self {
        Self {
            name: ident.name.to_vec(),
            email: ident.email.to_vec(),
            timestamp: ident.timestamp,
            tz_offset: ident.tz_offset.to_vec(),
        }
    }
}

/// A single entry parsed from a git reflog file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReflogEntry {
    /// Previous object ID (all zeros when the ref was created).
    pub old_oid: ObjectId,
    /// New object ID (all zeros when the ref was deleted).
    pub new_oid: ObjectId,
    /// Identity and timestamp of the update.
    pub identity: ReflogIdentity,
    /// Reflog message bytes (empty if the line had no `\t<message>`).
    pub message: Vec<u8>,
}

/// Parses reflog entries from raw `logs/<ref>` bytes in `format`.
///
/// Each line has the form
/// `<old-hex> <new-hex> <name> <<email>> <timestamp> <tz>[\t<message>]`,
/// terminated by `\n` or `\r\n`. Lines without `\t` are accepted with an empty
/// message.
///
/// # Errors
///
/// Returns [`RefError::InvalidReflog`] if a line is empty or missing expected
/// field separators, [`RefError::InvalidObjectId`] if either hex object ID is
/// malformed for `format`, or [`RefError::InvalidReflogIdentity`] if the
/// identity/timestamp segment cannot be parsed.
pub fn parse_reflog(format: ObjectFormat, data: &[u8]) -> Result<Vec<ReflogEntry>, RefError> {
    if data.is_empty() {
        return Ok(Vec::new());
    }

    let trimmed = data.strip_suffix(b"\n").unwrap_or(data);
    let mut entries = Vec::new();

    for (idx, raw_line) in trimmed.split(|&b| b == b'\n').enumerate() {
        let line_num = idx + 1;
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() {
            return Err(RefError::InvalidReflog {
                line: line_num,
                reason: "unexpected empty line",
            });
        }

        let Some(sp1) = line.iter().position(|&b| b == b' ') else {
            return Err(RefError::InvalidReflog {
                line: line_num,
                reason: "missing space after old object ID",
            });
        };
        let old_oid = ObjectId::from_hex(format, &line[..sp1])?;

        let after_old = &line[sp1 + 1..];
        let Some(sp2) = after_old.iter().position(|&b| b == b' ') else {
            return Err(RefError::InvalidReflog {
                line: line_num,
                reason: "missing space after new object ID",
            });
        };
        let new_oid = ObjectId::from_hex(format, &after_old[..sp2])?;

        let tail = &after_old[sp2 + 1..];
        let (ident_bytes, message) = match tail.iter().position(|&b| b == b'\t') {
            Some(tab) => (&tail[..tab], tail[tab + 1..].to_vec()),
            None => (tail, Vec::new()),
        };

        let ident =
            Identity::parse(ident_bytes).map_err(|source| RefError::InvalidReflogIdentity {
                line: line_num,
                source,
            })?;

        entries.push(ReflogEntry {
            old_oid,
            new_oid,
            identity: ident.into(),
            message,
        });
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use grft_hash::{
        ObjectFormat,
        ObjectId,
    };

    use super::parse_reflog;
    use crate::RefError;

    const SHA1_ZERO: &str = "0000000000000000000000000000000000000000";
    const SHA1_FIRST: &str = "7c95de563c063f9fd864aa6869600eb69666cd03";
    const SHA1_SECOND: &str = "e1f5b055e00c45e03bb5cbec13038a05a205f4d6";

    const SHA256_ZERO: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    const SHA256_FIRST: &str = "41a219d75df268997a928feebf5831a32ef5edac83268e19b6fe8bafc8b3d7e2";
    const SHA256_SECOND: &str = "41db4112790a5078349326922a45a8b62169dad05a7c5d6c9f19746ae46f9363";

    #[test]
    fn reflog_parses_sha1_and_sha256_entries() {
        for (format, zero, first, second) in [
            (ObjectFormat::Sha1, SHA1_ZERO, SHA1_FIRST, SHA1_SECOND),
            (
                ObjectFormat::Sha256,
                SHA256_ZERO,
                SHA256_FIRST,
                SHA256_SECOND,
            ),
        ] {
            let input = format!(
                "{zero} {first} Test User <test@example.com> 1798499899 +0800\tcommit (initial): initial\n\
                 {first} {second} Test User <test@example.com> 1798499900 -0500\tcommit: second\n"
            );
            let entries = parse_reflog(format, input.as_bytes()).unwrap();
            assert_eq!(entries.len(), 2);

            assert_eq!(
                entries[0].old_oid,
                ObjectId::from_hex(format, zero.as_bytes()).unwrap()
            );
            assert_eq!(
                entries[0].new_oid,
                ObjectId::from_hex(format, first.as_bytes()).unwrap()
            );
            assert_eq!(entries[0].identity.name, b"Test User");
            assert_eq!(entries[0].identity.email, b"test@example.com");
            assert_eq!(entries[0].identity.timestamp, 1_798_499_899);
            assert_eq!(entries[0].identity.tz_offset, b"+0800");
            assert_eq!(entries[0].message, b"commit (initial): initial");

            assert_eq!(
                entries[1].new_oid,
                ObjectId::from_hex(format, second.as_bytes()).unwrap()
            );
            assert_eq!(entries[1].identity.tz_offset, b"-0500");
            assert_eq!(entries[1].message, b"commit: second");
        }
    }

    #[test]
    fn reflog_accepts_empty_file_and_lines_without_tab() {
        assert!(parse_reflog(ObjectFormat::Sha1, b"").unwrap().is_empty());

        let no_tab = format!("{SHA1_ZERO} {SHA1_FIRST} User <u@example.com> 1000 +0000\n");
        let entries = parse_reflog(ObjectFormat::Sha1, no_tab.as_bytes()).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].message.is_empty());

        let empty_tab = format!("{SHA1_ZERO} {SHA1_FIRST} User <u@example.com> 1000 +0000\t\r\n");
        let entries = parse_reflog(ObjectFormat::Sha1, empty_tab.as_bytes()).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].message.is_empty());
    }

    #[test]
    fn malformed_reflog_lines_are_rejected() {
        assert!(matches!(
            parse_reflog(ObjectFormat::Sha1, b"\n"),
            Err(RefError::InvalidReflog { line: 1, .. })
        ));
        assert!(matches!(
            parse_reflog(ObjectFormat::Sha1, b"badhex"),
            Err(RefError::InvalidReflog { line: 1, .. })
        ));
        assert!(matches!(
            parse_reflog(ObjectFormat::Sha1, format!("{SHA1_ZERO} bad\n").as_bytes()),
            Err(RefError::InvalidReflog { line: 1, .. })
        ));
        assert!(matches!(
            parse_reflog(
                ObjectFormat::Sha1,
                format!("{SHA1_ZERO} {SHA1_FIRST} not-an-ident\tmsg\n").as_bytes()
            ),
            Err(RefError::InvalidReflogIdentity { line: 1, .. })
        ));
    }
}
