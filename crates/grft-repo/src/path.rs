//! Paths as git holds them: bytes, `/` between components on every
//! platform, converted to and from the OS's own form only at the boundary.
//!
//! git's repository setup works on path strings (it trims a directory off
//! the end of the working directory, or compares one path's start with
//! another's), and its output is those strings, so grft keeps them in the
//! same form and reproduces the same text.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{
    Path,
    PathBuf,
};

/// Whether `b` separates path components: `/`, and on Windows `\` too.
pub const fn is_dir_sep(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// Whether `path` is absolute as git judges it: it starts with a
/// separator, or on Windows with a drive letter, a colon and a separator.
pub fn is_absolute(path: &[u8]) -> bool {
    if path.first().is_some_and(|&b| is_dir_sep(b)) {
        return true;
    }
    let drive = drive_len(path);
    cfg!(windows) && drive > 0 && path.get(drive).is_some_and(|&b| is_dir_sep(b))
}

/// How long the root of `path` is, as git measures it on this platform:
/// [`unix_root_len`] or [`windows_root_len`]. Zero for a relative path.
pub fn root_len(path: &[u8]) -> usize {
    if cfg!(windows) {
        windows_root_len(path)
    } else {
        unix_root_len(path)
    }
}

/// The root's length on Unix: the leading `/`, or nothing.
pub fn unix_root_len(path: &[u8]) -> usize {
    usize::from(path.first() == Some(&b'/'))
}

/// The root's length as Git for Windows measures it, separators being
/// `/` and `\`:
///
/// - a drive (`C:`, or any single character before a colon, as `subst`
///   allows), with the separator after it (`C:/` is 3, `C:x` 2);
/// - a UNC path's `//server/share/`, with the separator after the share
///   if there is one; `//server` alone, with no share, is malformed and 0;
/// - else a leading separator (1), or nothing.
///
/// A `\\?\` path is a UNC path to git, its server `?`: `\\?\C:\x` has
/// the root `\\?\C:\`. ([`from_os`] turns the ones the OS gives into
/// `C:/` and `//server/share` first.)
pub fn windows_root_len(path: &[u8]) -> usize {
    let sep = |i: usize| path.get(i).is_some_and(|&b| b == b'/' || b == b'\\');
    let drive = drive_len(path);
    let mut pos = drive;
    if drive == 0 && sep(0) && sep(1) {
        let Some(server_end) = (2..path.len()).find(|&i| sep(i)) else {
            return 0;
        };
        pos = server_end + 1;
        while pos < path.len() && !sep(pos) {
            pos += 1;
        }
    }
    pos + usize::from(sep(pos))
}

/// The length of a drive prefix, its colon included: one character (up to
/// four bytes of UTF-8) and `:`, or 0.
fn drive_len(path: &[u8]) -> usize {
    let Some(&first) = path.first() else {
        return 0;
    };
    let char_len = if first.is_ascii() {
        1
    } else {
        // The first character's bytes, as many as follow with the high bit
        // set, up to four.
        1 + path[1..]
            .iter()
            .take(3)
            .take_while(|&&b| b & 0x80 != 0)
            .count()
    };
    if path.get(char_len) == Some(&b':') {
        char_len + 1
    } else {
        0
    }
}

/// A path the OS gave, in git's form. Windows separators become `/`, and
/// the `\\?\` prefix `std::fs::canonicalize` adds is dropped (`\\?\UNC\`
/// becoming `//`), so the text is what Git for Windows prints.
pub fn from_os(path: &Path) -> Vec<u8> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if cfg!(windows) {
        let bytes = if let Some(rest) = bytes.strip_prefix(br"\\?\UNC\") {
            [br"\\".as_slice(), rest].concat()
        } else {
            bytes.strip_prefix(br"\\?\").unwrap_or(bytes).to_vec()
        };
        bytes
            .into_iter()
            .map(|b| if b == b'\\' { b'/' } else { b })
            .collect()
    } else {
        bytes.to_vec()
    }
}

/// A path in git's form as the OS takes it.
///
/// On Unix every byte string is a path. On Windows a path is UTF-16, and
/// git's form of one is UTF-8, so bytes that are not UTF-8 name no file
/// there and are an error.
pub fn to_os(path: &[u8]) -> io::Result<Cow<'_, Path>> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(Cow::Borrowed(Path::new(OsStr::from_bytes(path))))
    }
    #[cfg(windows)]
    {
        std::str::from_utf8(path)
            .map(|s| Cow::Borrowed(Path::new(s)))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path is not UTF-8"))
    }
    #[cfg(not(any(unix, windows)))]
    compile_error!("grft-repo converts paths on Unix and Windows only");
}

