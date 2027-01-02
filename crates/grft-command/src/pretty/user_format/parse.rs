//! Reading a format string into a [`Template`].

use grft_core::config::parse_color;
use grft_core::environment::Environment;

use super::refused::{
    dangling_padding_len,
    refused_len,
};
use super::{
    DateMode,
    DecorationStyle,
    Field,
    Item,
    Magic,
    Placeholder,
    Template,
    Who,
};

/// The terminal width a negative `%<|(<n>)` counts back from: `COLUMNS`, or
/// 80. grft asks no terminal for its width.
pub fn terminal_columns(env: &Environment) -> i32 {
    env.var("COLUMNS")
        .and_then(|value| value.to_str())
        .and_then(|value| value.parse().ok())
        .filter(|&columns| columns > 0)
        .unwrap_or(80)
}

impl Template {
    /// Parses `format`. What git does not know stays literal text, as git
    /// prints it.
    pub(crate) fn parse(format: &[u8], columns: i32) -> Self {
        let mut template = Self::default();
        let mut literal = Vec::new();
        let mut rest = format;
        // Where the last `)` and `,` are, so that nothing searches for one
        // that is not left. Each is the length of the format from that byte on.
        let left_from = |byte: u8| {
            format
                .iter()
                .rposition(|&b| b == byte)
                .map(|at| format.len() - at)
        };
        let (close, comma) = (left_from(b')'), left_from(b','));
        // A malformed padding that still pads what the next `%` expands to.
        let mut dangling: Option<Vec<u8>> = None;
        while let Some((&byte, after)) = rest.split_first() {
            if byte != b'%' {
                literal.push(byte);
                rest = after;
                continue;
            }
            if let Some(after) = after.strip_prefix(b"%") {
                literal.push(b'%');
                rest = after;
                continue;
            }
            let (magic, body) = match after.split_first() {
                Some((b'+', body)) => (Magic::LineFeed, body),
                Some((b'-', body)) => (Magic::DeleteLineFeeds, body),
                Some((b' ', body)) => (Magic::Space, body),
                _ => (Magic::None, after),
            };
            // git takes no `+`, `-` or space before `%w`.
            if magic != Magic::None && body.first() == Some(&b'w') {
                literal.push(b'%');
                rest = after;
                continue;
            }
            if template.refused.is_none() {
                template.refused = dangling.take();
            }
            let holds = |from: Option<usize>| from.is_some_and(|from| body.len() >= from);
            let closed = holds(close);
            if (closed || holds(comma))
                && let Some(len) = dangling_padding_len(body, columns)
            {
                dangling = Some([b"%", &body[..len]].concat());
            }
            let parsed = if !closed && needs_close(body) {
                None
            } else if let Some(len) = refused_len(body, columns) {
                if template.refused.is_none() {
                    template.refused = Some([b"%", &body[..len]].concat());
                }
                Some((Placeholder::Text(Vec::new()), len))
            } else {
                placeholder(body)
            };
            let (what, len) = match parsed {
                Some(parsed) => parsed,
                // `%+` and its kin go, even before what is no placeholder.
                None if magic != Magic::None => (Placeholder::Text(Vec::new()), 0),
                None => {
                    literal.push(b'%');
                    rest = after;
                    continue;
                }
            };
            if !literal.is_empty() {
                let text = std::mem::take(&mut literal);
                template.items.push(Item::Literal(text));
            }
            template.items.push(Item::Expand(magic, what));
            rest = &body[len..];
        }
        if !literal.is_empty() {
            template.items.push(Item::Literal(literal));
        }
        template
    }
}

/// Whether what `body` starts can only be a placeholder with a `)`.
const fn needs_close(body: &[u8]) -> bool {
    matches!(body, [b'(' | b'<' | b'>', ..] | [b'C' | b'w', b'(', ..])
}

/// The placeholder at the start of `body` (after its `%` and magic) and the
/// bytes it takes.
fn placeholder(body: &[u8]) -> Option<(Placeholder, usize)> {
    let (&first, after) = body.split_first()?;
    let one = match first {
        b'n' => Placeholder::Text(b"\n".to_vec()),
        b'H' => Placeholder::Commit { abbrev: false },
        b'h' => Placeholder::Commit { abbrev: true },
        b'T' => Placeholder::Tree { abbrev: false },
        b't' => Placeholder::Tree { abbrev: true },
        b'P' => Placeholder::Parents { abbrev: false },
        b'p' => Placeholder::Parents { abbrev: true },
        b's' => Placeholder::Subject,
        b'f' => Placeholder::SanitizedSubject,
        b'b' => Placeholder::Body,
        b'B' => Placeholder::RawBody,
        b'e' => Placeholder::Encoding,
        b'd' => Placeholder::Decorate(DecorationStyle::default()),
        b'D' => Placeholder::Decorate(DecorationStyle::bare()),
        b'S' => Placeholder::Source,
        b'm' => Placeholder::Mark,
        b'x' => {
            let byte = hex_byte(after)?;
            return Some((Placeholder::Text(vec![byte]), 3));
        }
        b'a' => return person(Who::Author, after),
        b'c' => return person(Who::Committer, after),
        b'C' => return color(after),
        b'(' => return long_form(body),
        _ => return None,
    };
    Some((one, 1))
}

