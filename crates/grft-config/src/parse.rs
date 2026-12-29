//! Reading config bytes into entries, one at a time.
//!
//! The grammar is `git-config(1)`'s "Syntax"; where the documentation is
//! silent (which bytes count as whitespace, what a NUL does, which line an
//! error names) the behaviour is git 2.56.1's, pinned case by case in the
//! tests against git's own output.

use std::iter::FusedIterator;
use std::path::Path;
use std::sync::Arc;

use crate::{
    Entry,
    Origin,
};

/// Why config could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ParseError {
    /// A line git rejects: `line` is the line git names, so the message is
    /// git's.
    #[error("bad config line {line}{}", .origin.phrase())]
    BadLine { line: usize, origin: Origin },
}

/// How many characters git reads from one source (a CRLF counting as one).
/// Past it, git reads every character as a NUL until the end, which leaves
/// a value cut short and anything else a bad line.
const READ_LIMIT: usize = i32::MAX as usize;

const UTF8_BOM: [u8; 3] = [0xef, 0xbb, 0xbf];

/// The entries of one source of config, in order, read as they are asked
/// for. After a bad line it yields that error and then nothing more, so a
/// caller sees exactly the entries git would have handed its reader before
/// failing, and can stop at whichever comes first of the bad line and a
/// value it refuses.
pub struct Parser<'a> {
    cursor: Cursor<'a>,
    origin: Arc<Origin>,
    /// What comes before the variable name in the names of entries under
    /// the current header: the lowercased section, the subsection if there
    /// is one, and a dot after each. Shared with those entries, so a long
    /// header over many entries is stored once. Empty before any header,
    /// where git names an entry by its variable alone.
    prefix: Arc<[u8]>,
    /// The header's subsection held a NUL. git's names are C strings, so
    /// every name under it ends at the NUL: `prefix` is the whole name.
    prefix_is_name: bool,
    state: State,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Start,
    Reading,
    Done,
}

impl<'a> Parser<'a> {
    /// The entries of the file at `path`, whose contents are `data`. Give
    /// `path` as git would have opened it (`.git/config`), since errors
    /// name it.
    pub fn file(data: &'a [u8], path: &Path) -> Self {
        Self::new(data, Origin::File(path.to_path_buf()), READ_LIMIT)
    }

    /// The entries of a git blob named `name` (`<rev>`), whose contents are
    /// `data`.
    pub fn blob(data: &'a [u8], name: &[u8]) -> Self {
        Self::new(data, Origin::Blob(name.to_vec()), READ_LIMIT)
    }

    /// The entries of standard input, whose contents are `data`.
    pub fn stdin(data: &'a [u8]) -> Self {
        Self::new(data, Origin::Stdin, READ_LIMIT)
    }

    pub(super) fn new(data: &'a [u8], origin: Origin, limit: usize) -> Self {
        Self {
            cursor: Cursor {
                rest: data,
                line: 1,
                chars_left: limit,
            },
            origin: Arc::new(origin),
            prefix: Arc::from([].as_slice()),
            prefix_is_name: false,
            state: State::Start,
        }
    }

    pub(super) fn shared_origin(&self) -> Arc<Origin> {
        Arc::clone(&self.origin)
    }

    /// Reads up to and through the next entry. `Ok(None)` at the end, and
    /// an error is the line git names.
    fn advance(&mut self) -> Result<Option<Entry>, usize> {
        if self.state == State::Start {
            self.state = State::Reading;
            self.skip_bom()?;
        }
        loop {
            match self.cursor.peek() {
                Tok::End => return Ok(None),
                Tok::Newline | Tok::Byte(b' ' | b'\t' | b'\r') => self.cursor.bump(),
                Tok::Byte(b'#' | b';') => self.cursor.skip_rest_of_line(),
                Tok::Byte(b'[') => {
                    self.cursor.bump();
                    self.header()?;
                }
                Tok::Byte(c) if c.is_ascii_alphabetic() => return self.variable().map(Some),
                Tok::Byte(_) => return Err(self.cursor.line),
            }
        }
    }

