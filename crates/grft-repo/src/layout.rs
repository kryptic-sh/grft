//! What a git directory looks like on disk, as git recognizes one.

use std::fs;
use std::io::{
    self,
    Read,
};

use crate::gitfile;
use crate::path::{
    self,
    Missing,
};
use crate::user;

/// The variables that move parts of a repository: `GIT_COMMON_DIR` and
/// `GIT_OBJECT_DIRECTORY`, which change what git takes for a repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    /// `GIT_COMMON_DIR`: the common directory, for every git dir.
    pub common_dir: Option<Vec<u8>>,
    /// `GIT_OBJECT_DIRECTORY`: the object directory, for every git dir.
    pub object_directory: Option<Vec<u8>>,
}

/// Why the common directory could not be found.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CommonDirError {
    /// `commondir` exists and is empty or unreadable. For an empty file
    /// git reports whatever error the C library last recorded, which in
    /// git 2.56.1's setup is the failed lookup of a missing file before it:
    /// "No such file or directory".
    #[error("failed to read {}: {}", path::display(.path), .source.as_ref().map_or_else(|| "No such file or directory".into(), path::os_error_message))]
    Read {
        path: Vec<u8>,
        source: Option<io::Error>,
    },
    /// The path it names does not resolve.
    #[error(transparent)]
    Realpath(#[from] path::RealpathError),
}

/// The common directory of the git dir `git_dir` (resolved against
/// `cwd`), and whether it differs from `git_dir`: `GIT_COMMON_DIR` when it
/// is set, else the real path of what `git_dir/commondir` names (relative
/// to `git_dir`), else `git_dir` itself.
pub fn common_dir(
    cwd: &[u8],
    git_dir: &[u8],
    overrides: &Overrides,
) -> Result<(Vec<u8>, bool), CommonDirError> {
    if let Some(dir) = &overrides.common_dir {
        return Ok((dir.clone(), true));
    }
    common_dir_from_file(cwd, git_dir)
}

/// The most of a `commondir` file grft reads: it names one path, and a
/// bigger file is refused rather than read whole (git reads it all,
/// without bound).
pub const COMMONDIR_MAX: u64 = 1 << 20;

/// [`common_dir`] without `GIT_COMMON_DIR`.
pub fn common_dir_from_file(cwd: &[u8], git_dir: &[u8]) -> Result<(Vec<u8>, bool), CommonDirError> {
    let file = [git_dir, b"/commondir"].concat();
    let Ok(os) = path::os_path(cwd, &file) else {
        return Ok((git_dir.to_vec(), false));
    };
    // git asks whether the file is there without following a link, so a
    // link to nothing fails to be read rather than meaning no file.
    if fs::symlink_metadata(&os).is_err() {
        return Ok((git_dir.to_vec(), false));
    }
    let mut data = Vec::new();
    let read = fs::File::open(&os).and_then(|f| f.take(COMMONDIR_MAX + 1).read_to_end(&mut data));
    if u64::try_from(data.len()).is_ok_and(|len| len > COMMONDIR_MAX) {
        return Err(CommonDirError::Read {
            path: file,
            source: Some(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "File too large",
            )),
        });
    }
    match read {
        Ok(0) => {
            return Err(CommonDirError::Read {
                path: file,
                source: None,
            });
        }
        Ok(_) => {}
        Err(e) => {
            return Err(CommonDirError::Read {
                path: file,
                source: Some(e),
            });
        }
    }
    let named = gitfile::parse_commondir(&data);
    let target = if path::is_absolute(named) {
        named.to_vec()
    } else {
        [git_dir, b"/", named].concat()
    };
    Ok((path::realpath(cwd, &target, Missing::Last)?, true))
}