fn person(who: Who, after: &[u8]) -> Option<(Placeholder, usize)> {
    let field = match after.first()? {
        b'n' => Field::Name,
        b'e' => Field::Email,
        b'l' => Field::LocalPart,
        b't' => Field::Timestamp,
        b'd' => Field::Date(None),
        b'D' => Field::Date(Some(DateMode::Rfc)),
        b'r' => Field::Date(Some(DateMode::Relative)),
        b'i' => Field::Date(Some(DateMode::Iso)),
        b'I' => Field::Date(Some(DateMode::IsoStrict)),
        b's' => Field::Date(Some(DateMode::Short)),
        b'h' => Field::Date(Some(DateMode::Human)),
        _ => return None,
    };
    Some((Placeholder::Person(who, field), 2))
}

/// A color, after `%C`. grft prints none, so each expands to nothing except
/// the ones asked for with `always`.
fn color(after: &[u8]) -> Option<(Placeholder, usize)> {
    let nothing = Placeholder::Text(Vec::new());
    if let Some(spec) = after.strip_prefix(b"(") {
        let end = spec.iter().position(|&b| b == b')')?;
        let what = match spec[..end].strip_prefix(b"always,") {
            Some(name) => match parse_color(name) {
                Ok(codes) => Placeholder::Text(codes.into_bytes()),
                Err(_) => Placeholder::BadColor(name.to_vec()),
            },
            None => nothing,
        };
        // `C(`, the spec and `)`.
        return Some((what, end + 3));
    }
    let name = [&b"red"[..], b"green", b"blue", b"reset"]
        .into_iter()
        .find(|name| after.starts_with(name))?;
    Some((nothing, name.len() + 1))
}

/// A `(...)` placeholder that grft expands; `body` starts at the `(`.
fn long_form(body: &[u8]) -> Option<(Placeholder, usize)> {
    // Only `format-patch` numbers patches; elsewhere both are zero.
    for name in [&b"(count)"[..], b"(total)"] {
        if body.starts_with(name) {
            return Some((Placeholder::Text(b"0".to_vec()), name.len()));
        }
    }
    let mut style = DecorationStyle::default();
    let len = options(body, b"(decorate", |name, value| {
        let slot = match name {
            b"prefix" => &mut style.prefix,
            b"suffix" => &mut style.suffix,
            b"separator" => &mut style.separator,
            b"pointer" => &mut style.pointer,
            b"tag" => &mut style.tag,
            _ => return false,
        };
        *slot = literal_codes(value.unwrap_or_default());
        true
    })?;
    Some((Placeholder::Decorate(style), len))
}

/// Reads `<head>)` or `<head>:<name>[=<value>],...)` at the start of `body`
/// and returns its length, or `None` when it is not that or `accept` refuses
/// an option. A value ends at the first `,` or `)`.
pub(super) fn options(
    body: &[u8],
    head: &[u8],
    mut accept: impl FnMut(&[u8], Option<&[u8]>) -> bool,
) -> Option<usize> {
    let mut rest = body.strip_prefix(head)?;
    if let Some(after) = rest.strip_prefix(b":") {
        rest = after;
        while !rest.starts_with(b")") {
            // No name holds a `%`: stopping at one keeps a run of openings
            // from being read to its end each time.
            let end = rest
                .iter()
                .position(|&b| matches!(b, b'=' | b',' | b')' | b'%'))?;
            if rest[end] == b'%' {
                return None;
            }
            let name = &rest[..end];
            rest = &rest[end..];
            let mut value = None;
            if let Some(after) = rest.strip_prefix(b"=") {
                let end = after.iter().position(|&b| matches!(b, b',' | b')'))?;
                value = Some(&after[..end]);
                rest = &after[end..];
            }
            if !accept(name, value) {
                return None;
            }
            rest = rest.strip_prefix(b",").unwrap_or(rest);
        }
    }
    let rest = rest.strip_prefix(b")")?;
    Some(body.len() - rest.len())
}

/// An option value with its `%n`, `%%` and `%x<hex>` expanded.
fn literal_codes(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte != b'%' {
            out.push(byte);
        } else if let Some(after) = rest.strip_prefix(b"%") {
            out.push(b'%');
            rest = after;
        } else if let Some(after) = rest.strip_prefix(b"n") {
            out.push(b'\n');
            rest = after;
        } else if let Some(byte) = rest.strip_prefix(b"x").and_then(hex_byte) {
            out.push(byte);
            rest = &rest[3..];
        } else {
            out.push(b'%');
        }
    }
    out
}

/// The byte the first two bytes of `pair` spell in hexadecimal.
fn hex_byte(pair: &[u8]) -> Option<u8> {
    let (&hi, &lo) = (pair.first()?, pair.get(1)?);
    Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
