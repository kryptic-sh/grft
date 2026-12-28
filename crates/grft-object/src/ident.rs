/// A parsed git author, committer, or tagger identity line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity<'a> {
    /// The display name bytes before ` <email>`.
    pub name: &'a [u8],
    /// The email address bytes inside `<...>`.
    pub email: &'a [u8],
    /// Unix timestamp in seconds.
    pub timestamp: i64,
    /// Raw 5-byte timezone offset (`[+-]HHMM`).
    pub tz_offset: &'a [u8],
}

/// Why a line does not parse as a git [`Identity`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentError {
    /// The identity line contained a newline byte.
    #[error("malformed identity: unexpected newline")]
    UnexpectedNewline,
    /// The identity line had no `<` starting the email.
    #[error("malformed identity: missing '<' before email")]
    MissingEmailStart,
    /// The identity line had no single space immediately before `<`.
    #[error("malformed identity: missing space before email")]
    MissingSpaceBeforeEmail,
    /// The identity line had no `>` ending the email.
    #[error("malformed identity: missing '>' after email")]
    MissingEmailEnd,
    /// The name, email, or trailing fields contained nested `<` or `>`.
    #[error("malformed identity: nested '<' or '>'")]
    NestedAngleBracket,
    /// The timestamp did not start with a space after `>`.
    #[error("malformed identity: missing space before timestamp")]
    MissingSpaceBeforeTimestamp,
    /// No space separated the timestamp from the timezone offset.
    #[error("malformed identity: missing space before timezone")]
    MissingSpaceBeforeTimezone,
    /// The timestamp was not a valid signed decimal `i64`.
    #[error("malformed identity: invalid timestamp")]
    InvalidTimestamp,
    /// The timezone was not `[+-]` followed by four ASCII digits.
    #[error("malformed identity: invalid timezone offset")]
    InvalidTimezone,
}

impl<'a> Identity<'a> {
    /// Parses `<name> <<email>> <timestamp> <tz>` strictly from raw bytes.
    ///
    /// # Errors
    ///
    /// Returns [`IdentError`] if angle brackets are missing or nested, any
    /// separator space is missing, a newline appears in the line, the
    /// timestamp does not parse as a signed decimal `i64`, or the timezone is
    /// not `[+-]` followed by four ASCII digits.
    pub fn parse(line: &'a [u8]) -> Result<Self, IdentError> {
        if line.contains(&b'\n') {
            return Err(IdentError::UnexpectedNewline);
        }
        let Some(lt) = line.iter().position(|&b| b == b'<') else {
            return Err(IdentError::MissingEmailStart);
        };
        let Some(name) = line[..lt].strip_suffix(b" ") else {
            return Err(IdentError::MissingSpaceBeforeEmail);
        };
        if name.contains(&b'>') {
            return Err(IdentError::NestedAngleBracket);
        }

        let after_lt = &line[lt + 1..];
        let Some(gt_rel) = after_lt.iter().position(|&b| b == b'>') else {
            return Err(IdentError::MissingEmailEnd);
        };
        let email = &after_lt[..gt_rel];
        if email.contains(&b'<') {
            return Err(IdentError::NestedAngleBracket);
        }

        let after_gt = &after_lt[gt_rel + 1..];
        if after_gt.contains(&b'<') || after_gt.contains(&b'>') {
            return Err(IdentError::NestedAngleBracket);
        }
        let Some(ts_and_tz) = after_gt.strip_prefix(b" ") else {
            return Err(IdentError::MissingSpaceBeforeTimestamp);
        };
        let Some(space) = ts_and_tz.iter().position(|&b| b == b' ') else {
            return Err(IdentError::MissingSpaceBeforeTimezone);
        };
        let ts_bytes = &ts_and_tz[..space];
        let tz_offset = &ts_and_tz[space + 1..];

        let timestamp = parse_timestamp(ts_bytes)?;
        if !is_valid_timezone(tz_offset) {
            return Err(IdentError::InvalidTimezone);
        }

        Ok(Self {
            name,
            email,
            timestamp,
            tz_offset,
        })
    }
}

fn parse_timestamp(bytes: &[u8]) -> Result<i64, IdentError> {
    let digits = bytes
        .strip_prefix(b"-")
        .or_else(|| bytes.strip_prefix(b"+"))
        .unwrap_or(bytes);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(IdentError::InvalidTimestamp);
    }
    let s = std::str::from_utf8(bytes).map_err(|_| IdentError::InvalidTimestamp)?;
    s.parse::<i64>().map_err(|_| IdentError::InvalidTimestamp)
}

fn is_valid_timezone(bytes: &[u8]) -> bool {
    bytes.len() == 5 && matches!(bytes[0], b'+' | b'-') && bytes[1..].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests;
