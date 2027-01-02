//! The `author`, `committer` and `tagger` headers, read as leniently as git
//! reads them for a ref: a bad line gives what can still be found, and the
//! email and date are sought past the end of their line.

use super::atom::is_space;

/// The bytes from the value of the first `<who> ` header on, to the end of
/// the object.
pub(super) fn header<'a>(object: &'a [u8], who: &[u8]) -> Option<&'a [u8]> {
    let mut rest = object;
    while !rest.is_empty() && !rest.starts_with(b"\n") {
        if let Some(value) = rest
            .strip_prefix(who)
            .and_then(|after| after.strip_prefix(b" "))
        {
            return Some(value);
        }
        let end = rest.iter().position(|&b| b == b'\n')?;
        rest = &rest[end + 1..];
    }
    None
}

/// The value's own line.
pub(super) fn line(value: &[u8]) -> &[u8] {
    value.split(|&b| b == b'\n').next().unwrap_or_default()
}

/// What is before the first ` <` of the line.
pub(super) fn name(value: &[u8]) -> &[u8] {
    let line = line(value);
    line.windows(2)
        .position(|pair| pair == b" <")
        .map_or(&[][..], |at| &line[..at])
}

/// `<...>`: from the first `<` to the first `>` after it.
pub(super) fn bracketed_email(value: &[u8]) -> Option<&[u8]> {
    let start = value.iter().position(|&b| b == b'<')?;
    let end = value[start..].iter().position(|&b| b == b'>')?;
    Some(&value[start..=start + end])
}

/// The timestamp and zone after the first `> `, or `None` when there is none
/// or either is too large to hold.
pub(super) fn date(value: &[u8]) -> Option<(u64, i32)> {
    let at = value.windows(2).position(|pair| pair == b"> ")?;
    let text = &value[at + 2..];
    let (negative, magnitude, rest) = integer(text);
    let timestamp = match magnitude {
        None => u64::MAX,
        Some(n) if negative => n.wrapping_neg(),
        Some(n) => n,
    };
    let (negative, magnitude, _) = integer(rest);
    let zone = magnitude.and_then(|n| {
        if negative {
            0i64.checked_sub_unsigned(n)
        } else {
            i64::try_from(n).ok()
        }
    })?;
    // The ends of the range stand for an overflow.
    if timestamp == u64::MAX || zone == i64::MAX || zone == i64::MIN {
        return None;
    }
    // The low 32 bits, as git keeps them.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "git truncates the same way"
    )]
    let zone = zone as i32;
    Some((timestamp, zone))
}

/// An integer at the start of `text`, as C reads one: its sign, its size
/// (`None` past `u64`) and what follows. With no digits it is zero, and
/// nothing is consumed.
fn integer(text: &[u8]) -> (bool, Option<u64>, &[u8]) {
    let start = text
        .iter()
        .position(|&b| !is_space(b))
        .unwrap_or(text.len());
    let mut rest = &text[start..];
    let negative = rest.first() == Some(&b'-');
    if let [b'+' | b'-', after @ ..] = rest {
        rest = after;
    }
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return (false, Some(0), text);
    }
    let value = rest[..digits].iter().try_fold(0u64, |value, &digit| {
        value.checked_mul(10)?.checked_add(u64::from(digit - b'0'))
    });
    (negative, value, &rest[digits..])
}