/// A value the caller gave (a variable, an argument) in git's form, as
/// git takes it: its bytes, unchanged.
pub fn from_arg(value: &OsStr) -> Vec<u8> {
    value.as_encoded_bytes().to_vec()
}

/// A variable that names a path, where git converts it: Git for Windows
/// turns the backslashes into `/` when it expands `~` to `HOME` and when it
/// normalizes the name `GIT_CONFIG_SYSTEM` gives, and elsewhere the bytes
/// are unchanged. Where git uses a variable as it is, `HOME` before
/// `.config/git/config` included, it goes through [`from_arg`].
pub(crate) fn from_path_env(value: &OsStr) -> Vec<u8> {
    forward_slashes(from_arg(value))
}

/// `out` with its backslashes turned into `/` on Windows, where git does so
/// to some of the paths it is given; elsewhere they are part of a name.
pub(crate) fn forward_slashes(mut out: Vec<u8>) -> Vec<u8> {
    if cfg!(windows) {
        for b in &mut out {
            if *b == b'\\' {
                *b = b'/';
            }
        }
    }
    out
}

/// `path` with its `.` and `..` components resolved by text alone, as
/// Windows resolves them before it looks at the disk: the root stays, a
/// `..` drops the component before it (a `..` with none left is kept
/// when the path is relative, and dropped at a root), a trailing
/// separator is kept, and separators are written as `/`.
pub(crate) fn collapse_dots(path: &[u8]) -> Vec<u8> {
    collapse_dots_in(path, root_len(path), is_dir_sep)
}

/// [`collapse_dots`] for a path whose root is `root` bytes long and whose
/// separators are the bytes `is_sep` says, so that Windows paths can be
/// collapsed (and tested) anywhere.
fn collapse_dots_in(path: &[u8], root: usize, is_sep: impl Fn(u8) -> bool) -> Vec<u8> {
    let mut out: Vec<u8> = path[..root]
        .iter()
        .map(|&b| if is_sep(b) { b'/' } else { b })
        .collect();
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in path[root..].split(|&b| is_sep(b)) {
        match part {
            b"" | b"." => {}
            b".." if parts.last().is_some_and(|&last| last != b"..") => {
                parts.pop();
            }
            b".." if root > 0 => {}
            part => parts.push(part),
        }
    }
    out.extend_from_slice(&parts.join(&b'/'));
    if path.last().is_some_and(|&b| is_sep(b)) && out.last() != Some(&b'/') {
        out.push(b'/');
    }
    out
}

/// `path` resolved against the directory `cwd`, which must be absolute:
/// `path` itself when it is absolute, else `cwd/path`.
pub fn join(cwd: &[u8], path: &[u8]) -> Vec<u8> {
    if is_absolute(path) {
        return path.to_vec();
    }
    let mut out = cwd.to_vec();
    if !out.last().is_some_and(|&b| is_dir_sep(b)) {
        out.push(b'/');
    }
    out.extend_from_slice(path);
    out
}

/// How much of a path [`realpath`] lets be missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// Only the last component, as git's strict `realpath` allows. A
    /// separator after it makes it not the last.
    Last,
    /// Any number of trailing components.
    Any,
}

/// How many symbolic links [`realpath`] follows for one path; past it,
/// the path is refused, as by git.
pub const MAX_SYMLINKS: usize = 32;

