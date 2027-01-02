//! Placeholder expansion for `format:` and `tformat:` strings.

use grft_core::hash::ObjectId;
use grft_core::object::{
    Commit,
    Identity,
};
use grft_core::odb::{
    Odb,
    OdbError,
};

use super::decoration::write_decorations;
use super::{
    DateMode,
    Decoration,
    commit_body,
    commit_subject,
    format_date,
};
use crate::rev_diag::format_odb_oid;

#[expect(
    clippy::too_many_arguments,
    reason = "expands user format placeholders over a commit's parsed fields"
)]
pub(super) fn expand_user_format(
    odb: &Odb,
    oid: &ObjectId,
    commit: &Commit<'_>,
    decorations: &[Decoration],
    abbrev: Option<usize>,
    date_mode: DateMode,
    fmt: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), OdbError> {
    let mut i = 0usize;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            let start = i;
            while i < fmt.len() && fmt[i] != b'%' {
                i += 1;
            }
            out.extend_from_slice(&fmt[start..i]);
            continue;
        }
        if i + 1 >= fmt.len() {
            out.push(b'%');
            break;
        }
        match fmt[i + 1] {
            b'%' => {
                out.push(b'%');
                i += 2;
            }
            b'n' => {
                out.push(b'\n');
                i += 2;
            }
            b'H' => {
                out.extend_from_slice(oid.to_string().as_bytes());
                i += 2;
            }
            b'h' => {
                let s = format_odb_oid(odb, oid, abbrev)?;
                out.extend_from_slice(s.as_bytes());
                i += 2;
            }
            b'T' => {
                out.extend_from_slice(commit.tree.to_string().as_bytes());
                i += 2;
            }
            b't' => {
                let s = format_odb_oid(odb, &commit.tree, abbrev)?;
                out.extend_from_slice(s.as_bytes());
                i += 2;
            }
            b'P' => {
                for (idx, p) in commit.parents.iter().enumerate() {
                    if idx > 0 {
                        out.push(b' ');
                    }
                    out.extend_from_slice(p.to_string().as_bytes());
                }
                i += 2;
            }
            b'p' => {
                for (idx, p) in commit.parents.iter().enumerate() {
                    if idx > 0 {
                        out.push(b' ');
                    }
                    let s = format_odb_oid(odb, p, abbrev)?;
                    out.extend_from_slice(s.as_bytes());
                }
                i += 2;
            }
            b's' => {
                out.extend_from_slice(&commit_subject(commit.message));
                i += 2;
            }
            b'b' => {
                out.extend_from_slice(&commit_body(commit.message));
                i += 2;
            }
            b'B' => {
                out.extend_from_slice(commit.message);
                i += 2;
            }
            b'd' => {
                write_decorations(decorations, false, true, out);
                i += 2;
            }
            b'D' => {
                write_decorations(decorations, false, false, out);
                i += 2;
            }
            b'x' => {
                if let Some(byte) = fmt.get(i + 2..i + 4).and_then(parse_hex_byte) {
                    out.push(byte);
                    i += 4;
                } else {
                    out.extend_from_slice(b"%x");
                    i += 2;
                }
            }
            b'a' => {
                if expand_ident_placeholder(&commit.author, fmt.get(i + 2).copied(), date_mode, out)
                {
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'c' => {
                if expand_ident_placeholder(
                    &commit.committer,
                    fmt.get(i + 2).copied(),
                    date_mode,
                    out,
                ) {
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            _ => {
                out.push(b'%');
                i += 1;
            }
        }
    }
    Ok(())
}

fn expand_ident_placeholder(
    ident: &Identity<'_>,
    kind: Option<u8>,
    date_mode: DateMode,
    out: &mut Vec<u8>,
) -> bool {
    match kind {
        Some(b'n') => out.extend_from_slice(ident.name),
        Some(b'e') => out.extend_from_slice(ident.email),
        Some(b'd') => {
            out.extend_from_slice(&format_date(ident.timestamp, ident.tz_offset, date_mode))
        }
        Some(b't') => out.extend_from_slice(ident.timestamp.to_string().as_bytes()),
        Some(b'i') => {
            out.extend_from_slice(&format_date(
                ident.timestamp,
                ident.tz_offset,
                DateMode::Iso,
            ));
        }
        Some(b'I') => {
            out.extend_from_slice(&format_date(
                ident.timestamp,
                ident.tz_offset,
                DateMode::IsoStrict,
            ));
        }
        _ => return false,
    }
    true
}

fn parse_hex_byte(pair: &[u8]) -> Option<u8> {
    if pair.len() != 2 {
        return None;
    }
    let hi = hex_nibble(pair[0])?;
    let lo = hex_nibble(pair[1])?;
    Some((hi << 4) | lo)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
