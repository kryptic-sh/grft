//! The placeholders git expands and grft does not: where each ends, so that
//! it is refused exactly when git would take it for one.

use super::parse::options;

/// The largest width or indent git takes in `%<(...)` and `%w(...)`.
const FORMAT_WIDTH_MAX: u32 = 16_384;

/// The length of the refused placeholder at the start of `body` (after its
/// `%` and magic), or `None` when there is none.
pub(super) fn refused_len(body: &[u8], columns: i32) -> Option<usize> {
    match body {
        // Mailmap names, notes, reflog and signature fields.
        [b'a' | b'c', b'N' | b'E' | b'L', ..]
        | [b'g', b'D' | b'd' | b'n' | b'N' | b'e' | b'E' | b's', ..]
        | [b'G', b'G' | b'?' | b'S' | b'K' | b'F' | b'P' | b'T', ..] => Some(2),
        [b'N', ..] => Some(1),
        [b'w', b'(', args @ ..] => wrap_len(args).map(|len| len + 2),
        [b'<' | b'>', ..] => padding_len(body, columns),
        [b'(', ..] => trailers_len(body).or_else(|| describe_len(body)),
        _ => None,
    }
}

/// A padding whose width git takes and whose truncation it does not: git
/// prints it as typed, yet pads what the next `%` expands to. Returns the
/// bytes to name it by.
pub(super) fn dangling_padding_len(body: &[u8], columns: i32) -> Option<usize> {
    if !matches!(body.first(), Some(b'<' | b'>')) || padding_len(body, columns).is_some() {
        return None;
    }
    let tail = padding_width(body, columns)?.strip_prefix(b",")?;
    let named = tail.iter().position(|&b| b == b')').map_or(0, |at| at + 1);
    Some(body.len() - tail.len() + named)
}

/// An integer at the start of `text` as C's `strtol` reads one, and the rest.
/// A value beyond 64 bits stays at the limit.
fn leading_integer(text: &[u8]) -> Option<(i64, &[u8])> {
    let mut rest = text;
    while let [b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r', after @ ..] = rest {
        rest = after;
    }
    let negative = rest.first() == Some(&b'-');
    if let [b'+' | b'-', after @ ..] = rest {
        rest = after;
    }
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let mut value: i64 = 0;
    for &digit in &rest[..digits] {
        let digit = i64::from(digit - b'0');
        value = value.saturating_mul(10);
        value = if negative {
            value.saturating_sub(digit)
        } else {
            value.saturating_add(digit)
        };
    }
    Some((value, &rest[digits..]))
}

/// The `(<n>` of `%<(<n>[,<trunc>])`, `%<|(<m>...)` and the `>`, `>>` and
/// `><` forms: what follows the number's `,` or `)`, when git takes the
/// number.
fn padding_width(body: &[u8], columns: i32) -> Option<&[u8]> {
    let head = if matches!(body, [b'>', b'>' | b'<', ..]) {
        2
    } else {
        1
    };
    let mut rest = body.get(head..)?;
    let to_column = rest.first() == Some(&b'|');
    if to_column {
        rest = &rest[1..];
    }
    let rest = rest.strip_prefix(b"(")?;
    // git keeps the low 32 bits, and ignores what follows the number.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "git truncates the same way"
    )]
    let (width, after) = leading_integer(rest).map(|(value, after)| (value as i32, after))?;
    let fits = match width {
        0 => false,
        n if n < 0 => to_column && n.checked_add(columns).is_some_and(|c| c >= 0),
        n => n.unsigned_abs() <= FORMAT_WIDTH_MAX,
    };
    if !fits {
        return None;
    }
    // Only a width git takes is worth searching for its end.
    let end = after.iter().position(|&b| matches!(b, b',' | b')'))?;
    Some(&after[end..])
}

fn padding_len(body: &[u8], columns: i32) -> Option<usize> {
    let mut tail = padding_width(body, columns)?;
    if let Some(mode) = tail.strip_prefix(b",") {
        tail = [&b"trunc"[..], b"ltrunc", b"mtrunc"]
            .into_iter()
            .find_map(|name| mode.strip_prefix(name))?;
    }
    let tail = tail.strip_prefix(b")")?;
    Some(body.len() - tail.len())
}

/// The length of `%w(`'s arguments and `)`: up to three widths, each of
/// which may be empty.
fn wrap_len(args: &[u8]) -> Option<usize> {
    let mut rest = args;
    for index in 0..3 {
        if !matches!(rest.first(), Some(b',' | b')')) {
            let (value, after) = leading_integer(rest)?;
            u32::try_from(value)
                .ok()
                .filter(|&value| value <= FORMAT_WIDTH_MAX)?;
            rest = after;
        }
        match rest.split_first()? {
            (b')', after) => return Some(args.len() - after.len()),
            (b',', after) if index < 2 => rest = after,
            _ => return None,
        }
    }
    None
}

fn trailers_len(body: &[u8]) -> Option<usize> {
    options(body, b"(trailers", |name, value| match name {
        b"key" => value.is_some(),
        b"separator" | b"key_value_separator" => true,
        b"only" | b"unfold" | b"keyonly" | b"valueonly" => value.is_none_or(is_bool),
        _ => false,
    })
}

/// A value `git config --type=bool` takes.
fn is_bool(value: &[u8]) -> bool {
    if [&b""[..], b"true", b"yes", b"on", b"false", b"no", b"off"]
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
    {
        return true;
    }
    let (value, unit) = match value.split_last() {
        Some((b'k' | b'K', rest)) => (rest, 1 << 10),
        Some((b'm' | b'M', rest)) => (rest, 1 << 20),
        Some((b'g' | b'G', rest)) => (rest, 1 << 30),
        _ => (value, 1),
    };
    // Base 10, 16 after `0x`, 8 after another leading zero.
    let Ok(text) = std::str::from_utf8(value) else {
        return false;
    };
    let text = text.trim_start();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (digits, radix) = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (hex, 16)
    } else if digits.len() > 1 && digits.starts_with('0') {
        (&digits[1..], 8)
    } else {
        (digits, 10)
    };
    !digits.starts_with(['+', '-'])
        && i64::from_str_radix(digits, radix).is_ok_and(|n| {
            n.checked_mul(unit)
                .is_some_and(|n| n <= i64::from(i32::MAX))
        })
}

fn describe_len(body: &[u8]) -> Option<usize> {
    options(body, b"(describe", |name, value| match name {
        // git takes any value here.
        b"tags" => true,
        b"abbrev" => value
            .and_then(leading_integer)
            .is_some_and(|(_, rest)| rest.is_empty()),
        b"match" | b"exclude" => value.is_some_and(|v| !v.is_empty()),
        _ => false,
    })
}
