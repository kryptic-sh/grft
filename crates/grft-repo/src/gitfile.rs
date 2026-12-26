//! The small files that point a repository elsewhere: a gitfile (`.git` as
//! a file holding `gitdir: <path>`, as `git init --separate-git-dir` and
//! submodules write it) and a linked worktree's `commondir`.

use std::fs;
use std::io::{
    self,
    Read,
};

use crate::layout;
use crate::path::{
    self,
    Missing,
};

/// The largest gitfile git reads: anything bigger is no gitfile.
pub const GITFILE_MAX: u64 = 1 << 20;

/// What a gitfile's bytes say, or why they say nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GitfileSyntax {
    /// The file does not start with `gitdir: `.
    #[error("the file does not start with 'gitdir: '")]
    InvalidFormat,
    /// `gitdir: ` with no path after it.
    #[error("the file names no path")]
    NoPath,
}

/// What a gitfile starts with.
const GITFILE_PREFIX: &[u8] = b"gitdir: ";

/// `data` without the line endings (`\n` and `\r`, in any mix) at its end.
fn without_line_endings(data: &[u8]) -> &[u8] {
    let kept = data
        .iter()
        .rposition(|&b| b != b'\n' && b != b'\r')
        .map_or(0, |last| last + 1);
    &data[..kept]
}

/// `data` up to its first NUL, as C reads a string.
fn up_to_nul(data: &[u8]) -> &[u8] {
    data.split(|&b| b == 0).next().unwrap_or_default()
}

/// The path a gitfile's contents name: what follows `gitdir: `, without
/// the line endings (`\n` and `\r`) at the end. git reads the path as a C
/// string, so it ends at a NUL.
pub fn parse_gitfile(data: &[u8]) -> Result<&[u8], GitfileSyntax> {
    let rest = data
        .strip_prefix(GITFILE_PREFIX)
        .ok_or(GitfileSyntax::InvalidFormat)?;
    let named = without_line_endings(rest);
    if named.is_empty() {
        return Err(GitfileSyntax::NoPath);
    }
    Ok(up_to_nul(named))
}

/// The path a `commondir` file's contents name: everything but the line
/// endings at the end, up to a NUL as git reads it.
pub fn parse_commondir(data: &[u8]) -> &[u8] {
    up_to_nul(without_line_endings(data))
}

/// Why `.git` (or a path given as a git dir) is not a gitfile naming a
/// repository. `Missing`, `IsADirectory`, `NotAFile` and `StatFailed` are
/// not errors where git looks for a gitfile: it moves on.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GitfileError {
    #[error("no such file")]
    Missing,
    #[error("a directory")]
    IsADirectory,
    #[error("not a regular file")]
    NotAFile,
    #[error("cannot stat: {}", path::os_error_message(.0))]
    StatFailed(io::Error),
    #[error("cannot open: {}", path::os_error_message(.0))]
    OpenFailed(io::Error),
    #[error("too large")]
    TooLarge,
    #[error("cannot read")]
    ReadFailed,
    #[error("{0}")]
    Syntax(GitfileSyntax),
    #[error("not a repository")]
    NotARepository,
    /// What the gitfile names has a `commondir` that cannot be read.
    #[error(transparent)]
    CommonDir(#[from] layout::CommonDirError),
    /// The path named resolves to nothing.
    #[error(transparent)]
    Realpath(#[from] path::RealpathError),
}

/// The repository the gitfile at `file` (resolved against `cwd`) points
/// to, by its real path. A relative path in it is relative to the
/// directory holding the gitfile. `overrides` are the variables that
/// change what counts as a repository.
pub fn read_gitfile(
    cwd: &[u8],
    file: &[u8],
    overrides: &layout::Overrides,
) -> Result<Vec<u8>, GitfileError> {
    let data = gitfile_bytes(cwd, file)?;
    let named = parse_gitfile(&data).map_err(GitfileError::Syntax)?;
    let target = if path::is_absolute(named) {
        named.to_vec()
    } else {
        [holding_dir(file), named].concat()
    };
    if !layout::is_git_directory(cwd, &target, overrides)? {
        return Err(GitfileError::NotARepository);
    }
    Ok(path::realpath(cwd, &target, Missing::Last)?)
}

/// The bytes of the regular file `file`, at most [`GITFILE_MAX`] of them.
fn gitfile_bytes(cwd: &[u8], file: &[u8]) -> Result<Vec<u8>, GitfileError> {
    let os = path::os_path(cwd, file).map_err(GitfileError::StatFailed)?;
    let meta = match fs::metadata(&os) {
        Ok(meta) => meta,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(GitfileError::Missing);
        }
        Err(e) => return Err(GitfileError::StatFailed(e)),
    };
    if meta.is_dir() {
        return Err(GitfileError::IsADirectory);
    }
    if !meta.is_file() {
        return Err(GitfileError::NotAFile);
    }
    if meta.len() > GITFILE_MAX {
        return Err(GitfileError::TooLarge);
    }
    let mut data = Vec::new();
    fs::File::open(&os)
        .map_err(GitfileError::OpenFailed)?
        .take(GITFILE_MAX + 1)
        .read_to_end(&mut data)
        .map_err(|_| GitfileError::ReadFailed)?;
    // git reads exactly the size it saw; a file that changed under it
    // reads short.
    if u64::try_from(data.len()).ok() != Some(meta.len()) {
        return Err(GitfileError::ReadFailed);
    }
    Ok(data)
}

/// The directory part of `file`, with its separator: `a/b/` for `a/b/.git`,
/// nothing for `.git`.
fn holding_dir(file: &[u8]) -> &[u8] {
    file.iter()
        .rposition(|&b| path::is_dir_sep(b))
        .map_or(&file[..0], |sep| &file[..=sep])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gitfile_names_its_path() {
        assert_eq!(parse_gitfile(b"gitdir: ../x/.git\n"), Ok(&b"../x/.git"[..]));
        assert_eq!(parse_gitfile(b"gitdir: /a\r\n\n"), Ok(&b"/a"[..]));
        assert_eq!(parse_gitfile(b"gitdir: a b "), Ok(&b"a b "[..]));
        assert_eq!(parse_gitfile(b"gitdir: a\0b"), Ok(&b"a"[..]));
    }

    #[test]
    fn a_gitfile_without_a_path_is_refused() {
        assert_eq!(parse_gitfile(b"gitdir: "), Err(GitfileSyntax::NoPath));
        assert_eq!(parse_gitfile(b"gitdir: \n\r"), Err(GitfileSyntax::NoPath));
        assert_eq!(
            parse_gitfile(b"gitdir:x"),
            Err(GitfileSyntax::InvalidFormat)
        );
        assert_eq!(parse_gitfile(b""), Err(GitfileSyntax::InvalidFormat));
        assert_eq!(
            parse_gitfile(b"GITDIR: x"),
            Err(GitfileSyntax::InvalidFormat)
        );
    }

    #[test]
    fn commondir_loses_its_line_endings() {
        assert_eq!(parse_commondir(b"../..\n"), b"../..");
        assert_eq!(parse_commondir(b"\r\n"), b"");
        assert_eq!(parse_commondir(b"/x\r"), b"/x");
    }
}
