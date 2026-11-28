//! Config from the command line: `-c name=value`, which git hands on to
//! the programs it runs in `GIT_CONFIG_PARAMETERS`, and the
//! `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`
//! variables, as git 2.56.1 reads them (`git-config(1)` "ENVIRONMENT"; the
//! format of `GIT_CONFIG_PARAMETERS` is git's own and documented nowhere,
//! so the rules here are what git did with each form, pinned in the
//! tests).

use std::fmt;
use std::sync::Arc;

use crate::key::{KeyError, parse_key};
use crate::{Entry, Origin};

/// The variable `-c` adds to.
pub const GIT_CONFIG_PARAMETERS: &str = "GIT_CONFIG_PARAMETERS";
/// How many `GIT_CONFIG_KEY_<n>`/`GIT_CONFIG_VALUE_<n>` pairs there are.
pub const GIT_CONFIG_COUNT: &str = "GIT_CONFIG_COUNT";

/// The most `GIT_CONFIG_COUNT` may say: git counts in a C `int`.
pub const COUNT_MAX: u64 = i32::MAX as u64;

/// Why git cannot read the command line's config. `Display` is git's
/// message, which it prints after `error: ` before dying with `unable to
/// parse command-line config`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CommandLineError {
    /// A key git refuses.
    #[error(transparent)]
    Key(#[from] KeyError),
    /// An item of `GIT_CONFIG_PARAMETERS` in the old form (`'name=value'`
    /// as one quoted word) with nothing before its `=`.
    #[error("bogus config parameter: {}", Lossy(.0))]
    BogusParameter(Vec<u8>),
    /// `GIT_CONFIG_PARAMETERS` is not a list of quoted items.
    #[error("bogus format in GIT_CONFIG_PARAMETERS")]
    BogusFormat,
    /// `GIT_CONFIG_COUNT` is not a number.
    #[error("bogus count in GIT_CONFIG_COUNT")]
    BogusCount,
    /// `GIT_CONFIG_COUNT` is above [`COUNT_MAX`] (or negative, which git
    /// reads as a number just as far above it).
    #[error("too many entries in GIT_CONFIG_COUNT")]
    TooMany,
    #[error("missing config key GIT_CONFIG_KEY_{0}")]
    MissingKey(u64),
    #[error("missing config value GIT_CONFIG_VALUE_{0}")]
    MissingValue(u64),
}

/// `GIT_CONFIG_PARAMETERS` once `-c <arg>` is added to `parameters` (its
/// value before, if it is set), as git builds it for the programs it runs:
/// `'name'='value'`, or `'name'=` for an `arg` with no `=`, quoted as a
/// shell would read it, after what was there and a space. Nothing is
/// checked here: git refuses a bad name only when it reads the config.
pub fn push_parameter(parameters: Option<&[u8]>, arg: &[u8]) -> Vec<u8> {
    let mut out = parameters.unwrap_or_default().to_vec();
    if !out.is_empty() {
        out.push(b' ');
    }
    let (name, value) = match arg.iter().position(|&b| b == b'=') {
        Some(eq) => (&arg[..eq], Some(&arg[eq + 1..])),
        None => (arg, None),
    };
    sq_quote(&mut out, name);
    out.push(b'=');
    if let Some(value) = value {
        sq_quote(&mut out, value);
    }
    out
}

