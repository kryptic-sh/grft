/// A parsed header value from a commit or tag header block.
pub enum HeaderValue<'a> {
    Single(&'a [u8]),
    Multi(Vec<u8>),
}

impl<'a> HeaderValue<'a> {
    pub fn as_single(&self) -> Option<&'a [u8]> {
        match self {
            Self::Single(bytes) => Some(bytes),
            Self::Multi(_) => None,
        }
    }

    pub fn into_vec(self) -> Vec<u8> {
        match self {
            Self::Single(bytes) => bytes.to_vec(),
            Self::Multi(vec) => vec,
        }
    }
}

/// The parsed header entries and trailing message slice of an object.
pub struct ParsedHeaders<'a> {
    pub headers: Vec<(&'a [u8], HeaderValue<'a>)>,
    pub message: &'a [u8],
}

/// Why a commit or tag header block is syntactically invalid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeaderError {
    #[error("malformed object header: continuation line without header")]
    OrphanContinuation,
    #[error("malformed object header: missing space separating header name and value")]
    MissingSeparator,
}

/// Splits a git commit or tag object payload into its parsed headers (with
/// multi-line continuation lines unfolded) and its message body after the
/// optional blank line.
pub fn split_headers_and_message<'a>(data: &'a [u8]) -> Result<ParsedHeaders<'a>, HeaderError> {
    let mut headers: Vec<(&'a [u8], HeaderValue<'a>)> = Vec::new();
    let mut pos = 0;

    while pos < data.len() {
        let (line, next_pos) = match data[pos..].iter().position(|&b| b == b'\n') {
            Some(rel) => (&data[pos..pos + rel], pos + rel + 1),
            None => (&data[pos..], data.len()),
        };

        if line.is_empty() {
            return Ok(ParsedHeaders {
                headers,
                message: &data[next_pos..],
            });
        }

        if let Some(cont) = line.strip_prefix(b" ") {
            let Some((_, prev_val)) = headers.last_mut() else {
                return Err(HeaderError::OrphanContinuation);
            };
            match prev_val {
                HeaderValue::Single(first) => {
                    let mut buf = Vec::with_capacity(first.len() + 1 + cont.len());
                    buf.extend_from_slice(first);
                    buf.push(b'\n');
                    buf.extend_from_slice(cont);
                    *prev_val = HeaderValue::Multi(buf);
                }
                HeaderValue::Multi(buf) => {
                    buf.push(b'\n');
                    buf.extend_from_slice(cont);
                }
            }
        } else {
            let Some(space) = line.iter().position(|&b| b == b' ') else {
                return Err(HeaderError::MissingSeparator);
            };
            let name = &line[..space];
            let value = &line[space + 1..];
            headers.push((name, HeaderValue::Single(value)));
        }

        pos = next_pos;
    }

    Ok(ParsedHeaders {
        headers,
        message: &[],
    })
}
