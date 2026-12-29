//! A parsed config file, its entries and lookups by name.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use crate::key::parse_key;
use crate::value::{
    BoolOrInt,
    NumberReason,
    ValueError,
    parse_bool,
    parse_bool_or_int,
    parse_int,
};
use crate::{
    Origin,
    ParseError,
    Parser,
};

/// One config file's entries, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    origin: Arc<Origin>,
    entries: Vec<Entry>,
}

impl ConfigFile {
    /// The config file at `path` whose contents are `data`, all of it or
    /// the first bad line ([`Parser::file`], which reads entries one at a
    /// time as git does). Give `path` as git would have opened it
    /// (`.git/config`), since errors name it.
    pub fn parse(data: &[u8], path: &Path) -> Result<Self, ParseError> {
        let parser = Parser::file(data, path);
        let origin = parser.shared_origin();
        let entries = parser.collect::<Result<_, _>>()?;
        Ok(Self { origin, entries })
    }

    /// Where the file was read from.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// Every entry, in file order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The entry a single-valued `key` (`section.key` or
    /// `section.subsection.key`) takes its value from: the last one, as in
    /// git. Section and variable names match in any case, the subsection
    /// exactly. A key git would refuse as invalid matches nothing.
    pub fn get(&self, key: &[u8]) -> Option<&Entry> {
        self.get_all(key).last()
    }

    /// Every entry of a multi-valued `key`, in file order, matched as in
    /// [`get`](Self::get).
    pub fn get_all<'a>(&'a self, key: &[u8]) -> impl Iterator<Item = &'a Entry> + use<'a> {
        // A key git would refuse matches nothing.
        let key = parse_key(key).ok();
        self.entries
            .iter()
            .filter(move |entry| key.as_deref().is_some_and(|key| entry.is_named(key)))
    }

    /// `key`'s last value as a boolean ([`Entry::bool`]), as git's config
    /// lookups read a setting: only the last entry is read, so a bad value
    /// before it is no error. Code that, as git's own readers of a file
    /// often do, takes every entry in turn and fails at the first bad one
    /// walks [`Parser`] (or [`entries`](Self::entries)) instead.
    pub fn get_bool(&self, key: &[u8]) -> Result<Option<bool>, ValueError> {
        self.get(key).map(Entry::bool).transpose()
    }

    /// `key`'s last value as an `i32` ([`Entry::int`]), read as in
    /// [`get_bool`](Self::get_bool).
    pub fn get_int(&self, key: &[u8]) -> Result<Option<i32>, ValueError> {
        self.get(key).map(Entry::int).transpose()
    }

    /// `key`'s last value as an `i64` ([`Entry::int64`]), read as in
    /// [`get_bool`](Self::get_bool).
    pub fn get_int64(&self, key: &[u8]) -> Result<Option<i64>, ValueError> {
        self.get(key).map(Entry::int64).transpose()
    }

    /// `key`'s last value as a [`BoolOrInt`] ([`Entry::bool_or_int`]), read
    /// as in [`get_bool`](Self::get_bool).
    pub fn get_bool_or_int(&self, key: &[u8]) -> Result<Option<BoolOrInt>, ValueError> {
        self.get(key).map(Entry::bool_or_int).transpose()
    }
}

/// One `name = value` (or bare `name`) line of a config file.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name up to the variable name, shared with the other entries
    /// under the same header.
    prefix: Arc<[u8]>,
    /// The variable name; empty only when `prefix` is the whole name.
    key: Vec<u8>,
    value: Option<Vec<u8>>,
    origin: Arc<Origin>,
    line: usize,
}

impl Entry {
    pub(super) const fn new(
        prefix: Arc<[u8]>,
        key: Vec<u8>,
        value: Option<Vec<u8>>,
        origin: Arc<Origin>,
        line: usize,
    ) -> Self {
        Self {
            prefix,
            key,
            value,
            origin,
            line,
        }
    }

    /// An entry from the command line, named `name` (as [`parse_key`]
    /// gives it). git names no line for one: it is line 0.
    pub(super) fn command_line(name: Vec<u8>, value: Option<Vec<u8>>, origin: Arc<Origin>) -> Self {
        let split = name
            .iter()
            .rposition(|&b| b == b'.')
            .map_or(0, |dot| dot + 1);
        let (prefix, key) = name.split_at(split);
        Self::new(Arc::from(prefix), key.to_vec(), value, origin, 0)
    }

