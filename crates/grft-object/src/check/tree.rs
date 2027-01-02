//! The checks of a tree.

use std::collections::BTreeSet;

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use super::names::{
    gitmodules_behind_backslashes,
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

/// What can be wrong with a tree as a whole, in the order git reports it;
/// each is said once, however many entries show it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Finding {
    NullId,
    FullPathname,
    Dot,
    DotDot,
    DotGit,
    ZeroPaddedMode,
    BadMode,
    Duplicate,
    Unsorted,
    LongName,
}

impl Finding {
    fn message(self) -> Vec<u8> {
        let (id, text) = match self {
            Self::NullId => ("nullSha1", "contains entries pointing to null sha1"),
            Self::FullPathname => ("fullPathname", "contains full pathnames"),
            Self::Dot => ("hasDot", "contains '.'"),
            Self::DotDot => ("hasDotdot", "contains '..'"),
            Self::DotGit => ("hasDotgit", "contains '.git'"),
            Self::ZeroPaddedMode => ("zeroPaddedFilemode", "contains zero-padded file modes"),
            Self::BadMode => ("badFilemode", "contains bad file modes"),
            Self::Duplicate => ("duplicateEntries", "contains duplicate file entries"),
            Self::Unsorted => ("treeNotSorted", "not properly sorted"),
            Self::LongName => ("largePathname", "contains excessively large pathname"),
        };
        fsck(id, text)
    }
}

/// What an entry's ID, name and the way its mode is written show.
fn of_entry(entry: &Entry<'_>) -> impl Iterator<Item = Finding> {
    [
        (entry.oid.iter().all(|&b| b == 0), Finding::NullId),
        (entry.name.contains(&b'/'), Finding::FullPathname),
        (entry.name == b".", Finding::Dot),
        (entry.name == b"..", Finding::DotDot),
        (is_dot_git(entry.name), Finding::DotGit),
        (entry.zero_padded, Finding::ZeroPaddedMode),
        (entry.name.len() > NAME_MAX_BYTES, Finding::LongName),
    ]
    .into_iter()
    .filter_map(|(shows, finding)| shows.then_some(finding))
}

fn of_mode(entry: &Entry<'_>) -> Option<Finding> {
    (!MODES.contains(&entry.mode)).then_some(Finding::BadMode)
}

/// What the order of two neighbouring entries shows.
fn of_neighbours(previous: &Entry<'_>, entry: &Entry<'_>) -> Option<Finding> {
    if previous.name == entry.name {
        Some(Finding::Duplicate)
    } else {
        (!sorts_before(previous, entry)).then_some(Finding::Unsorted)
    }
}

/// Whether the order of a tree has `first` before `second`: by the bytes of
/// their names, and where one name is the start of the other by the one byte
/// that follows it, which for a directory whose name ends there is `/`.
fn sorts_before(first: &Entry<'_>, second: &Entry<'_>) -> bool {
    let common = first.name.len().min(second.name.len());
    let following = |entry: &Entry<'_>| {
        let ends_in = if entry.is_dir() { b'/' } else { 0 };
        entry.name.get(common).copied().unwrap_or(ends_in)
    };
    first.name[..common]
        .cmp(&second.name[..common])
        .then_with(|| following(first).cmp(&following(second)))
        .is_lt()
}

/// The names git remembers to tell a file and a directory of one name apart
/// that are not neighbours: a file whose name the next entry continues with
/// a byte that sorts before `/`, as `a.x` continues `a`. Where an entry so
/// continues the name of the directory after it, that name is looked for
/// among them, the latest first, and each one passed over that it does not
/// itself continue so is forgotten.
#[derive(Default)]
struct Remembered<'a>(Vec<&'a [u8]>);

impl<'a> Remembered<'a> {
    /// Whether `previous` and `entry` show a directory named as an earlier
    /// file.
    fn duplicate(&mut self, previous: &Entry<'a>, entry: &Entry<'a>) -> bool {
        if !previous.is_dir() && continues(entry.name, previous.name) {
            self.0.push(previous.name);
        }
        if !entry.is_dir() || !continues(previous.name, entry.name) {
            return false;
        }
        while let Some(&name) = self.0.last() {
            if name == entry.name {
                return true;
            }
            if continues(entry.name, name) {
                break;
            }
            self.0.pop();
        }
        false
    }
}

/// Whether `long` is `short` followed by a byte that sorts before `/`.
fn continues(long: &[u8], short: &[u8]) -> bool {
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
    let mut found = BTreeSet::new();
    let mut remembered = Remembered::default();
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
        found.extend(of_entry(&entry));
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

        found.extend(of_mode(&entry));
        if let Some(previous) = previous {
            found.extend(of_neighbours(&previous, &entry));
            if remembered.duplicate(&previous, &entry) {
                found.insert(Finding::Duplicate);
            }
        }
        previous = Some(entry);
    }
    lines.extend(found.into_iter().map(Finding::message));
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
    // An entry always holds an ID of the tree's format.
    let oid = ObjectId::from_bytes(format, entry.oid).ok();
    let modules_link = || fsck("gitmodulesSymlink", ".gitmodules is a symbolic link");
    // The whole name first, then what follows each `\` in it.
    if symlink {
        for (matches, message) in [
            (is_dot_gitmodules(name), modules_link()),
            (
                is_dot_gitattributes(name),
                fsck("gitattributesSymlink", ".gitattributes is a symlink"),
            ),
            (
                is_dot_gitignore(name),
                fsck("gitignoreSymlink", ".gitignore is a symlink"),
            ),
            (
                is_dot_mailmap(name),
                fsck("mailmapSymlink", ".mailmap is a symlink"),
            ),
        ] {
            if matches {
                lines.push(message);
            }
        }
        for _ in 0..gitmodules_behind_backslashes(name) {
            lines.push(modules_link());
        }
        return;
    }
    let Some(oid) = oid else {
        return;
    };
    if is_dot_gitmodules(name) {
        checked.modules.push(oid);
    }
    if is_dot_gitattributes(name) {
        checked.attributes.push(oid);
    }
    let behind = gitmodules_behind_backslashes(name);
    checked.modules.extend(std::iter::repeat_n(oid, behind));
}