/// `s` in single quotes for a POSIX shell, a `'` or `!` in it written
/// outside them as `\'` or `\!`, as git quotes.
pub fn sq_quote(out: &mut Vec<u8>, s: &[u8]) {
    out.push(b'\'');
    for &b in s {
        if matches!(b, b'\'' | b'!') {
            out.extend_from_slice(&[b'\'', b'\\', b, b'\'']);
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
}

/// The command line's config entries, in the order git reads them: the
/// `GIT_CONFIG_COUNT` pairs (`count` is the variable's value, `var` looks
/// up the others), then `GIT_CONFIG_PARAMETERS` (`parameters`). git reads
/// all of it before it uses any of it, so a bad item anywhere is the
/// error, whatever comes before it.
pub fn command_line(
    count: Option<&[u8]>,
    var: impl Fn(&str) -> Option<Vec<u8>>,
    parameters: Option<&[u8]>,
) -> Result<Vec<Entry>, CommandLineError> {
    let origin = Arc::new(Origin::CommandLine(None));
    let mut entries = Vec::new();
    for i in 0..parse_count(count.unwrap_or_default())? {
        let key = var(&format!("GIT_CONFIG_KEY_{i}")).ok_or(CommandLineError::MissingKey(i))?;
        let value =
            var(&format!("GIT_CONFIG_VALUE_{i}")).ok_or(CommandLineError::MissingValue(i))?;
        entries.push(Entry::command_line(
            parse_key(&key)?,
            Some(value),
            Arc::clone(&origin),
        ));
    }
    parse_parameters(parameters.unwrap_or_default(), |item| {
        let (name, value) = match item {
            Item::Pair(key, value) => (parse_key(&key)?, value),
            Item::Joined(word) => {
                let (key, value) = match word.iter().position(|&b| b == b'=') {
                    Some(eq) => (&word[..eq], Some(word[eq + 1..].to_vec())),
                    None => (&word[..], None),
                };
                if key.is_empty() {
                    return Err(CommandLineError::BogusParameter(word));
                }
                (parse_key(key)?, value)
            }
        };
        entries.push(Entry::command_line(name, value, Arc::clone(&origin)));
        Ok(())
    })?;
    Ok(entries)
}

/// `GIT_CONFIG_COUNT` as git reads it, as C's `strtoul` in base 10 reads
/// it: optional leading whitespace and sign, then decimal digits and
/// nothing else, a `-` counting down from the largest `unsigned long`,
/// and a number too big for one (negative or not) the largest. An empty
/// value is no entries.
fn parse_count(value: &[u8]) -> Result<u64, CommandLineError> {
    if value.is_empty() {
        return Ok(0);
    }
    let start = value.iter().take_while(|&&b| is_space(b)).count();
    let (negative, digits) = match &value[start..] {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        rest => (false, rest),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(CommandLineError::BogusCount);
    }
    // strtoul gives its largest number for one that does not fit, sign or
    // not, which is too many either way. Its `unsigned long` is 32 bits on
    // Windows (LLP64), where a `-` counts down from 2^32.
    let Some(n) = digits
        .iter()
        .try_fold(0u64, |n, &d| {
            n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
        })
        .filter(|&n| !cfg!(windows) || u32::try_from(n).is_ok())
    else {
        return Err(CommandLineError::TooMany);
    };
    let n = match (negative, u32::try_from(n)) {
        (true, Ok(n32)) if cfg!(windows) => u64::from(n32.wrapping_neg()),
        (true, _) => n.wrapping_neg(),
        (false, _) => n,
    };
    if n > COUNT_MAX {
        return Err(CommandLineError::TooMany);
    }
    Ok(n)
}

/// What C's `isspace` takes for whitespace, as `strtoul` skips it.
const fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// What git's own `isspace` takes for whitespace between the items of
/// `GIT_CONFIG_PARAMETERS`: not C's, but only a space, tab, newline or
/// carriage return (`'a.b'='x'` and a form feed is `bogus format`).
const fn is_item_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// One item of `GIT_CONFIG_PARAMETERS`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    /// `'name'='value'`, or `'name'=` with no value.
    Pair(Vec<u8>, Option<Vec<u8>>),
    /// One quoted word, `'name=value'` or `'name'`: the form older gits
    /// wrote.
    Joined(Vec<u8>),
}

/// The items of `GIT_CONFIG_PARAMETERS`, each handed to `each` as it is
/// read: quoted words, the first at the very start, each a word alone or
/// two joined by `=`, with whitespace between them and after the last. An
/// item is taken once what follows it is known to be whitespace or the
/// end, so an item `each` refuses comes before a bad one after it, as git
/// reads them.
fn parse_parameters(
    value: &[u8],
    mut each: impl FnMut(Item) -> Result<(), CommandLineError>,
) -> Result<(), CommandLineError> {
    let mut i = 0;
    if value.is_empty() {
        return Ok(());
    }
    loop {
        let (word, next) = dequote(value, i)?;
        i = next;
        let item = if value.get(i) == Some(&b'=') {
            i += 1;
            match value.get(i) {
                Some(b'\'') => {
                    let (val, next) = dequote(value, i)?;
                    i = next;
                    Item::Pair(word, Some(val))
                }
                Some(&b) if !is_item_space(b) => return Err(CommandLineError::BogusFormat),
                _ => Item::Pair(word, None),
            }
        } else {
            Item::Joined(word)
        };
        match value.get(i) {
            None => return each(item),
            Some(&b) if is_item_space(b) => {
                each(item)?;
                i += value[i..].iter().take_while(|&&b| is_item_space(b)).count();
                if i == value.len() {
                    return Ok(());
                }
            }
            Some(_) => return Err(CommandLineError::BogusFormat),
        }
    }
}

/// The quoted word starting at `value[i]`, which must be a `'`, and where
/// it ends: quoted pieces joined by `\'` or `\!` between them, as
/// [`sq_quote`] writes them.
fn dequote(value: &[u8], mut i: usize) -> Result<(Vec<u8>, usize), CommandLineError> {
    if value.get(i) != Some(&b'\'') {
        return Err(CommandLineError::BogusFormat);
    }
    i += 1;
    let mut word = Vec::new();
    loop {
        let close = value[i..]
            .iter()
            .position(|&b| b == b'\'')
            .ok_or(CommandLineError::BogusFormat)?;
        word.extend_from_slice(&value[i..i + close]);
        i += close + 1;
        match &value[i..] {
            [b'\\', c @ (b'\'' | b'!'), b'\'', ..] => {
                word.push(*c);
                i += 3;
            }
            [b'\\', ..] => return Err(CommandLineError::BogusFormat),
            _ => return Ok((word, i)),
        }
    }
}

/// Bytes in a message, as UTF-8 where they are.
struct Lossy<'a>(&'a [u8]);

impl fmt::Display for Lossy<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.0))
    }
}

#[cfg(test)]
mod tests;
