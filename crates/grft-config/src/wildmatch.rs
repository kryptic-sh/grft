//! Glob patterns as git matches them against paths in the conditions of
//! `includeIf` (`gitdir`, `worktree`, `onbranch`, `hasconfig`), written from
//! `gitignore(5)` ("PATTERN FORMAT") and `glob(7)`, with each rule the
//! documents leave open pinned against git 2.56.1 in the tests.
//!
//! In a path, `*` matches any run of characters but `/`, `?` any one
//! character but `/`, and `[...]` one character of a set (never `/`). `**`
//! as a whole component matches across components: `**/` at the start or
//! after a `/` matches no components or any number of them, and `**` at the
//! end after a `/` (or as the whole pattern) matches everything that
//! follows; before an escaped `\/` it matches any run across components, the
//! `/` still to follow; other runs of `*` are a single `*`. A backslash
//! takes the next character literally, and then, folding case, only the text
//! is folded. In a set, `[:` starts a class only when the first `]` after it
//! closes `:]` round a name; otherwise the `[` is a character of the set. A
//! pattern that is not well formed (a `[` with no `]`, a backslash at the
//! end, an unknown `[:class:]`) matches nothing.

/// How a pattern is matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    /// ASCII letters match in either case.
    pub casefold: bool,
    /// Pathname matching (`WM_PATHNAME`): `*`, `?`, and `[...]` do not match `/`,
    /// and `**/` / `**` match across path components. Defaults to `true`.
    pub pathname: bool,
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            casefold: false,
            pathname: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// One character.
    One(One),
    /// `*`: any run without `/`.
    Star,
    /// `**/` where it is a whole component: no components, or any run
    /// ending in `/`.
    AnyDirs,
    /// `**` as the last component: anything at all (and before `\/`, any
    /// run, `/` included).
    Rest,
}

/// A token matching one character.
#[derive(Debug, Clone, PartialEq, Eq)]
enum One {
    Byte(u8),
    /// A character after a backslash: never folded.
    Escaped(u8),
    /// `?`.
    Any,
    /// `[...]`.
    Set {
        negated: bool,
        items: Vec<Item>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Byte(u8),
    Range(u8, u8),
    Class(Class),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Alnum,
    Alpha,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    Xdigit,
}

impl Class {
    fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"alnum" => Self::Alnum,
            b"alpha" => Self::Alpha,
            b"blank" => Self::Blank,
            b"cntrl" => Self::Cntrl,
            b"digit" => Self::Digit,
            b"graph" => Self::Graph,
            b"lower" => Self::Lower,
            b"print" => Self::Print,
            b"punct" => Self::Punct,
            b"space" => Self::Space,
            b"upper" => Self::Upper,
            b"xdigit" => Self::Xdigit,
            _ => return None,
        })
    }

    /// The C locale's classes.
    const fn has(self, c: u8) -> bool {
        match self {
            Self::Alnum => c.is_ascii_alphanumeric(),
            Self::Alpha => c.is_ascii_alphabetic(),
            Self::Blank => c == b' ' || c == b'\t',
            Self::Cntrl => c.is_ascii_control(),
            Self::Digit => c.is_ascii_digit(),
            Self::Graph => c.is_ascii_graphic(),
            Self::Lower => c.is_ascii_lowercase(),
            Self::Print => c.is_ascii_graphic() || c == b' ',
            Self::Punct => c.is_ascii_punctuation(),
            Self::Space => matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'),
            Self::Upper => c.is_ascii_uppercase(),
            Self::Xdigit => c.is_ascii_hexdigit(),
        }
    }
}

/// The pattern's tokens, or `None` when it is not well formed.
fn tokens(pattern: &[u8], pathname: bool) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < pattern.len() {
        match pattern[i] {
            b'\\' => {
                out.push(Token::One(One::Escaped(*pattern.get(i + 1)?)));
                i += 2;
            }
            b'?' => {
                out.push(Token::One(One::Any));
                i += 1;
            }
            b'*' => {
                let run = pattern[i..].iter().take_while(|&&c| c == b'*').count();
                let starts_component = i == 0 || pattern[i - 1] == b'/';
                let after = pattern.get(i + run);
                let escaped_slash = pattern[i + run..].starts_with(b"\\/");
                if pathname && run >= 2 && starts_component && after == Some(&b'/') {
                    out.push(Token::AnyDirs);
                    i += run + 1;
                } else if pathname && run >= 2 && starts_component && escaped_slash {
                    // Before an escaped `/`, `**` runs across components,
                    // but the `/` must follow: `x/**\/y` takes `x/a/y`, not
                    // `x/y`.
                    out.push(Token::Rest);
                    i += run;
                } else if pathname && run >= 2 && starts_component && after.is_none() {
                    out.push(Token::Rest);
                    i += run;
                } else {
                    out.push(Token::Star);
                    i += run;
                }
            }
            b'[' => {
                let (set, next) = set(pattern, i + 1)?;
                out.push(Token::One(set));
                i = next;
            }
            c => {
                out.push(Token::One(One::Byte(c)));
                i += 1;
            }
        }
    }
    Some(out)
}

