use std::fmt;
use std::io;

use grft_hash::{
    ObjectFormat,
    ObjectId,
    ObjectIdError,
};

use crate::ObjectType;

/// The mode bits of a [`TreeEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntryMode(u32);

impl EntryMode {
    /// Regular non-executable file (`100644`).
    pub const REGULAR: Self = Self(0o100_644);
    /// Regular executable file (`100755`).
    pub const EXECUTABLE: Self = Self(0o100_755);
    /// Symbolic link (`120000`).
    pub const SYMLINK: Self = Self(0o120_000);
    /// Subdirectory tree (`040000`).
    pub const TREE: Self = Self(0o040_000);
    /// Submodule gitlink (`160000`).
    pub const GITLINK: Self = Self(0o160_000);

    /// Wraps a raw octal mode value.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw mode bits.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// The [`ObjectType`] referenced by an entry with this mode.
    ///
    /// Matches git's `S_IFMT` (`0o170_000`) masking so historical non-canonical
    /// directory (`040755`) and gitlink (`160755`) modes also resolve to
    /// [`ObjectType::Tree`] and [`ObjectType::Commit`], while all other modes
    /// resolve to [`ObjectType::Blob`].
    pub const fn object_type(self) -> ObjectType {
        match self.0 & 0o170_000 {
            0o040_000 => ObjectType::Tree,
            0o160_000 => ObjectType::Commit,
            _ => ObjectType::Blob,
        }
    }
}

impl fmt::Display for EntryMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:06o}", self.0)
    }
}

/// One entry in a parsed git [`Tree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeEntry<'a> {
    /// The entry's file or directory mode.
    pub mode: EntryMode,
    /// The raw entry name bytes (without the NUL terminator).
    pub name: &'a [u8],
    /// The object ID referenced by this entry.
    pub oid: ObjectId,
}

/// Why raw bytes do not parse as a git tree.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TreeError {
    /// An entry did not have a space after its octal mode.
    #[error("malformed tree entry: missing space after mode")]
    MissingModeSpace,
    /// An entry's mode was empty, non-octal, or overflowed `u32`.
    #[error("malformed tree entry: invalid octal mode")]
    InvalidMode,
    /// An entry did not have a NUL terminator after its name.
    #[error("malformed tree entry: missing NUL after name")]
    MissingNameTerminator,
    /// An entry had an empty name.
    #[error("malformed tree entry: empty entry name")]
    EmptyName,
    /// An entry ended before its full object ID bytes.
    #[error("malformed tree entry: expected {expected} OID bytes, got {actual}")]
    TruncatedOid {
        /// The OID length required by the object format.
        expected: usize,
        /// The remaining bytes in the input.
        actual: usize,
    },
    /// Constructing an [`ObjectId`] from the entry's raw hash bytes failed.
    #[error(transparent)]
    InvalidOid(#[from] ObjectIdError),
}

/// A parsed git tree object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree<'a> {
    entries: Vec<TreeEntry<'a>>,
}

impl<'a> Tree<'a> {
    /// Parses a git tree object from its raw object payload.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if any entry has a malformed octal mode, missing
    /// space or NUL separator, empty name, or truncated object ID.
    pub fn parse(format: ObjectFormat, data: &'a [u8]) -> Result<Self, TreeError> {
        let oid_len = format.raw_len();
        let mut entries = Vec::new();
        let mut rest = data;

        while !rest.is_empty() {
            let Some(space) = rest.iter().position(|&b| b == b' ') else {
                return Err(TreeError::MissingModeSpace);
            };
            let mode = parse_octal_mode(&rest[..space])?;
            let after_mode = &rest[space + 1..];

            let Some(nul) = after_mode.iter().position(|&b| b == 0) else {
                return Err(TreeError::MissingNameTerminator);
            };
            let name = &after_mode[..nul];
            if name.is_empty() {
                return Err(TreeError::EmptyName);
            }
            let after_name = &after_mode[nul + 1..];

            let Some((oid_bytes, next)) = after_name.split_at_checked(oid_len) else {
                return Err(TreeError::TruncatedOid {
                    expected: oid_len,
                    actual: after_name.len(),
                });
            };
            let oid = ObjectId::from_bytes(format, oid_bytes)?;

            entries.push(TreeEntry { mode, name, oid });
            rest = next;
        }

        Ok(Self { entries })
    }