/// Why a path has no real path. `Display` is git's message.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RealpathError {
    #[error("The empty string is not a valid path")]
    Empty,
    /// A component that is missing where it may not be, or cannot be
    /// looked at. `path` is the path up to and including it.
    #[error("Invalid path '{}': {}", display(.path), os_error_message(.source))]
    Invalid { path: Vec<u8>, source: io::Error },
    /// A symbolic link that cannot be read, by the path up to it.
    #[error("Invalid symlink '{}': {}", display(.path), os_error_message(.source))]
    Symlink { path: Vec<u8>, source: io::Error },
    /// More than [`MAX_SYMLINKS`] links, naming the path asked for.
    #[error("More than {MAX_SYMLINKS} nested symlinks on path '{}'", display(.0))]
    TooManySymlinks(Vec<u8>),
}

/// `path`, resolved against `cwd` (which must be a real path), with every
/// symbolic link, `.` and `..` resolved, component by component, as git's
/// `realpath` resolves it. Missing components at the end are kept as
/// written, as many as `missing` allows; a symbolic link to something
/// missing resolves to its target.
pub fn realpath(cwd: &[u8], path: &[u8], missing: Missing) -> Result<Vec<u8>, RealpathError> {
    if path.is_empty() {
        return Err(RealpathError::Empty);
    }
    let (mut out, mut todo) = if is_absolute(path) {
        let out = Resolved::root_of(path);
        let rest = path[out.root..].to_vec();
        (out, rest)
    } else {
        (Resolved::at(cwd), path.to_vec())
    };
    // `todo[pos..]` is what is still to walk: the input, and in place of
    // each link met, its target followed by what came after the link.
    let mut pos = 0;
    let mut links = 0;
    loop {
        while todo.get(pos).is_some_and(|&b| is_dir_sep(b)) {
            pos += 1;
        }
        if pos == todo.len() {
            return Ok(long_form(out.path));
        }
        let end = todo[pos..]
            .iter()
            .position(|&b| is_dir_sep(b))
            .map_or(todo.len(), |i| pos + i);
        let name = &todo[pos..end];
        // Nothing at all after the name, not even a separator.
        let is_last = end == todo.len();
        match name {
            b"." => {
                pos = end;
                continue;
            }
            b".." => {
                out.pop();
                pos = end;
                continue;
            }
            _ => {}
        }
        out.push(name);
        let os = to_os(&out.path).map_err(|source| RealpathError::Invalid {
            path: out.path.clone(),
            source,
        })?;
        let meta = match fs::symlink_metadata(&os) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let kept = match missing {
                    Missing::Any => true,
                    Missing::Last => is_last,
                };
                if !kept {
                    return Err(RealpathError::Invalid {
                        path: out.path,
                        source: e,
                    });
                }
                pos = end;
                continue;
            }
            Err(source) => {
                return Err(RealpathError::Invalid {
                    path: out.path,
                    source,
                });
            }
        };
        if !meta.file_type().is_symlink() {
            pos = end;
            continue;
        }
        // git still follows a link when exactly MAX_SYMLINKS came before
        // it, and refuses the one after.
        if links > MAX_SYMLINKS {
            return Err(RealpathError::TooManySymlinks(path.to_vec()));
        }
        links += 1;
        let target = fs::read_link(&os).map_err(|source| RealpathError::Symlink {
            path: out.path.clone(),
            source,
        })?;
        let target = from_os(&target);
        let skip = if is_absolute(&target) {
            out = Resolved::root_of(&target);
            out.root
        } else {
            // A relative target is read from the directory holding the link.
            out.pop();
            0
        };
        let mut next = target[skip..].to_vec();
        next.extend_from_slice(&todo[end..]);
        todo = next;
        pos = 0;
    }
}

/// The path [`realpath`] has resolved so far: a root that is never left,
/// then real components joined by `/`.
struct Resolved {
    path: Vec<u8>,
    root: usize,
}

impl Resolved {
    /// The root of the absolute `path`, its separators written as `/`;
    /// `root` is its length in `path` too.
    fn root_of(path: &[u8]) -> Self {
        let root = root_len(path);
        let path = path[..root]
            .iter()
            .map(|&b| if is_dir_sep(b) { b'/' } else { b })
            .collect();
        Self { path, root }
    }

    /// The directory `cwd`, a real path already, without trailing
    /// separators past its root.
    fn at(cwd: &[u8]) -> Self {
        let root = root_len(cwd);
        let mut len = cwd.len();
        while len > root && is_dir_sep(cwd[len - 1]) {
            len -= 1;
        }
        Self {
            path: cwd[..len].to_vec(),
            root,
        }
    }

