//! git's boolean and integer values.

use crate::{
    Lossy,
    Origin,
};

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

/// A boolean as git reads one: no `=` is true, an empty value false, then
/// `true`/`yes`/`on` and `false`/`no`/`off` in any case, then any integer
/// that fits an `i32`, true when it is not zero. `None` when it is none of
/// these.
pub fn parse_bool(value: Option<&[u8]>) -> Option<bool> {
    if let Some(b) = parse_bool_keyword(value) {
        return Some(b);
    }
    let value = value?;
    let n = parse_int(value).ok()?;
    i32::try_from(n).ok().map(|n| n != 0)
}

/// A config value parsed as either a boolean or a 32-bit integer
/// (`--type=bool-or-int`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoolOrInt {
    Bool(bool),
    Int(i32),
}

impl std::fmt::Display for BoolOrInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool(b) => f.write_str(if *b { "true" } else { "false" }),
            Self::Int(n) => write!(f, "{n}"),
        }
    }
}

/// Parse `value` as `--type=bool-or-int`: boolean keywords (or no `=`, or
/// empty) yield [`BoolOrInt::Bool`]; any other value is parsed as a 32-bit
/// integer (`i32`) yielding [`BoolOrInt::Int`].
///
/// # Errors
///
/// Returns [`NumberReason`] when the value is neither a boolean keyword nor
/// an `i32` integer with an optional `k`/`m`/`g` unit.
pub fn parse_bool_or_int(value: Option<&[u8]>) -> Result<BoolOrInt, NumberReason> {
    if let Some(b) = parse_bool_keyword(value) {
        return Ok(BoolOrInt::Bool(b));
    }
    let value = value.ok_or(NumberReason::InvalidUnit)?;
    let n = parse_int(value)?;
    i32::try_from(n)
        .map(BoolOrInt::Int)
        .map_err(|_| NumberReason::OutOfRange)
}

fn parse_bool_keyword(value: Option<&[u8]>) -> Option<bool> {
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
        None
    }
}

/// Whether git's C library reads a `0b` prefix in base 0 (C23's
/// `strtoimax`). glibc has since 2.38, and git on Linux follows it; Git for
/// Windows and macOS git refuse `0b` as grft does there, and musl's
/// reading is unverified. Whether git reads it is fixed when git is
/// compiled (it needs glibc 2.38's `strtoimax`), not by the glibc it runs
/// on: a Linux git built against an older glibc (Debian 12, Ubuntu 22.04,
/// RHEL 9) does not, but grft on linux-gnu always does. The corpus case
/// `binary_integers_as_the_c_library_reads_them` verifies Linux, Windows
/// and macOS in the oracle runs.
const READS_BINARY: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

/// The radix `rest` is written in, base 0 as C's `strtoimax` reads it, and
/// the digits after any prefix. A prefix with no digit after it reads as
/// the 0 before it followed by a letter, which is no unit, so the caller
/// fails it as having no digits.
fn split_radix(rest: &[u8]) -> (u32, &[u8]) {
    match rest {
        [b'0', b'x' | b'X', ..] => (16, &rest[2..]),
        [b'0', b'b' | b'B', ..] if READS_BINARY => (2, &rest[2..]),
        [b'0', ..] => (8, rest),
        _ => (10, rest),
    }
}

