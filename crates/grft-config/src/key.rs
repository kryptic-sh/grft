//! Config keys as git takes them from a caller: `section.key` or
//! `section.subsection.key`, checked and put in the form entries' names
//! are stored in.

use std::fmt;

/// Why git refuses a key. `Display` is git's message, which it prints
/// after `error: `.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    #[error("empty config key")]
    Empty,
    /// No dot, or the only dots at the very start.
    #[error("key does not contain a section: {}", Lossy(.0))]
    NoSection(Vec<u8>),
    /// Nothing after the last dot.
    #[error("key does not contain variable name: {}", Lossy(.0))]
    NoName(Vec<u8>),
    /// A section or variable name with a character git does not take.
    #[error("invalid key: {}", Lossy(.0))]
    Invalid(Vec<u8>),
    /// A newline in the subsection.
    #[error("invalid key (newline): {}", Lossy(.0))]
    Newline(Vec<u8>),
}

/// `key` as entries' names are stored: the section (before the first dot)
/// and the variable name (after the last) lowercased, the subsection
/// between them kept as it is. git 2.56.1 refuses a key with no section
/// (`a`, `.a`, but not `..a`, whose section and subsection are empty), no
/// variable name (`a.`), a section of anything but letters, digits and
/// `-`, a variable name not starting with a letter or holding anything but
/// those, or a newline in the subsection (`git -c '<key>=x' config
/// --list`).
pub fn parse_key(key: &[u8]) -> Result<Vec<u8>, KeyError> {
    if key.is_empty() {
        return Err(KeyError::Empty);
    }
    let last_dot = match key.iter().rposition(|&b| b == b'.') {
        Some(dot) if dot > 0 => dot,
        _ => return Err(KeyError::NoSection(key.to_vec())),
    };
    if last_dot + 1 == key.len() {
        return Err(KeyError::NoName(key.to_vec()));
    }
    let first_dot = key.iter().position(|&b| b == b'.').unwrap_or(last_dot);
    let (section, name) = (&key[..first_dot], &key[last_dot + 1..]);
    let subsection = &key[first_dot..=last_dot];
    let name_char = |c: &u8| c.is_ascii_alphanumeric() || *c == b'-';
    if !section.iter().all(name_char) {
        return Err(KeyError::Invalid(key.to_vec()));
    }
    if subsection.contains(&b'\n') {
        return Err(KeyError::Newline(key.to_vec()));
    }
    if !name.first().is_some_and(u8::is_ascii_alphabetic) || !name.iter().all(name_char) {
        return Err(KeyError::Invalid(key.to_vec()));
    }
    let mut out = section.to_ascii_lowercase();
    out.extend_from_slice(subsection);
    out.extend(name.iter().map(u8::to_ascii_lowercase));
    Ok(out)
}

/// Bytes in a message, as UTF-8 where they are.
struct Lossy<'a>(&'a [u8]);

impl fmt::Display for Lossy<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `git -c '<key>=x' config --list` printed for each key with git
    /// 2.56.1: the name it lists, or its `error:` line.
    /// A key, and the name git lists for it or its message.
    type Case = (&'static [u8], Result<&'static [u8], &'static str>);

    #[test]
    fn keys_as_git_takes_them() {
        let cases: &[Case] = &[
            (b"a.b", Ok(b"a.b")),
            (b"A.B.C", Ok(b"a.B.c")),
            (b"a.b.c.D", Ok(b"a.b.c.d")),
            (b"a..b", Ok(b"a..b")),
            (b"..K", Ok(b"..k")),
            (b"a.b-1", Ok(b"a.b-1")),
            (b"a.'b'.c", Ok(b"a.'b'.c")),
            (b"a.b c.d", Ok(b"a.b c.d")),
            (b"", Err("empty config key")),
            (b".a", Err("key does not contain a section: .a")),
            (b"a", Err("key does not contain a section: a")),
            (b"a.", Err("key does not contain variable name: a.")),
            (b"a.b c", Err("invalid key: a.b c")),
            (b"a b.c", Err("invalid key: a b.c")),
            (b"a_b.c", Err("invalid key: a_b.c")),
            (b"a.b_c", Err("invalid key: a.b_c")),
            (b"a.1b", Err("invalid key: a.1b")),
            (b"a.b\nc.d", Err("invalid key (newline): a.b\nc.d")),
            (b"a.b.c\nd", Err("invalid key: a.b.c\nd")),
            (b"a.b=c", Err("invalid key: a.b=c")),
            (b"a.b'", Err("invalid key: a.b'")),
        ];
        for &(key, want) in cases {
            let got = parse_key(key);
            match want {
                Ok(name) => assert_eq!(got.as_deref(), Ok(name), "{key:?}"),
                Err(message) => assert_eq!(got.unwrap_err().to_string(), message, "{key:?}"),
            }
        }
    }
}
