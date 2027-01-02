//! The checks of a tree.

use std::collections::BTreeSet;

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use super::names::{
    is_dot_git,
    is_dot_gitattributes,
    is_dot_gitignore,
    is_dot_gitmodules,
    is_dot_mailmap,
};
use super::{
    CheckError,
    Checked,
    fsck,
};

/// The longest entry name git takes without a word.
const NAME_MAX_BYTES: usize = 4096;

const MODE_TYPE_BITS: u16 = 0o170_000;
const DIRECTORY: u16 = 0o040_000;
const SYMLINK: u16 = 0o120_000;

/// The modes git takes in a tree.
const MODES: [u16; 5] = [0o100_644, 0o100_755, SYMLINK, 0o160_000, DIRECTORY];

#[derive(Clone, Copy)]
struct Entry<'a> {
    /// The mode as git holds it, which is its low 16 bits.
    mode: u16,
    zero_padded: bool,
    name: &'a [u8],
    oid: &'a [u8],
    /// How many bytes of the tree the entry takes.
    len: usize,
}

impl Entry<'_> {
    const fn is_dir(&self) -> bool {
        self.mode & MODE_TYPE_BITS == DIRECTORY
    }

    const fn is_symlink(&self) -> bool {
        self.mode & MODE_TYPE_BITS == SYMLINK
    }

    /// The bytes entries sort by: a directory's name ends in `/`.
    fn sort_key(&self) -> impl Iterator<Item = u8> {
        self.name
            .iter()
            .copied()
            .chain(self.is_dir().then_some(b'/'))
    }
}

/// The entry at the start of `rest`, whose object IDs are `raw_len` bytes,
/// or what git says of bytes that are none.
fn decode(rest: &[u8], raw_len: usize) -> Result<Entry<'_>, &'static str> {
    const TOO_SHORT: &str = "too-short tree object";
    const BAD_MODE: &str = "malformed mode in tree entry";
    // git looks at the end first: whatever is left must close with an ID
    // and the NUL before it.
    if rest.len() < raw_len + 3 || rest[rest.len() - raw_len - 1] != 0 {
        return Err(TOO_SHORT);
    }
    let mut mode = 0u16;
    let mut digits = 0;
    loop {
        match rest.get(digits) {
            Some(b' ') if digits > 0 => break,
            Some(&digit @ b'0'..=b'7') => {
                mode = mode.wrapping_mul(8).wrapping_add(u16::from(digit - b'0'));
                digits += 1;
            }
            _ => return Err(BAD_MODE),
        }
    }
    let name_start = digits + 1;
    let after_mode = rest.get(name_start..).ok_or(TOO_SHORT)?;
    let name_len = after_mode.iter().position(|&b| b == 0).ok_or(TOO_SHORT)?;
    if name_len == 0 {
        return Err("empty filename in tree entry");
    }
    let oid_start = name_start + name_len + 1;
    let oid = rest.get(oid_start..oid_start + raw_len).ok_or(TOO_SHORT)?;
    Ok(Entry {
        mode,
        zero_padded: rest[0] == b'0',
        name: &after_mode[..name_len],
        oid,
        len: oid_start + raw_len,
    })
}

/// What the entries have been found to do wrong, each said once.
#[derive(Default)]
struct Found {
    null_oid: bool,
    full_path: bool,
    dot: bool,
    dot_dot: bool,
    dot_git: bool,
    zero_padded: bool,
    bad_mode: bool,
    duplicate: bool,
    unsorted: bool,
    long_name: bool,
}

impl Found {
    fn messages(&self) -> impl Iterator<Item = Vec<u8>> {
        [
            (
                self.null_oid,
                "nullSha1",
                "contains entries pointing to null sha1",
            ),
            (self.full_path, "fullPathname", "contains full pathnames"),
            (self.dot, "hasDot", "contains '.'"),
            (self.dot_dot, "hasDotdot", "contains '..'"),
            (self.dot_git, "hasDotgit", "contains '.git'"),
            (
                self.zero_padded,
                "zeroPaddedFilemode",
                "contains zero-padded file modes",
            ),
            (self.bad_mode, "badFilemode", "contains bad file modes"),
            (
                self.duplicate,
                "duplicateEntries",
                "contains duplicate file entries",
            ),
            (self.unsorted, "treeNotSorted", "not properly sorted"),
            (
                self.long_name,
                "largePathname",
                "contains excessively large pathname",
            ),
        ]
        .into_iter()
        .filter(|&(found, ..)| found)
        .map(|(_, id, text)| fsck(id, text))
    }
}