    fn push(&mut self, name: &[u8]) {
        if self.path.last().is_some_and(|&b| !is_dir_sep(b)) {
            self.path.push(b'/');
        }
        self.path.extend_from_slice(name);
    }

    /// Drops the last component; at the root, nothing.
    fn pop(&mut self) {
        let below_root = &self.path[self.root..];
        let cut = below_root
            .iter()
            .rposition(|&b| is_dir_sep(b))
            .map_or(self.root, |i| self.root + i);
        self.path.truncate(cut);
    }
}

/// Where the part of `subdir` below `dir` starts when `subdir` is `dir`
/// or inside it: `subdir`'s length when they are the same, else the index
/// just past the separator after `dir`. `None` when `subdir` is outside.
/// Both are compared as written, component by component.
pub fn dir_inside_of(subdir: &[u8], dir: &[u8]) -> Option<usize> {
    let rest = subdir.strip_prefix(dir)?;
    if rest.is_empty() {
        Some(subdir.len())
    } else if dir.last().is_some_and(|&b| is_dir_sep(b)) {
        Some(dir.len())
    } else if is_dir_sep(rest[0]) {
        Some(dir.len() + 1)
    } else {
        None
    }
}

/// `path` as seen from the directory `base`, as git's `relative_path`
/// gives it: unchanged when either is empty or they do not share a kind of
/// root (one absolute and the other not, or two Windows drives); else the
/// `../` steps out of what `base` has beyond the components they share,
/// then the rest of `path`, or `./` when that comes to nothing.
pub fn relative_path(path: &[u8], base: &[u8]) -> Vec<u8> {
    if path.is_empty() {
        return b"./".to_vec();
    }
    if base.is_empty() || !same_root(path, base) {
        return path.to_vec();
    }
    let path_parts = components(path);
    let base_parts = components(base);
    let shared = path_parts
        .iter()
        .zip(&base_parts)
        .take_while(|((a, _), (b, _))| a == b)
        .count();
    let mut out = Vec::new();
    for _ in shared..base_parts.len() {
        out.extend_from_slice(b"../");
    }
    match path_parts.get(shared) {
        Some(&(_, start)) => out.extend_from_slice(&path[start..]),
        None if out.is_empty() => out.extend_from_slice(b"./"),
        None => {}
    }
    out
}

/// Whether two paths have the same kind of root: both relative, or both
/// absolute (on the same drive, on Windows, in either case).
fn same_root(a: &[u8], b: &[u8]) -> bool {
    match (is_absolute(a), is_absolute(b)) {
        (false, false) => true,
        (true, true) => {
            let drive = |p: &[u8]| {
                let len = drive_len(p);
                (cfg!(windows) && len > 0).then(|| p[..len].to_ascii_lowercase())
            };
            drive(a) == drive(b)
        }
        _ => false,
    }
}

/// A path's components after its root, each with where it starts. Runs
/// of separators split as one, and a drive letter (`C:`) is not one.
fn components(path: &[u8]) -> Vec<(&[u8], usize)> {
    let root = root_len(path);
    let mut out = Vec::new();
    let mut start = root;
    for i in root..=path.len() {
        if i == path.len() || is_dir_sep(path[i]) {
            if i > start {
                out.push((&path[start..i], start));
            }
            start = i + 1;
        }
    }
    out
}

/// `path` (resolved) as Git for Windows gives a real path: the part that
/// exists by the name Windows gives it (long names, not `RUNNER~1`, in the
/// case they have on disk), `/` between components. Elsewhere `path` as it
/// is.
fn long_form(path: Vec<u8>) -> Vec<u8> {
    if !cfg!(windows) {
        return path;
    }
    let slashes = |p: &[u8]| -> Vec<u8> {
        p.iter()
            .map(|&b| if b == b'\\' { b'/' } else { b })
            .collect()
    };
    let root = root_len(&path);
    let mut cut = path.len();
    loop {
        let found = to_os(&path[..cut])
            .ok()
            .and_then(|os| fs::canonicalize(os).ok());
        if let Some(real) = found {
            let mut out = from_os(&real);
            out.extend(slashes(&path[cut..]));
            return out;
        }
        match path[..cut].iter().rposition(|&b| is_dir_sep(b)) {
            Some(i) if i >= root => cut = i,
            _ => return slashes(&path),
        }
    }
}

