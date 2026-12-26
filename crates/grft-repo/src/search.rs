//! Where the git dir is: the one `GIT_DIR` names, else the first found
//! looking upward from the working directory, stopping at a ceiling, the
//! root, or another filesystem.

use std::fs;
use std::io;

use crate::discover::{
    DOT_GIT,
    DiscoverError,
    GIT_DIR_MAX,
    Options,
    vars,
};
use crate::gitfile::{
    self,
    GitfileError,
    GitfileSyntax,
};
use crate::layout;
use crate::path::{
    self,
    Missing,
};

/// How the git dir was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// `GIT_DIR` named it (or a gitfile it named).
    Variable,
    /// `.git`, a directory, in [`Location::dir`].
    DotGit,
    /// `.git`, a gitfile, in [`Location::dir`].
    Gitfile,
    /// [`Location::dir`] is the git dir itself.
    ItSelf,
}

/// The git dir found, before the repository is read.
#[derive(Debug)]
pub struct Location {
    pub found: Found,
    /// The directory it was found from: the one holding `.git`, the git
    /// dir itself, or the working directory for `GIT_DIR`.
    pub dir: Vec<u8>,
    /// The git dir as git holds it, relative to `dir`: `.git`, `.`, a
    /// gitfile's target (absolute), or `GIT_DIR` as given.
    pub git_dir: Vec<u8>,
}

/// Find the git dir `opts` lead to from `start`, the working directory's
/// real path.
pub fn locate(opts: &Options, start: &[u8]) -> Result<Location, DiscoverError> {
    match &opts.git_dir {
        Some(git_dir) => named(opts, start, git_dir),
        None => search(opts, start),
    }
}

/// The git dir `GIT_DIR` names: a gitfile's target, or the directory.
fn named(opts: &Options, start: &[u8], given: &[u8]) -> Result<Location, DiscoverError> {
    let location = |git_dir| Location {
        found: Found::Variable,
        dir: start.to_vec(),
        git_dir,
    };
    if given.len() > GIT_DIR_MAX {
        return Err(DiscoverError::GitDirTooBig);
    }
    if given.is_empty() {
        return Err(DiscoverError::NotAGitDir(Vec::new()));
    }
    match gitfile::read_gitfile(start, given, &opts.overrides) {
        Ok(target) => return Ok(location(target)),
        Err(
            GitfileError::Missing
            | GitfileError::IsADirectory
            | GitfileError::NotAFile
            | GitfileError::StatFailed(_),
        ) => {}
        Err(e) => return Err(gitfile_error(e, given)),
    }
    if layout::is_git_directory(start, given, &opts.overrides)? {
        Ok(location(given.to_vec()))
    } else {
        Err(DiscoverError::NotAGitDir(given.to_vec()))
    }
}

/// The message git dies with for the gitfile `file` it cannot use.
fn gitfile_error(e: GitfileError, file: &[u8]) -> DiscoverError {
    let file = file.to_vec();
    match e {
        GitfileError::OpenFailed(source) => DiscoverError::GitfileOpen { path: file, source },
        GitfileError::TooLarge => DiscoverError::GitfileTooLarge(file),
        GitfileError::ReadFailed => DiscoverError::GitfileRead(file),
        GitfileError::Syntax(GitfileSyntax::NoPath) => DiscoverError::GitfileNoPath(file),
        GitfileError::Syntax(_) => DiscoverError::GitfileFormat(file),
        GitfileError::CommonDir(e) => DiscoverError::CommonDir(e),
        GitfileError::Realpath(e) => DiscoverError::Realpath(e),
        // Not gitfiles at all; callers look at these paths another way
        // before they get here.
        GitfileError::NotARepository
        | GitfileError::Missing
        | GitfileError::IsADirectory
        | GitfileError::NotAFile
        | GitfileError::StatFailed(_) => DiscoverError::GitfileNotARepository(file),
    }
}

/// What `.git` in a directory is.
enum DotGitKind {
    Absent,
    Directory,
    File,
}

/// Look in each directory from `start` up for a git dir.
fn search(opts: &Options, start: &[u8]) -> Result<Location, DiscoverError> {
    let ceilings = opts
        .ceiling_directories
        .as_deref()
        .map(ceilings)
        .unwrap_or_default();
    // Directories no longer than the deepest ceiling above the start are
    // never looked in.
    let floor = longest_ceiling(start, &ceilings);
    if let Some(bad) = opts.bad_boolean(vars::GIT_DISCOVERY_ACROSS_FILESYSTEM) {
        return Err(bad);
    }
    // The filesystem each directory is on, when the search stops at
    // another one.
    let start_device = if opts.across_filesystem {
        None
    } else {
        Some(device(start)?)
    };
    let mut dir = start.to_vec();
    loop {
        if let Some(location) = look_in(opts, start, &dir)? {
            return Ok(location);
        }
        let Some(parent) = parent(&dir) else {
            return Err(DiscoverError::NotARepository);
        };
        if floor.is_some_and(|floor| trimmed_len(&parent) <= floor) {
            return Err(DiscoverError::NotARepository);
        }
        if let Some(start_device) = start_device
            && device(&parent)? != start_device
        {
            return Err(DiscoverError::MountPoint(parent));
        }
        dir = parent;
    }
}