/// Names used by a file and again by a directory further on, as git finds
/// them: it remembers a file whose name the next entry extends with a byte
/// that sorts before `/`, and looks for a directory's name among those only
/// when the entry before the directory extends it so.
#[derive(Default)]
struct Files<'a>(BTreeSet<&'a [u8]>);

impl<'a> Files<'a> {
    /// Takes an entry and the one before it, and says whether they show a
    /// directory named as an earlier file.
    fn add(&mut self, previous: &Entry<'a>, entry: &Entry<'a>) -> bool {
        if !previous.is_dir() && extends(entry.name, previous.name) {
            self.0.insert(previous.name);
        }
        entry.is_dir() && extends(previous.name, entry.name) && self.0.contains(entry.name)
    }
}

/// Whether `long` is `short` followed by a byte that sorts before `/`.
fn extends(long: &[u8], short: &[u8]) -> bool {
    long.strip_prefix(short)
        .and_then(|more| more.first())
        .is_some_and(|&b| b < b'/')
}

/// The lines git prints for bytes that are no entry.
fn parse_failed(message: &str, lines: &mut Vec<Vec<u8>>) {
    lines.push(message.as_bytes().to_vec());
    lines.push(fsck("badTree", "cannot be parsed as a tree"));
}

pub(super) fn check(
    format: ObjectFormat,
    data: &[u8],
    checked: &mut Checked,
) -> Result<(), CheckError> {
    let raw_len = format.raw_len();
    let mut lines = Vec::new();
    let mut found = Found::default();
    let mut files = Files::default();
    let mut previous: Option<Entry<'_>> = None;
    let mut rest = data;
    let mut next = match rest {
        [] => None,
        _ => match decode(rest, raw_len) {
            Ok(entry) => Some(entry),
            Err(message) => {
                parse_failed(message, &mut lines);
                None
            }
        },
    };
    while let Some(entry) = next.take() {
        found.null_oid |= entry.oid.iter().all(|&b| b == 0);
        found.full_path |= entry.name.contains(&b'/');
        found.dot |= entry.name == b".";
        found.dot_dot |= entry.name == b"..";
        found.dot_git |= is_dot_git(entry.name);
        found.zero_padded |= entry.zero_padded;
        found.long_name |= entry.name.len() > NAME_MAX_BYTES;
        check_dot_files(format, &entry, checked, &mut lines);

        rest = &rest[entry.len..];
        if !rest.is_empty() {
            match decode(rest, raw_len) {
                Ok(following) => next = Some(following),
                // git stops here, before it looks at this entry's mode and
                // order.
                Err(message) => {
                    parse_failed(message, &mut lines);
                    break;
                }
            }
        }

        found.bad_mode |= !MODES.contains(&entry.mode);
        if let Some(previous) = previous {
            if previous.name == entry.name {
                found.duplicate = true;
            } else {
                // Two names that differ and still sort the same, `a` the directory
                // and `a/` the file, are out of order to git.
                found.unsorted |= previous.sort_key().ge(entry.sort_key());
            }
            found.duplicate |= files.add(&previous, &entry);
        }
        previous = Some(entry);
    }
    lines.extend(found.messages());
    if lines.is_empty() {
        Ok(())
    } else {
        Err(CheckError::Malformed(lines))
    }
}

/// The entries git has rules of their own for: what it reads from a tree
/// may not be a symlink, and it looks into some of the blobs.
fn check_dot_files(
    format: ObjectFormat,
    entry: &Entry<'_>,
    checked: &mut Checked,
    lines: &mut Vec<Vec<u8>>,
) {
    let name = entry.name;
    let symlink = entry.is_symlink();
    let modules = is_dot_gitmodules(name);
    let attributes = is_dot_gitattributes(name);
    if !symlink {
        // An entry always holds an ID of the tree's format.
        if let Ok(oid) = ObjectId::from_bytes(format, entry.oid) {
            if modules {
                checked.modules.push(oid);
            }
            if attributes {
                checked.attributes.push(oid);
            }
        }
        return;
    }
    for (matches, id, text) in [
        (
            modules,
            "gitmodulesSymlink",
            ".gitmodules is a symbolic link",
        ),
        (
            attributes,
            "gitattributesSymlink",
            ".gitattributes is a symlink",
        ),
        (
            is_dot_gitignore(name),
            "gitignoreSymlink",
            ".gitignore is a symlink",
        ),
        (
            is_dot_mailmap(name),
            "mailmapSymlink",
            ".mailmap is a symlink",
        ),
    ] {
        if matches {
            lines.push(fsck(id, text));
        }
    }
}