    /// A UTF-8 BOM at the very start is skipped; one cut short is an error.
    fn skip_bom(&mut self) -> Result<(), usize> {
        if self.cursor.peek() != Tok::Byte(UTF8_BOM[0]) {
            return Ok(());
        }
        for b in UTF8_BOM {
            match self.cursor.peek() {
                Tok::Byte(c) if c == b => self.cursor.bump(),
                // git names the line after a BOM cut short by its line's end.
                Tok::Newline | Tok::End => return Err(self.cursor.line + 1),
                Tok::Byte(_) => return Err(self.cursor.line),
            }
        }
        Ok(())
    }

    /// The rest of a section header after its `[`: `name]` or
    /// `name "subsection"]`, the name lowercased and the subsection with
    /// its backslashes removed. Nothing in a header may reach its line's
    /// end.
    fn header(&mut self) -> Result<(), usize> {
        let mut name = Vec::new();
        let has_subsection = loop {
            match self.cursor.peek() {
                Tok::Byte(b']') => break false,
                Tok::Byte(c) if is_name_char(c) || c == b'.' => {
                    name.push(c.to_ascii_lowercase());
                    self.cursor.bump();
                }
                Tok::Byte(b' ' | b'\t' | b'\r') | Tok::Newline => break true,
                // `[a` at the end of the input: git names the next line.
                Tok::End => return Err(self.cursor.line + 1),
                Tok::Byte(_) => return Err(self.cursor.line),
            }
        };
        let mut ends_name = false;
        if has_subsection {
            loop {
                match self.cursor.peek() {
                    Tok::Byte(b' ' | b'\t' | b'\r') => self.cursor.bump(),
                    Tok::Byte(b'"') => break,
                    _ => return Err(self.cursor.line),
                }
            }
            self.cursor.bump();
            name.push(b'.');
            loop {
                let c = match self.cursor.peek() {
                    Tok::Byte(b'"') => break,
                    Tok::Byte(b'\\') => {
                        self.cursor.bump();
                        match self.cursor.peek() {
                            Tok::Byte(c) => c,
                            Tok::Newline | Tok::End => return Err(self.cursor.line),
                        }
                    }
                    Tok::Byte(c) => c,
                    Tok::Newline | Tok::End => return Err(self.cursor.line),
                };
                // Nothing after a NUL is part of any name, so it is not kept.
                if !ends_name {
                    ends_name = c == 0;
                    name.push(c);
                }
                self.cursor.bump();
            }
            self.cursor.bump();
            match self.cursor.peek() {
                Tok::Byte(b']') => {}
                // `[a "b"` then the line's end: git names the next line.
                Tok::Newline | Tok::End => return Err(self.cursor.line + 1),
                Tok::Byte(_) => return Err(self.cursor.line),
            }
        } else if name.is_empty() {
            return Err(self.cursor.line);
        }
        self.cursor.bump();
        if ends_name {
            name.pop();
        } else {
            name.push(b'.');
        }
        self.prefix = Arc::from(name);
        self.prefix_is_name = ends_name;
        Ok(())
    }

    /// A variable line from its name, which starts with a letter, through
    /// the line its value ends on.
    fn variable(&mut self) -> Result<Entry, usize> {
        let mut key = Vec::new();
        while let Tok::Byte(c) = self.cursor.peek()
            && is_name_char(c)
        {
            key.push(c.to_ascii_lowercase());
            self.cursor.bump();
        }
        while let Tok::Byte(b' ' | b'\t') = self.cursor.peek() {
            self.cursor.bump();
        }
        let (value, line) = match self.cursor.peek() {
            Tok::Byte(b'=') => {
                self.cursor.bump();
                let (value, line) = self.value()?;
                (Some(value), line)
            }
            Tok::Newline => {
                let line = self.cursor.line;
                self.cursor.bump();
                (None, line)
            }
            Tok::End => (None, self.cursor.line),
            Tok::Byte(_) => return Err(self.cursor.line),
        };
        if self.prefix_is_name {
            key.clear();
        }
        Ok(Entry::new(
            Arc::clone(&self.prefix),
            key,
            value,
            Arc::clone(&self.origin),
            line,
        ))
    }