/// The git dir in `dir`, if there is one: `.git` as a gitfile or a
/// directory, else `dir` itself.
fn look_in(opts: &Options, start: &[u8], dir: &[u8]) -> Result<Option<Location>, DiscoverError> {
    let dot_git = path::join(dir, DOT_GIT);
    let at = |found, git_dir: Vec<u8>| Location {
        found,
        dir: dir.to_vec(),
        git_dir,
    };
    match dot_git_kind(&dot_git)? {
        DotGitKind::File => {
            return match gitfile::read_gitfile(start, &dot_git, &opts.overrides) {
                Ok(target) => Ok(Some(at(Found::Gitfile, target))),
                Err(e) => Err(gitfile_error(e, &dot_git)),
            };
        }
        DotGitKind::Directory => {
            if layout::is_git_directory(start, &dot_git, &opts.overrides)? {
                return Ok(Some(at(Found::DotGit, DOT_GIT.to_vec())));
            }
        }
        DotGitKind::Absent => {}
    }
    if layout::is_git_directory(start, dir, &opts.overrides)? {
        return Ok(Some(at(Found::ItSelf, b".".to_vec())));
    }
    Ok(None)
}

/// What the `.git` at `dot_git` is, following links.
fn dot_git_kind(dot_git: &[u8]) -> Result<DotGitKind, DiscoverError> {
    let os = path::to_os(dot_git).map_err(|source| DiscoverError::InvalidPath {
        path: dot_git.to_vec(),
        source,
    })?;
    match fs::metadata(&os) {
        Ok(meta) if meta.is_dir() => Ok(DotGitKind::Directory),
        Ok(meta) if meta.is_file() => Ok(DotGitKind::File),
        Ok(_) => Err(DiscoverError::NotARegularFile(dot_git.to_vec())),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(DotGitKind::Absent)
        }
        Err(_) => Err(DiscoverError::ErrorReading(dot_git.to_vec())),
    }
}

/// The directory above `dir`, a real path; `None` at the root.
fn parent(dir: &[u8]) -> Option<Vec<u8>> {
    let root = path::root_len(dir);
    let trimmed = trimmed_len(dir).max(root);
    if trimmed <= root {
        return None;
    }
    let last_sep = dir[root..trimmed]
        .iter()
        .rposition(|&b| path::is_dir_sep(b))
        .map(|i| root + i);
    Some(match last_sep {
        Some(sep) => dir[..sep].to_vec(),
        None => dir[..root].to_vec(),
    })
}

/// The length of `dir` without the separators at its end (the root's
/// included: `/` is 0).
fn trimmed_len(dir: &[u8]) -> usize {
    dir.iter()
        .rposition(|&b| !path::is_dir_sep(b))
        .map_or(0, |last| last + 1)
}

/// The filesystem `dir` is on, as git tells filesystems apart: a
/// directory that cannot be looked at is git's `failed to stat`. Git for
/// Windows reports one device for every file, so there the search never
/// stops for a boundary (but still fails to stat as git does).
fn device(dir: &[u8]) -> Result<u64, DiscoverError> {
    let stat = |source| DiscoverError::Stat {
        path: dir.to_vec(),
        source,
    };
    let os = path::to_os(dir).map_err(stat)?;
    let meta = fs::metadata(os).map_err(stat)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(meta.dev())
    }
    #[cfg(windows)]
    {
        let _ = meta;
        Ok(0)
    }
    #[cfg(not(any(unix, windows)))]
    compile_error!("grft-repo tells filesystems apart on Unix and Windows only");
}

/// The separator between `GIT_CEILING_DIRECTORIES` entries, as between
/// `PATH`'s.
const CEILING_SEPARATOR: u8 = if cfg!(windows) { b';' } else { b':' };

/// The usable entries of a `GIT_CEILING_DIRECTORIES` value: absolute
/// paths only, each by its real path (an entry that does not resolve is
/// dropped) until an empty entry, after which entries are kept as written.
pub fn ceilings(list: &[u8]) -> Vec<Vec<u8>> {
    let mut resolve = true;
    let mut out = Vec::new();
    for entry in list.split(|&b| b == CEILING_SEPARATOR) {
        if entry.is_empty() {
            resolve = false;
            continue;
        }
        if !path::is_absolute(entry) {
            continue;
        }
        if !resolve {
            out.push(entry.to_vec());
        } else if let Ok(real) = path::realpath(b"", entry, Missing::Last) {
            // An absolute entry resolves without a working directory.
            out.push(real);
        }
    }
    out
}

/// The length of the longest of `ceilings` that is a directory above
/// `dir` (not `dir` itself), without its trailing separator: 0 for the
/// root. `None` when none is.
pub fn longest_ceiling(dir: &[u8], ceilings: &[Vec<u8>]) -> Option<usize> {
    ceilings
        .iter()
        .filter_map(|ceiling| {
            let len = trimmed_len(ceiling);
            let above = dir.len() > len
                && dir.starts_with(&ceiling[..len])
                && path::is_dir_sep(dir[len])
                && trimmed_len(dir) > len;
            above.then_some(len)
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn ceilings_are_absolute_and_real_until_an_empty_entry() {
        let dir = tempfile::tempdir().unwrap();
        let real = path::from_os(&fs::canonicalize(dir.path()).unwrap());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        let link = path::from_os(&link);
        let list = [&link[..], b":rel::", &link[..]].concat();
        assert_eq!(ceilings(&list), [real, link]);
    }

    #[test]
    fn a_ceiling_is_above_the_directory_never_the_directory() {
        let c = |s: &str| vec![s.as_bytes().to_vec()];
        assert_eq!(longest_ceiling(b"/a/b", &c("/a")), Some(2));
        assert_eq!(longest_ceiling(b"/a/b", &c("/a/")), Some(2));
        assert_eq!(longest_ceiling(b"/a", &c("/a")), None);
        assert_eq!(longest_ceiling(b"/ab", &c("/a")), None);
        assert_eq!(longest_ceiling(b"/a", &c("/")), Some(0));
        assert_eq!(longest_ceiling(b"/", &c("/")), None);
        let both = vec![b"/a".to_vec(), b"/a/b".to_vec()];
        assert_eq!(longest_ceiling(b"/a/b/c", &both), Some(4));
    }
}