/// `value` without leading whitespace, as `strtoimax` skips it.
fn skip_blanks(value: &[u8]) -> &[u8] {
    let blanks = value
        .iter()
        .take_while(|&&c| matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
        .count();
    &value[blanks..]
}

/// The unit factor after a number's digits: none, or `k`, `m` or `g` in
/// either case (powers of 1024), and nothing else.
fn unit_factor(unit: &[u8]) -> Result<u32, NumberReason> {
    match unit {
        [] => Ok(1),
        [k] if k.eq_ignore_ascii_case(&b'k') => Ok(1 << 10),
        [m] if m.eq_ignore_ascii_case(&b'm') => Ok(1 << 20),
        [g] if g.eq_ignore_ascii_case(&b'g') => Ok(1 << 30),
        _ => Err(NumberReason::InvalidUnit),
    }
}

/// The unsigned magnitude of the number at the start of `rest`, and what
/// follows its digits. strtoimax reads every digit, so a number that does
/// not fit 64 bits is out of range here, before its unit is looked at; the
/// caller checks its own range, then the unit, in that order.
fn magnitude_and_unit(rest: &[u8]) -> Result<(u64, &[u8]), NumberReason> {
    let (radix, digits) = split_radix(rest);
    let len = digits
        .iter()
        .take_while(|&&c| char::from(c).is_digit(radix))
        .count();
    if len == 0 {
        return Err(NumberReason::InvalidUnit);
    }
    let magnitude = digits[..len]
        .iter()
        .try_fold(0u64, |n, &c| {
            n.checked_mul(u64::from(radix))?
                .checked_add(u64::from(char::from(c).to_digit(radix)?))
        })
        .ok_or(NumberReason::OutOfRange)?;
    Ok((magnitude, &digits[len..]))
}

/// An integer as git reads one into an `i64`; a caller wanting a smaller
/// type narrows it, a value that does not fit being out of range there too.
///
/// The number is read as C's `strtoimax` reads it in base 0, as git does:
/// leading whitespace, a sign, then `0x` for hex, `0b` for binary (only
/// where git's C library reads it, see `READS_BINARY`), a leading `0` for
/// octal, or decimal. It may be followed by one of the units `k`, `m` and
/// `g` in either case (powers of 1024), and by nothing else. A number that
/// does not fit an `i64` is out of range even when its unit is bad.
pub fn parse_int(value: &[u8]) -> Result<i64, NumberReason> {
    let rest = skip_blanks(value);
    let (negative, rest) = match rest.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, rest),
    };
    let (magnitude, unit) = magnitude_and_unit(rest)?;
    let n = if negative {
        0i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    }
    .ok_or(NumberReason::OutOfRange)?;
    let factor = i64::from(unit_factor(unit)?);
    n.checked_mul(factor).ok_or(NumberReason::OutOfRange)
}

