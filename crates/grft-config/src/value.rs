//! git's boolean and integer values.

use std::fmt;

use crate::Origin;

/// A value that is not of the type asked for, with git's message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ValueError {
    /// Not a boolean. `name` is the entry's name as git stores it.
    #[error("bad boolean config value '{}' for '{}'", Lossy(value), Lossy(name))]
    Bool { name: Vec<u8>, value: Vec<u8> },
    /// Not an integer of the size asked for. `value` is empty for a
    /// variable with no `=`, as git prints it.
    #[error(
        "bad numeric config value '{}' for '{}'{}: {reason}",
        Lossy(value),
        Lossy(name),
        origin.phrase()
    )]
    Number {
        name: Vec<u8>,
        value: Vec<u8>,
        origin: Origin,
        reason: NumberReason,
    },
}

/// Why a value is not a number, as git words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NumberReason {
    /// A number too big or too small for the size asked for, its unit
    /// included.
    #[error("out of range")]
    OutOfRange,
    /// Not a number, or a number followed by anything but `k`, `m` or `g`.
    #[error("invalid unit")]
    InvalidUnit,
}

/// Bytes in a message, as UTF-8 where they are.
struct Lossy<'a>(&'a [u8]);

impl fmt::Display for Lossy<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.0))
    }
}

/// A boolean as git reads one: no `=` is true, an empty value false, then
/// `true`/`yes`/`on` and `false`/`no`/`off` in any case, then any integer
/// that fits an `i32`, true when it is not zero. `None` when it is none of
/// these.
pub fn parse_bool(value: Option<&[u8]>) -> Option<bool> {
    let Some(value) = value else {
        return Some(true);
    };
    if value.is_empty() {
        return Some(false);
    }
    let is = |words: [&[u8]; 3]| words.iter().any(|w| w.eq_ignore_ascii_case(value));
    if is([b"true", b"yes", b"on"]) {
        Some(true)
    } else if is([b"false", b"no", b"off"]) {
        Some(false)
    } else {
        let n = parse_int(value).ok()?;
        i32::try_from(n).ok().map(|n| n != 0)
    }
}

/// An integer as git reads one into an `i64`; a caller wanting a smaller
/// type narrows it, a value that does not fit being out of range there too.
///
/// The number is read as C's `strtoimax` reads it in base 0, as git does:
/// leading whitespace, a sign, then `0x` for hex, a leading `0` for octal,
/// or decimal. It may be followed by one of the units `k`, `m` and `g` in
/// either case (powers of 1024), and by nothing else.
pub fn parse_int(value: &[u8]) -> Result<i64, NumberReason> {
    let mut i = value
        .iter()
        .take_while(|&&c| matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
        .count();
    let negative = match value.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let rest = &value[i..];
    // strtoimax reads `0x` with no hex digit after it as 0 followed by
    // `x`, which is no unit, so it fails here as having no digits.
    let (radix, digits) = match rest {
        [b'0', b'x' | b'X', ..] => (16, &rest[2..]),
        [b'0', ..] => (8, rest),
        _ => (10, rest),
    };
    let len = digits
        .iter()
        .take_while(|&&c| char::from(c).is_digit(radix))
        .count();
    if len == 0 {
        return Err(NumberReason::InvalidUnit);
    }
    // strtoimax reads every digit, and a number that does not fit is out
    // of range before its unit is looked at.
    let magnitude = digits[..len]
        .iter()
        .try_fold(0u64, |n, &c| {
            n.checked_mul(u64::from(radix))?
                .checked_add(u64::from(char::from(c).to_digit(radix)?))
        })
        .ok_or(NumberReason::OutOfRange)?;
    let n = if negative {
        0i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    }
    .ok_or(NumberReason::OutOfRange)?;
    let factor: i64 = match &digits[len..] {
        [] => 1,
        [k] if k.eq_ignore_ascii_case(&b'k') => 1 << 10,
        [m] if m.eq_ignore_ascii_case(&b'm') => 1 << 20,
        [g] if g.eq_ignore_ascii_case(&b'g') => 1 << 30,
        _ => return Err(NumberReason::InvalidUnit),
    };
    n.checked_mul(factor).ok_or(NumberReason::OutOfRange)
}