    /// The entries in this tree, in the order stored in the object.
    pub fn entries(&self) -> &[TreeEntry<'a>] {
        &self.entries
    }

    /// Writes `git cat-file -p` output for this tree to `out`.
    ///
    /// When `quote_non_ascii` is `true` (matching git's default
    /// `core.quotePath=true`), bytes `>= 0x80` are C-quoted along with control
    /// characters, `"` and `\`.
    ///
    /// # Errors
    ///
    /// Propagates any [`io::Error`] returned by `out`.
    pub fn format_pretty(&self, quote_non_ascii: bool, out: &mut dyn io::Write) -> io::Result<()> {
        for entry in &self.entries {
            write!(
                out,
                "{} {} {}\t",
                entry.mode,
                entry.mode.object_type(),
                entry.oid
            )?;
            quote_path_c_style(entry.name, quote_non_ascii, out)?;
            out.write_all(b"\n")?;
        }
        Ok(())
    }
}

fn parse_octal_mode(bytes: &[u8]) -> Result<EntryMode, TreeError> {
    if bytes.is_empty() {
        return Err(TreeError::InvalidMode);
    }
    let mut mode: u32 = 0;
    for &b in bytes {
        if !(b'0'..=b'7').contains(&b) {
            return Err(TreeError::InvalidMode);
        }
        mode = mode
            .checked_mul(8)
            .and_then(|v| v.checked_add(u32::from(b - b'0')))
            .ok_or(TreeError::InvalidMode)?;
    }
    Ok(EntryMode(mode))
}

fn needs_c_escape(byte: u8, quote_non_ascii: bool) -> bool {
    byte < 0x20
        || byte == 0x7f
        || byte == b'"'
        || byte == b'\\'
        || (quote_non_ascii && byte >= 0x80)
}

/// Writes `name` using git's C-style path quoting (`quote_c_style`).
///
/// If no byte in `name` requires escaping, `name` is written verbatim without
/// surrounding quotes. Otherwise the entire path is wrapped in `"..."` with
/// `\a`, `\b`, `\t`, `\n`, `\v`, `\f`, `\r`, `\"`, `\\`, and `\OOO` octal
/// escapes for other control characters, `0x7f`, and (when `quote_non_ascii`
/// is `true`) bytes `>= 0x80`.
///
/// # Errors
///
/// Propagates any [`io::Error`] returned by `out`.
pub fn quote_path_c_style(
    name: &[u8],
    quote_non_ascii: bool,
    out: &mut dyn io::Write,
) -> io::Result<()> {
    if !name.iter().any(|&b| needs_c_escape(b, quote_non_ascii)) {
        return out.write_all(name);
    }

    out.write_all(b"\"")?;
    let mut plain_start = 0;
    for (idx, &b) in name.iter().enumerate() {
        if !needs_c_escape(b, quote_non_ascii) {
            continue;
        }
        if plain_start < idx {
            out.write_all(&name[plain_start..idx])?;
        }
        match b {
            0x07 => out.write_all(br"\a")?,
            0x08 => out.write_all(br"\b")?,
            b'\t' => out.write_all(br"\t")?,
            b'\n' => out.write_all(br"\n")?,
            0x0b => out.write_all(br"\v")?,
            0x0c => out.write_all(br"\f")?,
            b'\r' => out.write_all(br"\r")?,
            b'"' => out.write_all(br#"\""#)?,
            b'\\' => out.write_all(br"\\")?,
            _ => {
                let esc = [
                    b'\\',
                    b'0' + (b >> 6),
                    b'0' + ((b >> 3) & 7),
                    b'0' + (b & 7),
                ];
                out.write_all(&esc)?;
            }
        }
        plain_start = idx + 1;
    }
    if plain_start < name.len() {
        out.write_all(&name[plain_start..])?;
    }
    out.write_all(b"\"")
}

#[cfg(test)]
mod tests;