/// What C's `strerror` says for `e`, as git's messages end with it:
/// `No such file or directory` rather than Rust's wording, and without the
/// `(os error N)` Rust adds. On Windows the error is first taken to the C
/// library's error number as Git for Windows takes it, seen in its
/// messages: a name Windows refuses (`ERROR_INVALID_NAME`), a file entered
/// as a directory (`ERROR_DIRECTORY`, as `chdir` or `-C` does; a file in
/// the middle of a path is `ERROR_PATH_NOT_FOUND` instead) and an empty
/// path are all `Invalid argument`.
pub fn os_error_message(e: &io::Error) -> String {
    #[cfg(windows)]
    {
        /// `ERROR_INVALID_NAME` and `ERROR_DIRECTORY`.
        const EINVAL_ERRORS: [i32; 2] = [123, 267];
        let invalid = e
            .raw_os_error()
            .is_some_and(|code| EINVAL_ERRORS.contains(&code))
            || (e.raw_os_error().is_none()
                && e.get_ref().is_none()
                && matches!(
                    e.kind(),
                    io::ErrorKind::NotADirectory | io::ErrorKind::InvalidInput
                ));
        if invalid {
            return "Invalid argument".into();
        }
    }
    // Rust gives `EPERM` the kind of `EACCES`, whose words differ.
    let not_permitted = cfg!(unix) && e.raw_os_error() == Some(1);
    match e.kind() {
        io::ErrorKind::NotFound => "No such file or directory".into(),
        io::ErrorKind::PermissionDenied if !not_permitted => "Permission denied".into(),
        io::ErrorKind::NotADirectory => "Not a directory".into(),
        io::ErrorKind::IsADirectory => "Is a directory".into(),
        _ => {
            let text = e.to_string();
            match text.rfind(" (os error ") {
                Some(i) if text.ends_with(')') => text[..i].to_owned(),
                _ => text,
            }
        }
    }
}

/// A path in git's form, for a message.
pub(crate) fn display(path: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(path)
}