/// An unsigned number as git reads one into a `u64` (`strtoumax`): as
/// [`Entry::int64`](crate::Entry::int64) reads a signed one, but git refuses
/// a `-` anywhere in the value (as an invalid unit, whatever else is wrong
/// with it) and the range is 64 bits. A caller reading an `unsigned long`
/// narrows it.
pub fn parse_uint(value: &[u8]) -> Result<u64, NumberReason> {
    if value.contains(&b'-') {
        return Err(NumberReason::InvalidUnit);
    }
    let rest = skip_blanks(value);
    let rest = rest.strip_prefix(b"+").unwrap_or(rest);
    let (magnitude, unit) = magnitude_and_unit(rest)?;
    magnitude
        .checked_mul(u64::from(unit_factor(unit)?))
        .ok_or(NumberReason::OutOfRange)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Read = Result<i64, NumberReason>;

    /// What `git config --type=int` gives for each `0b` value on a git
    /// built against glibc 2.38 or later (git 2.56.1 on Linux), and what it
    /// is on a C library without C23's binary prefix: `0` then a `b` that
    /// is no unit.
    const BINARY: &[(&[u8], Read, Read)] = &[
        (b"0b101", Ok(5), Err(NumberReason::InvalidUnit)),
        (b"0B11", Ok(3), Err(NumberReason::InvalidUnit)),
        (b"-0b11", Ok(-3), Err(NumberReason::InvalidUnit)),
        (b"0b1k", Ok(1024), Err(NumberReason::InvalidUnit)),
        (
            b"0b",
            Err(NumberReason::InvalidUnit),
            Err(NumberReason::InvalidUnit),
        ),
        (
            b"0b2",
            Err(NumberReason::InvalidUnit),
            Err(NumberReason::InvalidUnit),
        ),
        (
            b"0b12",
            Err(NumberReason::InvalidUnit),
            Err(NumberReason::InvalidUnit),
        ),
    ];

    #[test]
    fn binary_prefix_is_read_where_the_c_library_reads_it() {
        for (value, with, without) in BINARY {
            let expected = if READS_BINARY { with } else { without };
            assert_eq!(&parse_int(value), expected, "{value:?}");
        }
    }

    #[test]
    fn binary_booleans_follow_the_integer() {
        let expected = if READS_BINARY { Some(true) } else { None };
        assert_eq!(parse_bool(Some(b"0b1")), expected);
    }

    #[test]
    fn unsigned_numbers_read_as_strtoumax_reads_them() {
        let cases: &[(&[u8], Result<u64, NumberReason>)] = &[
            (b"42", Ok(42)),
            (b" +0x1f", Ok(31)),
            (b"017", Ok(15)),
            (b"2m", Ok(2 << 20)),
            (b"18446744073709551615", Ok(u64::MAX)),
            (b"18446744073709551616", Err(NumberReason::OutOfRange)),
            (b"17179869184g", Err(NumberReason::OutOfRange)),
            (b"1kb", Err(NumberReason::InvalidUnit)),
            (b"0x", Err(NumberReason::InvalidUnit)),
            (b"", Err(NumberReason::InvalidUnit)),
        ];
        for (value, expected) in cases {
            assert_eq!(&parse_uint(value), expected, "{value:?}");
        }
        let binary = if READS_BINARY {
            Ok(5)
        } else {
            Err(NumberReason::InvalidUnit)
        };
        assert_eq!(parse_uint(b"0b101"), binary);
    }

    #[test]
    fn range_is_checked_before_the_unit() {
        let z63 = "0".repeat(63);
        for value in [
            "9223372036854775808x".to_string(),
            "-9223372036854775809x".to_string(),
            format!("0b1{z63}q"),
        ] {
            let expected = if value.starts_with("0b") && !READS_BINARY {
                Err(NumberReason::InvalidUnit)
            } else {
                Err(NumberReason::OutOfRange)
            };
            assert_eq!(parse_int(value.as_bytes()), expected, "{value}");
        }
    }

    #[test]
    fn binary_at_the_i64_limits() {
        let ones = "1".repeat(63);
        let z63 = "0".repeat(63);
        let cases = [
            (format!("0b{ones}"), Ok(i64::MAX)),
            (format!("0b1{z63}"), Err(NumberReason::OutOfRange)),
            (format!("-0b1{z63}"), Ok(i64::MIN)),
            ("+0b11".to_string(), Ok(3)),
            (" 0b11".to_string(), Ok(3)),
        ];
        for (value, expected) in cases {
            let expected = if READS_BINARY {
                expected
            } else {
                Err(NumberReason::InvalidUnit)
            };
            assert_eq!(parse_int(value.as_bytes()), expected, "{value}");
        }
    }

    #[test]
    fn unsigned_refuses_a_minus_anywhere() {
        for value in ["-1", "1-", "99999999999999999999-", "-18446744073709551616"] {
            assert_eq!(
                parse_uint(value.as_bytes()),
                Err(NumberReason::InvalidUnit),
                "{value}"
            );
        }
        assert_eq!(
            parse_uint(b"99999999999999999999x"),
            Err(NumberReason::OutOfRange)
        );
    }

    #[test]
    fn bool_or_int_keeps_integers_as_numbers_and_keywords_as_booleans() {
        assert_eq!(parse_bool_or_int(None), Ok(BoolOrInt::Bool(true)));
        assert_eq!(parse_bool_or_int(Some(b"")), Ok(BoolOrInt::Bool(false)));
        assert_eq!(parse_bool_or_int(Some(b"Yes")), Ok(BoolOrInt::Bool(true)));
        assert_eq!(parse_bool_or_int(Some(b"OFF")), Ok(BoolOrInt::Bool(false)));
        assert_eq!(parse_bool_or_int(Some(b"0")), Ok(BoolOrInt::Int(0)));
        assert_eq!(parse_bool_or_int(Some(b"1")), Ok(BoolOrInt::Int(1)));
        assert_eq!(parse_bool_or_int(Some(b"-42")), Ok(BoolOrInt::Int(-42)));
        assert_eq!(parse_bool_or_int(Some(b"1k")), Ok(BoolOrInt::Int(1024)));
        assert_eq!(
            parse_bool_or_int(Some(b"9223372036854775807")),
            Err(NumberReason::OutOfRange)
        );
        assert_eq!(
            parse_bool_or_int(Some(b"bad")),
            Err(NumberReason::InvalidUnit)
        );
    }
}