/// Whether `suspect` (resolved against `cwd`) is a git directory as git
/// judges one: a `HEAD` that is a symbolic ref into `refs/` (as a file
/// or a symbolic link) or an object ID, and in its common directory an
/// object directory (or `GIT_OBJECT_DIRECTORY`) and `refs` that can be
/// entered. A `commondir` that cannot be read is an error, as git stops
/// there.
pub fn is_git_directory(
    cwd: &[u8],
    suspect: &[u8],
    overrides: &Overrides,
) -> Result<bool, CommonDirError> {
    let mut head = suspect.to_vec();
    if !head.last().is_some_and(|&b| path::is_dir_sep(b)) {
        head.push(b'/');
    }
    head.extend_from_slice(b"HEAD");
    if !valid_head(cwd, &head) {
        return Ok(false);
    }
    let (common, _) = common_dir(cwd, suspect, overrides)?;
    let objects = match &overrides.object_directory {
        Some(dir) => dir.clone(),
        None => [&common[..], b"/objects"].concat(),
    };
    Ok(enterable(cwd, &objects) && enterable(cwd, &[&common[..], b"/refs"].concat()))
}

/// How much of `HEAD` git reads to judge it.
const HEAD_READ: u64 = 255;

/// Whether `HEAD` at `path` names a ref under `refs/` or holds an ID.
fn valid_head(cwd: &[u8], head: &[u8]) -> bool {
    let Ok(os) = path::os_path(cwd, head) else {
        return false;
    };
    let Ok(meta) = fs::symlink_metadata(&os) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return fs::read_link(&os).is_ok_and(|target| path::from_os(&target).starts_with(b"refs/"));
    }
    let mut data = Vec::new();
    if fs::File::open(&os)
        .and_then(|f| f.take(HEAD_READ).read_to_end(&mut data))
        .is_err()
    {
        return false;
    }
    // git reads it as a C string.
    let data = data.split(|&b| b == 0).next().unwrap_or_default();
    if let Some(rest) = data.strip_prefix(b"ref:") {
        let start = rest
            .iter()
            .position(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
            .unwrap_or(rest.len());
        if rest[start..].starts_with(b"refs/") {
            return true;
        }
    }
    // An object ID of any format: git takes the shortest, SHA-1's, which
    // a SHA-256 ID also starts with, and ignores what follows.
    let shortest = grft_hash::ObjectFormat::Sha1.hex_len();
    data.len() >= shortest && data[..shortest].iter().all(u8::is_ascii_hexdigit)
}

