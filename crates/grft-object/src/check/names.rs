//! Whether a tree entry's name is one that NTFS or HFS+ opens as `.git` or
//! as one of the files git reads from a tree.

/// The UTF-8 forms of the code points HFS+ leaves out of a name as it looks
/// it up.
fn hfs_ignorable(name: &[u8]) -> bool {
    matches!(
        name,
        [0xe2, 0x80, 0x8c..=0x8f | 0xaa..=0xae, ..]
            | [0xe2, 0x81, 0xaa..=0xaf, ..]
            | [0xef, 0xbb, 0xbf, ..]
    )
}

/// Whether HFS+ takes `name`, or its part before a `/`, for `target`,
/// ASCII case aside. git reads the name as UTF-8 here, and takes it to end
/// where it stops being that.
fn hfs_is(mut name: &[u8], target: &[u8]) -> bool {
    let mut wanted = target.iter();
    while let Some((&byte, rest)) = name.split_first() {
        if hfs_ignorable(name) {
            name = &name[3..];
            continue;
        }
        if !byte.is_ascii() {
            // A character takes four bytes at most.
            let next = name[..name.len().min(4)]
                .utf8_chunks()
                .next()
                .and_then(|chunk| chunk.valid().chars().next());
            // git counts the two noncharacters that end the first plane as
            // no UTF-8 either.
            if next.is_some_and(|c| !matches!(c, '\u{fffe}' | '\u{ffff}')) {
                return false;
            }
            break;
        }
        match wanted.next() {
            Some(w) if w.eq_ignore_ascii_case(&byte) => {}
            None => return byte == b'/',
            Some(_) => return false,
        }
        name = rest;
    }
    wanted.next().is_none()
}

/// What follows `prefix`, ASCII case aside, if `name` starts with it.
fn after<'a>(name: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let (start, rest) = name.split_at_checked(prefix.len())?;
    start.eq_ignore_ascii_case(prefix).then_some(rest)
}

/// Whether NTFS leaves `rest` out of the name before it: spaces and
/// periods, up to the end or the `:` of a stream name, and with
/// `at_separator` up to a `\` or `/` too, as git asks of `.git`.
fn ntfs_trailing(rest: &[u8], at_separator: bool) -> bool {
    match rest.iter().find(|&&b| b != b' ' && b != b'.') {
        None | Some(b':') => true,
        Some(b'\\' | b'/') => at_separator,
        Some(_) => false,
    }
}

/// `name` and what follows each `\` in it, which Windows takes as a
/// separator.
fn components(name: &[u8]) -> impl Iterator<Item = &[u8]> {
    let after_backslashes = name
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == b'\\')
        .map(|(i, _)| &name[i + 1..]);
    std::iter::once(name).chain(after_backslashes)
}

pub(super) fn is_dot_git(name: &[u8]) -> bool {
    hfs_is(name, b".git")
        || components(name).any(|part| {
            [&b".git"[..], b"git~1"]
                .into_iter()
                .any(|form| after(part, form).is_some_and(|rest| ntfs_trailing(rest, true)))
        })
}

/// Whether `name` is one of the short names NTFS may give the file `long`:
/// its first six letters after the `.` with `~1` to `~4`, or, once those are
/// taken, eight bytes of `hashed`, cut short for a number after `~`.
fn is_short_name(name: &[u8], long: &[u8], hashed: &[u8]) -> bool {
    let Some((short, rest)) = name.split_at_checked(8) else {
        return false;
    };
    let numbered = long
        .get(1..7)
        .and_then(|first_six| after(short, first_six))
        .is_some_and(|end| matches!(end, [b'~', b'1'..=b'4']));
    let hashed = short.iter().position(|&b| b == b'~').is_some_and(|tilde| {
        hashed
            .get(..tilde)
            .is_some_and(|start| short[..tilde].eq_ignore_ascii_case(start))
            && matches!(short[tilde + 1..], [b'1'..=b'9', ..])
            && short[tilde + 1..].iter().all(u8::is_ascii_digit)
    });
    (numbered || hashed) && ntfs_trailing(rest, false)
}

/// Whether NTFS opens `name` as the file `long`.
fn is_ntfs_file(name: &[u8], long: &[u8], hashed: &[u8]) -> bool {
    after(name, long).is_some_and(|rest| ntfs_trailing(rest, false))
        || is_short_name(name, long, hashed)
}

/// Whether HFS+ or NTFS opens `name` as the file `long`.
fn is_file(name: &[u8], long: &[u8], hashed: &[u8]) -> bool {
    hfs_is(name, long) || is_ntfs_file(name, long, hashed)
}

pub(super) fn is_dot_gitmodules(name: &[u8]) -> bool {
    is_file(name, b".gitmodules", b"gi7eba")
}

/// How many of the parts after a `\` in `name` NTFS opens as `.gitmodules`.
/// git looks behind a `\` for this file and `.git` only, and by the rules of
/// NTFS alone.
pub(super) fn gitmodules_behind_backslashes(name: &[u8]) -> usize {
    components(name)
        .skip(1)
        .filter(|part| is_ntfs_file(part, b".gitmodules", b"gi7eba"))
        .count()
}

pub(super) fn is_dot_gitattributes(name: &[u8]) -> bool {
    is_file(name, b".gitattributes", b"gi7d29")
}

pub(super) fn is_dot_gitignore(name: &[u8]) -> bool {
    is_file(name, b".gitignore", b"gi250a")
}

pub(super) fn is_dot_mailmap(name: &[u8]) -> bool {
    is_file(name, b".mailmap", b"maba30")
}