    /// The full name as git stores and lists it: `section.key` or
    /// `section.subsection.key`, the section and variable names lowercased.
    /// An entry before any section header is named by its variable alone,
    /// as git takes it.
    pub fn name(&self) -> Vec<u8> {
        [&*self.prefix, &self.key].concat()
    }

    /// The section: the name up to its first dot, lowercased.
    pub fn section(&self) -> &[u8] {
        let end = self
            .prefix
            .iter()
            .position(|&b| b == b'.')
            .unwrap_or(self.prefix.len());
        &self.prefix[..end]
    }

    /// The subsection, between the name's first and last dots: as written
    /// for `[section "subsection"]`, lowercased for the deprecated
    /// `[section.subsection]`.
    pub fn subsection(&self) -> Option<&[u8]> {
        let first = self.prefix.iter().position(|&b| b == b'.')?;
        let last = self.last_dot()?;
        (first < last).then(|| &self.prefix[first + 1..last])
    }

    /// The variable name, after the name's last dot, lowercased.
    pub fn key(&self) -> &[u8] {
        if self.key.is_empty() {
            self.last_dot()
                .map_or(&self.prefix[..], |dot| &self.prefix[dot + 1..])
        } else {
            &self.key
        }
    }

    /// The value, or `None` for a variable with no `=`, which git reads as
    /// boolean true.
    pub fn value(&self) -> Option<&[u8]> {
        self.value.as_deref()
    }

    /// Where the entry was read from.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// The line git names for the entry: the line its value ends on, the
    /// last of the lines a continued value spans. A value whose last
    /// backslash ends the input ends on the line after the last, as git
    /// counts it.
    pub const fn line(&self) -> usize {
        self.line
    }

    /// The value as git reads a boolean: no `=` is true and an empty value
    /// false; `true`, `yes`, `on`, `false`, `no` and `off` in any case; or
    /// any integer that fits an `i32` ([`int`](Self::int)), true when it is
    /// not zero.
    pub fn bool(&self) -> Result<bool, ValueError> {
        parse_bool(self.value()).ok_or_else(|| ValueError::Bool {
            name: self.name(),
            value: self.value().unwrap_or_default().to_vec(),
        })
    }

    /// The value as git reads an `int`: C's `strtoimax` in base 0 (decimal,
    /// `0x` hex, `0b` binary where git's C library reads it, or `0` octal,
    /// after optional whitespace and sign), then an optional `k`, `m` or `g`
    /// in either case, multiplying by 1024, 1024² or 1024³, the result
    /// within `i32`. No `=` is not a number.
    pub fn int(&self) -> Result<i32, ValueError> {
        let n = self.int64()?;
        i32::try_from(n).map_err(|_| self.number_error(NumberReason::OutOfRange))
    }

    /// The value as git reads an `int64`, as [`int`](Self::int) within
    /// `i64`.
    pub fn int64(&self) -> Result<i64, ValueError> {
        self.value()
            .ok_or(NumberReason::InvalidUnit)
            .and_then(parse_int)
            .map_err(|reason| self.number_error(reason))
    }

    /// The value as git reads `--type=bool-or-int`: boolean keywords (or
    /// no `=`, or empty) give [`BoolOrInt::Bool`], else a 32-bit integer.
    pub fn bool_or_int(&self) -> Result<BoolOrInt, ValueError> {
        parse_bool_or_int(self.value()).map_err(|reason| self.number_error(reason))
    }

    fn number_error(&self, reason: NumberReason) -> ValueError {
        ValueError::Number {
            name: self.name(),
            value: self.value().unwrap_or_default().to_vec(),
            origin: (*self.origin).clone(),
            reason,
        }
    }

    /// Where the dot before the variable name is in `prefix`, if it is
    /// there.
    fn last_dot(&self) -> Option<usize> {
        if self.key.is_empty() {
            self.prefix.iter().rposition(|&b| b == b'.')
        } else {
            self.prefix.len().checked_sub(1)
        }
    }

    /// Whether the entry's name is `name`, without building it.
    fn is_named(&self, name: &[u8]) -> bool {
        name.strip_prefix(&*self.prefix) == Some(&self.key)
    }
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("name", &String::from_utf8_lossy(&self.name()))
            .field(
                "value",
                &self
                    .value()
                    .map(|v| String::from_utf8_lossy(v).into_owned()),
            )
            .field("origin", &self.origin)
            .field("line", &self.line)
            .finish()
    }
}

#[cfg(test)]
mod tests;