    /// A value after its `=`, and the line it ends on.
    fn value(&mut self) -> Result<(Vec<u8>, usize), usize> {
        let mut value = Value::default();
        let mut quoted = false;
        loop {
            match self.cursor.peek() {
                Tok::Newline | Tok::End if quoted => return Err(self.cursor.line),
                Tok::Newline => {
                    let line = self.cursor.line;
                    self.cursor.bump();
                    return Ok((value.finish(), line));
                }
                Tok::End => return Ok((value.finish(), self.cursor.line)),
                Tok::Byte(b'#' | b';') if !quoted => self.cursor.skip_rest_of_line(),
                Tok::Byte(c @ (b' ' | b'\t' | b'\r')) if !quoted => {
                    value.space(c);
                    self.cursor.bump();
                }
                Tok::Byte(b'"') => {
                    value.mark();
                    quoted = !quoted;
                    self.cursor.bump();
                }
                Tok::Byte(b'\\') => {
                    value.mark();
                    self.cursor.bump();
                    let escaped = match self.cursor.peek() {
                        Tok::Newline => {
                            self.cursor.bump();
                            continue;
                        }
                        // A backslash ending the input continues the value
                        // onto an empty line past the last, which is the
                        // line git then names.
                        Tok::End => {
                            self.cursor.line += 1;
                            continue;
                        }
                        Tok::Byte(b'n') => b'\n',
                        Tok::Byte(b't') => b'\t',
                        Tok::Byte(b'b') => 0x08,
                        Tok::Byte(c @ (b'\\' | b'"')) => c,
                        Tok::Byte(_) => return Err(self.cursor.line),
                    };
                    value.push(escaped);
                    self.cursor.bump();
                }
                Tok::Byte(c) => {
                    value.push(c);
                    self.cursor.bump();
                }
            }
        }
    }
}

impl Iterator for Parser<'_> {
    type Item = Result<Entry, ParseError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.state == State::Done {
            return None;
        }
        match self.advance() {
            Ok(Some(entry)) => Some(Ok(entry)),
            Ok(None) => {
                self.state = State::Done;
                None
            }
            Err(line) => {
                self.state = State::Done;
                Some(Err(ParseError::BadLine {
                    line,
                    origin: (*self.origin).clone(),
                }))
            }
        }
    }
}

impl FusedIterator for Parser<'_> {}

/// A character of a section or variable name.
const fn is_name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-'
}

/// What the cursor is on: a byte, a line end (LF or CRLF), or the end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    Byte(u8),
    Newline,
    End,
}

struct Cursor<'a> {
    rest: &'a [u8],
    /// The line the cursor is on, as git counts lines.
    line: usize,
    /// Characters left before [`READ_LIMIT`].
    chars_left: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Tok {
        match self.rest {
            [] => Tok::End,
            _ if self.chars_left == 0 => Tok::Byte(0),
            [b'\n', ..] | [b'\r', b'\n', ..] => Tok::Newline,
            [c, ..] => Tok::Byte(*c),
        }
    }

    fn bump(&mut self) {
        let len = match self.rest {
            [] => return,
            [b'\r', b'\n', ..] => 2,
            _ => 1,
        };
        if self.peek() == Tok::Newline {
            self.line += 1;
        }
        self.chars_left = self.chars_left.saturating_sub(1);
        self.rest = &self.rest[len..];
    }

    /// Moves to the end of the line, for a comment.
    fn skip_rest_of_line(&mut self) {
        while let Tok::Byte(_) = self.peek() {
            self.bump();
        }
    }
}

/// A value as it is read: unquoted whitespace is dropped at the start and
/// the end but kept inside, and a NUL ends it, git's values being C
/// strings.
#[derive(Default)]
struct Value {
    bytes: Vec<u8>,
    /// Where the unquoted whitespace at the end so far begins.
    trailing: Option<usize>,
    /// A NUL was pushed; nothing after it is kept.
    ended: bool,
}

impl Value {
    /// Unquoted whitespace.
    fn space(&mut self, c: u8) {
        if !self.bytes.is_empty() {
            self.trailing.get_or_insert(self.bytes.len());
            self.keep(c);
        }
    }

    /// Something that is not unquoted whitespace, so the whitespace before
    /// it is inside the value. A quote or backslash counts even when it
    /// adds nothing.
    const fn mark(&mut self) {
        self.trailing = None;
    }

    fn push(&mut self, c: u8) {
        self.mark();
        self.keep(c);
    }

    fn keep(&mut self, c: u8) {
        if !self.ended {
            self.ended = c == 0;
            self.bytes.push(c);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if let Some(len) = self.trailing {
            self.bytes.truncate(len);
        }
        if let Some(nul) = self.bytes.iter().position(|&b| b == 0) {
            self.bytes.truncate(nul);
        }
        self.bytes
    }
}

#[cfg(test)]
mod tests;