/// `path` resolved against `cwd`, for the OS.
pub(crate) fn os_path(cwd: &[u8], path: &[u8]) -> io::Result<PathBuf> {
    Ok(to_os(&join(cwd, path))?.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_variables_take_forward_slashes_on_windows() {
        let got = from_path_env(OsStr::new("C:\\Users\\x/y"));
        let want: &[u8] = if cfg!(windows) {
            b"C:/Users/x/y"
        } else {
            b"C:\\Users\\x/y"
        };
        assert_eq!(got, want);
    }

    #[test]
    fn dots_collapse_by_text() {
        let unix = |path: &str| {
            collapse_dots_in(path.as_bytes(), unix_root_len(path.as_bytes()), |b| {
                b == b'/'
            })
        };
        for (path, want) in [
            ("/a/b/../c", "/a/c"),
            ("/a/./b/", "/a/b/"),
            ("/a/nope/../*", "/a/*"),
            ("/../a", "/a"),
            ("/a/..", "/"),
            ("a/../../b", "../b"),
            ("a//b", "a/b"),
            ("/", "/"),
        ] {
            assert_eq!(unix(path), want.as_bytes(), "{path}");
        }
        // Windows roots and separators, which are never left.
        let windows = |path: &str| {
            collapse_dots_in(path.as_bytes(), windows_root_len(path.as_bytes()), |b| {
                b == b'/' || b == b'\\'
            })
        };
        for (path, want) in [
            ("C:/a/../b", "C:/b"),
            ("C:/a/../../b", "C:/b"),
            ("C:\\a\\nope\\..\\*", "C:/a/*"),
            ("//server/share/a/../b", "//server/share/b"),
            ("//server/share/..", "//server/share/"),
            ("C:x/../y", "C:y"),
        ] {
            assert_eq!(windows(path), want.as_bytes(), "{path}");
        }
    }

    /// Pinned from what git 2.56.1 gives: `git rev-parse --git-common-dir`
    /// from `a/b/` of a work tree prints `../../.git`.
    #[test]
    fn relative_path_steps_out_of_the_base() {
        assert_eq!(relative_path(b".git", b"a/b/"), b"../../.git");
        assert_eq!(relative_path(b"/r/.git", b"/r/a/"), b"../.git");
        assert_eq!(relative_path(b"/r/.git", b"a/"), b"/r/.git");
        assert_eq!(relative_path(b".git", b""), b".git");
        assert_eq!(relative_path(b"/a/b", b"/a/b"), b"./");
        assert_eq!(relative_path(b"/a/b/c", b"/a/b"), b"c");
        assert_eq!(relative_path(b"/a/bbb/c", b"/a/b"), b"../bbb/c");
        assert_eq!(relative_path(b"/a/b", b"/a/b/c/"), b"../");
        assert_eq!(relative_path(b"", b"/a"), b"./");
    }

    #[test]
    fn dir_inside_of_compares_whole_components() {
        assert_eq!(dir_inside_of(b"/a/b", b"/a/b"), Some(4));
        assert_eq!(dir_inside_of(b"/a/b/c", b"/a/b"), Some(5));
        assert_eq!(dir_inside_of(b"/a/bc", b"/a/b"), None);
        assert_eq!(dir_inside_of(b"/a/b", b"/"), Some(1));
        assert_eq!(dir_inside_of(b"/a", b"/a/b"), None);
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_missing_last_component_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        let got = realpath(&real, b"nope", Missing::Last).unwrap();
        assert_eq!(got, [&real[..], b"/nope"].concat());
        assert!(realpath(&real, b"a/b", Missing::Last).is_err());
        let got = realpath(&real, b"a/b", Missing::Any).unwrap();
        assert_eq!(got, [&real[..], b"/a/b"].concat());
    }

    /// git 2.56.1: `GIT_WORK_TREE=<dir>/missing/` is `Invalid path
    /// '<dir>/missing'`, and `<dir>/nope/a/b` names `<dir>/nope`.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn the_error_names_the_path_up_to_the_failing_component() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        let err = realpath(&real, b"missing/", Missing::Last).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "Invalid path '{}/missing': No such file or directory",
                display(&real)
            )
        );
        let err = realpath(&real, b"nope/a/b", Missing::Last).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "Invalid path '{}/nope': No such file or directory",
                display(&real)
            )
        );
        assert!(matches!(
            realpath(&real, b"", Missing::Any),
            Err(RealpathError::Empty)
        ));
    }

    /// git 2.56.1 resolves a work tree through a link to a missing
    /// directory to the link's target.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_dangling_link_resolves_to_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        std::os::unix::fs::symlink("target-missing", dir.path().join("dl")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("dl"), dir.path().join("dl2")).unwrap();
        let want = [&real[..], b"/target-missing"].concat();
        assert_eq!(realpath(&real, b"dl", Missing::Last).unwrap(), want);
        assert_eq!(realpath(&real, b"dl2", Missing::Last).unwrap(), want);
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_link_loop_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        std::os::unix::fs::symlink("loop", dir.path().join("loop")).unwrap();
        let err = realpath(&real, b"loop", Missing::Last).unwrap_err();
        assert_eq!(
            err.to_string(),
            "More than 32 nested symlinks on path 'loop'"
        );
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn dot_dot_is_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        fs::create_dir(dir.path().join("x")).unwrap();
        assert_eq!(
            realpath(&real, b"x/../x/", Missing::Last).unwrap(),
            [&real[..], b"/x"].concat()
        );
    }

    /// `dir/l1 -> l2 -> ... -> lN -> target`.
    #[cfg(unix)]
    fn link_chain(dir: &Path, n: usize, target: &Path) {
        fs::create_dir(dir).unwrap();
        for i in 1..n {
            std::os::unix::fs::symlink(format!("l{}", i + 1), dir.join(format!("l{i}"))).unwrap();
        }
        std::os::unix::fs::symlink(target, dir.join(format!("l{n}"))).unwrap();
    }

    /// git 2.56.1, through `GIT_WORK_TREE`: a chain of 33 links to a
    /// directory resolves and one of 34 is refused, also when the links
    /// are spread over components (17 then 16 resolves, 17 then 17 does
    /// not), naming the path as given.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn the_thirty_fourth_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        // The links name real paths: the temporary directory may be under
        // a link itself (macOS's `/var`), which would cost every absolute
        // target one link more than the chain has.
        let root = fs::canonicalize(dir.path()).unwrap();
        let real = from_os(&root);
        let d = root.join("d");
        fs::create_dir(&d).unwrap();
        let want = [&real[..], b"/d"].concat();
        link_chain(&root.join("c33"), 33, &d);
        link_chain(&root.join("c34"), 34, &d);
        assert_eq!(realpath(&real, b"c33/l1", Missing::Last).unwrap(), want);
        let err = realpath(&real, b"c34/l1", Missing::Last).unwrap_err();
        assert_eq!(
            err.to_string(),
            "More than 32 nested symlinks on path 'c34/l1'"
        );
        link_chain(&root.join("s17"), 17, &root.join("t17"));
        link_chain(&root.join("t17"), 17, &d);
        link_chain(&root.join("s16"), 17, &root.join("t16"));
        link_chain(&root.join("t16"), 16, &d);
        assert_eq!(realpath(&real, b"s16/l1/l1", Missing::Last).unwrap(), want);
        assert!(matches!(
            realpath(&real, b"s17/l1/l1", Missing::Last),
            Err(RealpathError::TooManySymlinks(p)) if p == b"s17/l1/l1"
        ));
    }

    /// git 2.56.1: `GIT_WORK_TREE=f/x` and `f/x/y`, `f` a file, are
    /// `Invalid path '<dir>/f/x': Not a directory`; `f/` and `f/.` are
    /// `f`, and `f/..` the directory holding it.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_file_with_more_after_it_is_not_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        fs::write(dir.path().join("f"), "").unwrap();
        std::os::unix::fs::symlink("f", dir.path().join("lf")).unwrap();
        let want = format!("Invalid path '{}/f/x': Not a directory", display(&real));
        for input in [&b"f/x"[..], b"f/x/y", b"lf/x"] {
            for missing in [Missing::Last, Missing::Any] {
                let err = realpath(&real, input, missing).unwrap_err();
                assert_eq!(err.to_string(), want);
            }
        }
        let file = [&real[..], b"/f"].concat();
        assert_eq!(realpath(&real, b"f/", Missing::Last).unwrap(), file);
        assert_eq!(realpath(&real, b"f/.", Missing::Last).unwrap(), file);
        assert_eq!(realpath(&real, b"f/..", Missing::Last).unwrap(), real);
    }

    /// git 2.56.1: in a directory `u` without search permission,
    /// `GIT_WORK_TREE=u/x` (existing or not) and `u/x/y` are `Invalid
    /// path '<dir>/u/x': Permission denied`; `u` itself and `u/..`
    /// resolve.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn an_unsearchable_directory_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        let u = dir.path().join("u");
        fs::create_dir_all(u.join("in")).unwrap();
        fs::set_permissions(&u, fs::Permissions::from_mode(0o000)).unwrap();
        // Root searches every directory; nothing to see then.
        if fs::symlink_metadata(u.join("in")).is_ok() {
            fs::set_permissions(&u, fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let results: Vec<_> = [&b"u/x"[..], b"u/in", b"u/x/y", b"u", b"u/.."]
            .into_iter()
            .map(|input| realpath(&real, input, Missing::Last).map_err(|e| e.to_string()))
            .collect();
        let any = realpath(&real, b"u/x", Missing::Any).map_err(|e| e.to_string());
        fs::set_permissions(&u, fs::Permissions::from_mode(0o755)).unwrap();
        let denied = |name: &str| {
            Err(format!(
                "Invalid path '{}/u/{name}': Permission denied",
                display(&real)
            ))
        };
        assert_eq!(results[0], denied("x"));
        assert_eq!(results[1], denied("in"));
        assert_eq!(results[2], denied("x"));
        assert_eq!(results[3], Ok([&real[..], b"/u"].concat()));
        assert_eq!(results[4], Ok(real.clone()));
        assert_eq!(any, denied("x"));
    }

    /// git 2.56.1's lenient form (`git rev-parse --path-format=absolute
    /// --git-path <p>`): after a missing component, `.` and `..` still
    /// apply, a link `..` comes back to is followed, and a component under
    /// a missing one is kept as written. The strict form refuses the
    /// missing component whatever follows it (`nope/.`, `nope/..`).
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn missing_any_keeps_resolving_dot_dot() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        fs::create_dir(dir.path().join("d")).unwrap();
        std::os::unix::fs::symlink("d", dir.path().join("lk")).unwrap();
        let at = |rest: &[u8]| [&real[..], rest].concat();
        let any = |input: &[u8]| realpath(&real, input, Missing::Any).unwrap();
        assert_eq!(any(b"nope/../x"), at(b"/x"));
        assert_eq!(any(b"a/./b/../c"), at(b"/a/c"));
        assert_eq!(any(b"nope/../lk"), at(b"/d"));
        assert_eq!(any(b"nope/lk/x"), at(b"/nope/lk/x"));
        assert_eq!(any(b"nope/x/../../d/"), at(b"/d"));
        let missing = format!(
            "Invalid path '{}/nope': No such file or directory",
            display(&real)
        );
        for input in [&b"nope/."[..], b"nope/..", b"nope/../d"] {
            let err = realpath(&real, input, Missing::Last).unwrap_err();
            assert_eq!(err.to_string(), missing);
        }
    }

    /// git 2.56.1: `GIT_WORK_TREE=dl/`, `dl -> nowhere`, is `Invalid path
    /// '<dir>/nowhere'`: the separator after the link follows its target.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_separator_after_a_dangling_link_refuses_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = from_os(&fs::canonicalize(dir.path()).unwrap());
        std::os::unix::fs::symlink("nowhere", dir.path().join("dl")).unwrap();
        let want = format!(
            "Invalid path '{}/nowhere': No such file or directory",
            display(&real)
        );
        for input in [&b"dl/"[..], b"dl/x"] {
            let err = realpath(&real, input, Missing::Last).unwrap_err();
            assert_eq!(err.to_string(), want);
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn os_errors_read_as_strerror() {
        let e = fs::metadata("/definitely/not/here").unwrap_err();
        assert_eq!(os_error_message(&e), "No such file or directory");
        assert_eq!(os_error_message(&io::Error::other("odd")), "odd");
    }

    /// Pure path logic, so checked on every platform.
    #[test]
    fn windows_roots() {
        assert_eq!(windows_root_len(b"C:/x"), 3);
        assert_eq!(windows_root_len(br"C:\x"), 3);
        assert_eq!(windows_root_len(b"C:x"), 2);
        assert_eq!(windows_root_len(b"C:"), 2);
        assert_eq!(windows_root_len(b"//server/share/x"), 15);
        assert_eq!(windows_root_len(br"\\server\share\x"), 15);
        assert_eq!(windows_root_len(b"//server/share"), 14);
        assert_eq!(windows_root_len(b"//server"), 0);
        assert_eq!(windows_root_len(br"\\?\C:\x"), 7);
        assert_eq!(windows_root_len(br"\\?\UNC\server\share"), 8);
        assert_eq!(windows_root_len(b"/x"), 1);
        assert_eq!(windows_root_len(b"x/y"), 0);
        assert_eq!(windows_root_len("\u{58d}:/x".as_bytes()), 4);
        assert_eq!(windows_root_len(b""), 0);
    }

    #[test]
    fn unix_roots() {
        assert_eq!(unix_root_len(b"/x"), 1);
        assert_eq!(unix_root_len(b"//server/share"), 1);
        assert_eq!(unix_root_len(b"C:/x"), 0);
        assert_eq!(unix_root_len(b"x"), 0);
    }

    #[test]
    fn absolute_paths() {
        assert!(is_absolute(b"/x"));
        assert!(!is_absolute(b"x"));
        assert!(!is_absolute(b""));
        assert_eq!(cfg!(windows), is_absolute(b"C:/x"));
    }
}