/// Whether `dir` can be entered by this process, as git asks with
/// `access(X_OK)`, which asks only for execute permission, not for a
/// directory ([`user::may_execute`]): a file with the execute bit that
/// applies to this user counts too.
fn enterable(cwd: &[u8], dir: &[u8]) -> bool {
    let Ok(os) = path::os_path(cwd, dir) else {
        return false;
    };
    fs::metadata(&os).is_ok() && user::may_execute(&os)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(files: &[(&str, &str)]) -> (tempfile::TempDir, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let p = dir.path().join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            if name.ends_with('/') {
                fs::create_dir_all(&p).unwrap();
            } else {
                fs::write(&p, content).unwrap();
            }
        }
        let root = path::from_os(&fs::canonicalize(dir.path()).unwrap());
        (dir, root)
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_git_dir_needs_head_objects_and_refs() {
        let (_d, root) = tree(&[
            ("g/HEAD", "ref: refs/heads/main\n"),
            ("g/objects/", ""),
            ("g/refs/", ""),
        ]);
        assert!(is_git_directory(&root, b"g", &Overrides::default()).unwrap());
        assert!(!is_git_directory(&root, b"nope", &Overrides::default()).unwrap());
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn head_may_hold_an_id_or_spaces_before_the_ref() {
        for head in [
            "ref:   refs/x",
            "ref:\n\r refs/x",
            "ref:\trefs/heads/main",
            "0123456789abcdef0123456789abcdef01234567",
            "0123456789abcdef0123456789abcdef01234567 and more",
        ] {
            let (_d, root) = tree(&[("g/HEAD", head), ("g/objects/", ""), ("g/refs/", "")]);
            assert!(
                is_git_directory(&root, b"g", &Overrides::default()).unwrap(),
                "{head:?}"
            );
        }
        // git skips only spaces, tabs and line endings after `ref:`.
        for head in [
            "ref: heads/main",
            "0123",
            "",
            "ref:refs",
            "ref:\x0brefs/heads/main",
            "ref:\x0crefs/heads/main",
        ] {
            let (_d, root) = tree(&[("g/HEAD", head), ("g/objects/", ""), ("g/refs/", "")]);
            assert!(
                !is_git_directory(&root, b"g", &Overrides::default()).unwrap(),
                "{head:?}"
            );
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn the_object_directory_can_be_elsewhere() {
        let (_d, root) = tree(&[("g/HEAD", "ref: refs/x"), ("g/refs/", ""), ("o/", "")]);
        assert!(!is_git_directory(&root, b"g", &Overrides::default()).unwrap());
        let overrides = Overrides {
            object_directory: Some(b"o".to_vec()),
            ..Overrides::default()
        };
        assert!(is_git_directory(&root, b"g", &overrides).unwrap());
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_worktree_s_common_dir_is_named_by_commondir() {
        let (_d, root) = tree(&[
            ("main/objects/", ""),
            ("main/refs/", ""),
            ("main/worktrees/w/HEAD", "ref: refs/heads/w"),
            ("main/worktrees/w/commondir", "../..\n"),
        ]);
        let wt = [&root[..], b"/main/worktrees/w"].concat();
        let (common, differs) = common_dir(&root, &wt, &Overrides::default()).unwrap();
        assert_eq!(common, [&root[..], b"/main"].concat());
        assert!(differs);
        assert!(is_git_directory(&root, &wt, &Overrides::default()).unwrap());
    }

    /// git 2.56.1 dies with `failed to read <path>/commondir: No such file
    /// or directory` for an empty file, seen from a linked worktree.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn an_empty_commondir_is_an_error() {
        let (_d, root) = tree(&[("g/commondir", "")]);
        let err = common_dir(&root, b"g", &Overrides::default()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "failed to read g/commondir: No such file or directory"
        );
    }

    /// A `commondir` past the limit is refused rather than read whole
    /// (git reads it all: `ln -s /dev/zero .git/worktrees/w/commondir`
    /// runs git out of memory).
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_huge_commondir_is_refused() {
        let big = "x".repeat(usize::try_from(COMMONDIR_MAX).unwrap() + 1);
        let (_d, root) = tree(&[("g/commondir", &big)]);
        let err = common_dir(&root, b"g", &Overrides::default()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "failed to read g/commondir: File too large"
        );
    }

    /// `ln -s nowhere .git/commondir && git rev-parse --git-dir`: git
    /// 2.56.1 fails reading through the link.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_commondir_link_to_nothing_fails_to_read() {
        let (dir, root) = tree(&[
            ("g/HEAD", "ref: refs/x"),
            ("g/objects/", ""),
            ("g/refs/", ""),
        ]);
        std::os::unix::fs::symlink("nowhere", dir.path().join("g/commondir")).unwrap();
        let err = is_git_directory(&root, b"g", &Overrides::default()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "failed to read g/commondir: No such file or directory"
        );
    }

    /// git takes `refs` that is a file with an execute bit (`rm -r
    /// .git/refs && touch .git/refs && chmod 755 .git/refs && git
    /// rev-parse --git-dir` prints `.git`), and not one without.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn an_executable_file_is_enterable() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, root) = tree(&[
            ("g/HEAD", "ref: refs/x"),
            ("g/objects/", ""),
            ("g/refs", ""),
        ]);
        let refs = dir.path().join("g/refs");
        fs::set_permissions(&refs, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_git_directory(&root, b"g", &Overrides::default()).unwrap());
        fs::set_permissions(&refs, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(is_git_directory(&root, b"g", &Overrides::default()).unwrap());
        // Executable by its group and others but not its owner: `chmod 611
        // .git/refs` and git finds no repository. Root may execute it.
        fs::set_permissions(&refs, fs::Permissions::from_mode(0o611)).unwrap();
        let root_user = std::fs::metadata(dir.path()).is_ok_and(|m| {
            use std::os::unix::fs::MetadataExt;
            m.uid() == 0
        });
        assert_eq!(
            is_git_directory(&root, b"g", &Overrides::default()).unwrap(),
            root_user
        );
    }
}