/// The set whose `[` is just before `i`, and where the pattern goes on.
fn set(pattern: &[u8], mut i: usize) -> Option<(One, usize)> {
    let negated = matches!(pattern.get(i), Some(b'!' | b'^'));
    if negated {
        i += 1;
    }
    let mut items = Vec::new();
    let mut first = true;
    loop {
        let c = *pattern.get(i)?;
        if c == b']' && !first {
            return Some((One::Set { negated, items }, i + 1));
        }
        first = false;
        if c == b'[' && pattern.get(i + 1) == Some(&b':') {
            // A class when the first `]` after the `[:` ends a `:]` with a
            // name before it; an unknown name spoils the pattern.
            let name_start = i + 2;
            let close = pattern[name_start..]
                .iter()
                .position(|&b| b == b']')
                .map(|e| name_start + e);
            if let Some(close) = close.filter(|&e| e > name_start && pattern[e - 1] == b':') {
                items.push(Item::Class(Class::named(&pattern[name_start..close - 1])?));
                i = close + 1;
                continue;
            }
        }
        let (low, next) = if c == b'\\' {
            (*pattern.get(i + 1)?, i + 2)
        } else {
            (c, i + 1)
        };
        i = next;
        if pattern.get(i) == Some(&b'-') && pattern.get(i + 1).is_some_and(|&c| c != b']') {
            let (high, next) = match pattern[i + 1] {
                b'\\' => (*pattern.get(i + 2)?, i + 3),
                c => (c, i + 2),
            };
            items.push(Item::Range(low, high));
            i = next;
        } else {
            items.push(Item::Byte(low));
        }
    }
}

/// Whether `pattern` matches all of `text`, as git matches a path.
pub fn wildmatch(pattern: &[u8], text: &[u8], flags: Flags) -> bool {
    let Some(tokens) = tokens(pattern, flags.pathname) else {
        return false;
    };
    // matched[t] after token k: whether the tokens so far match text[..t].
    // One row at a time, so the work is the pattern's length times the
    // text's, whatever the pattern.
    let n = text.len();
    let mut row = vec![false; n + 1];
    let mut next = vec![false; n + 1];
    row[0] = true;
    for token in &tokens {
        next.fill(false);
        match token {
            Token::Star => {
                for t in 0..=n {
                    // Through the run of matching characters (`!`=`/` when pathname).
                    if row[t] || (t > 0 && next[t - 1] && (!flags.pathname || text[t - 1] != b'/'))
                    {
                        next[t] = true;
                    }
                }
            }
            Token::Rest => {
                if let Some(first) = row.iter().position(|&m| m) {
                    next[first..].fill(true);
                }
            }
            Token::AnyDirs => {
                // No components, or from a match up to and including any
                // later `/`.
                let mut reached = false;
                for t in 0..=n {
                    if row[t] {
                        next[t] = true;
                        reached = true;
                    }
                    if reached && t > 0 && text[t - 1] == b'/' {
                        next[t] = true;
                    }
                }
            }
            Token::One(one) => {
                for t in 0..n {
                    if row[t] && single(one, text[t], flags) {
                        next[t + 1] = true;
                    }
                }
            }
        }
        std::mem::swap(&mut row, &mut next);
    }
    row[n]
}

/// Whether the one-character token `token` matches `c`.
fn single(token: &One, c: u8, flags: Flags) -> bool {
    let fold = |b: u8| {
        if flags.casefold {
            b.to_ascii_lowercase()
        } else {
            b
        }
    };
    match token {
        One::Byte(b) => fold(*b) == fold(c),
        One::Escaped(b) => *b == fold(c),
        One::Any => !flags.pathname || c != b'/',
        One::Set { negated, items } => {
            if flags.pathname && c == b'/' {
                return false;
            }
            // Folding, git lowers the text's character and compares it with
            // the set as written: a range also takes it when its upper case
            // is in the range, and `[:upper:]` any lower-case letter, but a
            // single character in the set is not folded (`[!A]` takes `A`).
            let c = fold(c);
            let in_range = |low: u8, high: u8, c: u8| low <= c && c <= high;
            let found = items.iter().any(|item| match *item {
                Item::Byte(b) => b == c,
                // A range's first character counts on its own, so a range
                // backwards (`[c-a]`) takes just that one, as in git.
                Item::Range(low, high) => {
                    c == low
                        || in_range(low, high, c)
                        || (flags.casefold
                            && c.is_ascii_lowercase()
                            && in_range(low, high, c.to_ascii_uppercase()))
                }
                Item::Class(Class::Upper) if flags.casefold => c.is_ascii_alphabetic(),
                Item::Class(class) => class.has(c),
            });
            found != *negated
        }
    }
}

#[cfg(test)]
mod tests;
