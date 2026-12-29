//! `safe.directory` and `safe.bareRepository`: which repositories git
//! agrees to use, read from the protected configuration only
//! ([`crate::config`]). The rules are git 2.56.1's, as
//! `git-config(1)` describes them and as git behaved, case by case, with
//! `GIT_TEST_ASSUME_DIFFERENT_OWNER=1` making every repository someone
//! else's (the tests name the probes).

use crate::config::{
    self,
    Loaded,
};
use crate::discover::{
    DOT_GIT,
    DiscoverError,
    Options,
    Warning,
    vars,
};
use crate::path::{
    self,
    Missing,
};
use crate::search::{
    Found,
    Location,
};
use crate::settings::{
    SettingError,
    SettingProblem,
    VariableSource,
};
use crate::user;

/// The checks git makes on a repository the search found, before it
/// reads anything in it, from the directory `start`: a bare one must be
/// allowed by `safe.bareRepository`, and then every path git checks (the
/// gitfile, the work tree, the git dir) must be the user's
/// ([`crate::user`]) unless `safe.directory` takes the repository. The
/// protected configuration is read once, when the first check needs it.
pub(crate) fn check(
    opts: &Options,
    start: &[u8],
    location: &Location,
    warnings: &mut Vec<Warning>,
) -> Result<(), DiscoverError> {
    check_with(opts, start, location, warnings, |path, report, errors| {
        user::owns(path, &opts.owner, report, errors)
    })
}

/// [`check`], with whether the user owns a path answered by `owns`
/// ([`user::owns`] in use), so the paths asked about can be tested.
fn check_with(
    opts: &Options,
    start: &[u8],
    location: &Location,
    warnings: &mut Vec<Warning>,
    mut owns: impl FnMut(&[u8], &mut String, &mut Vec<String>) -> bool,
) -> Result<(), DiscoverError> {
    let mut protected = None;
    let mut load = |warnings: &mut Vec<Warning>| -> Result<Vec<Loaded>, DiscoverError> {
        if let Some(loaded) = &protected {
            return Ok(Vec::clone(loaded));
        }
        let loaded = config::load_protected(
            start,
            &opts.locations,
            &opts.command_line,
            &opts.interpolation,
            warnings,
        )?;
        protected = Some(loaded.clone());
        Ok(loaded)
    };
    let dir = &location.dir;
    if location.found == Found::ItSelf
        && BarePolicy::read(&load(warnings)?)? == BarePolicy::Explicit
        && !bare_allowed(dir)
    {
        return Err(DiscoverError::BareRepositoryNotAllowed(dir.clone()));
    }
    if let Some(bad) = opts.bad_boolean(vars::GIT_TEST_ASSUME_DIFFERENT_OWNER) {
        return Err(bad);
    }
    let paths = match location.found {
        Found::DotGit => vec![dir.clone(), path::join(dir, DOT_GIT)],
        Found::Gitfile => vec![
            path::join(dir, DOT_GIT),
            dir.clone(),
            location.git_dir.clone(),
        ],
        Found::ItSelf | Found::Variable => vec![dir.clone()],
    };
    let mut report = String::new();
    let mut errors = Vec::new();
    let owned =
        !opts.assume_different_owner && paths.iter().all(|p| owns(p, &mut report, &mut errors));
    warnings.extend(errors.into_iter().map(Warning::OwnerUnknown));
    if owned || safe_directory(dir, start, &load(warnings)?, &opts.interpolation, warnings)? {
        return Ok(());
    }
    Err(DiscoverError::DubiousOwnership {
        path: dir.clone(),
        report,
    })
}

/// `safe.bareRepository`: which bare repositories git uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BarePolicy {
    /// Every one: git 2.x's default.
    #[default]
    All,
    /// Only one named by `GIT_DIR` or `--git-dir`, or the git dir of a
    /// repository with a work tree ([`bare_allowed`]).
    Explicit,
}

impl BarePolicy {
    /// The last `safe.bareRepository` in `loaded`. git reads every one in
    /// turn and stops at the first that is neither `all` nor `explicit`
    /// (exactly, in that case), naming where it is.
    pub(crate) fn read(loaded: &[Loaded]) -> Result<Self, DiscoverError> {
        let mut keys = config::KeyResolver::default();
        let mut policy = Self::default();
        for item in loaded {
            let name = keys.resolve(&item.entry);
            if !name.eq_ignore_ascii_case(b"safe.barerepository") {
                continue;
            }
            // git 2.56.1 crashes on a `safe.bareRepository` with no `=`
            // (`git -c safe.bareRepository rev-parse` in a bare
            // repository is a segmentation fault); grft refuses it as it
            // refuses any other value.
            policy = match item.entry.value() {
                Some(b"all") => Self::All,
                Some(b"explicit") => Self::Explicit,
                other => {
                    return Err(SettingError::Variable {
                        problem: SettingProblem::UnknownBarePolicy(
                            other.unwrap_or_default().to_vec(),
                        ),
                        name,
                        at: VariableSource::of(item),
                    }
                    .into());
                }
            };
        }
        Ok(policy)
    }
}

/// Whether git uses the bare repository `git_dir` (a real path) under
/// `safe.bareRepository=explicit` though nothing named it: when its last
/// component is `.git`, or it is below a `.git/worktrees/` or
/// `.git/modules/` directory, so that it is a work tree's git dir, a
/// linked worktree's or a submodule's. (`git -c
/// safe.bareRepository=explicit -C <dir> rev-parse --git-dir` refuses
/// `a/.git/bar`, `a/.gitx/b`, `a/.git/worktrees`, `a/.git/x/worktrees/w`
/// and `a/.GIT/b`, and takes `x/.git`, `a/.git/worktrees/w/x` and
/// `a/.git/modules/a/b/c`.)
pub fn bare_allowed(git_dir: &[u8]) -> bool {
    let parts: Vec<&[u8]> = git_dir
        .split(|&b| path::is_dir_sep(b))
        .filter(|part| !part.is_empty())
        .collect();
    if parts.last() == Some(&&b".git"[..]) {
        return true;
    }
    parts
        .windows(3)
        .any(|w| w[0] == b".git" && matches!(w[1], b"worktrees" | b"modules"))
}

/// What `~` and `%(prefix)/` at the start of a `safe.directory` value, an
/// `include.path` or a `gitdir:` or `worktree:` condition expand to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interpolation {
    /// `HOME`, for `~` and `~/`.
    pub home: Option<Vec<u8>>,
    /// git's runtime prefix, for `%(prefix)/`. grft has no install of its
    /// own, so the caller gives the installed git's.
    pub runtime_prefix: Option<Vec<u8>>,
}

impl Interpolation {
    /// Build an [`Interpolation`] from `env` and an optional `runtime_prefix`.
    pub fn from_env(env: &crate::Environment, runtime_prefix: Option<&[u8]>) -> Self {
        Self {
            home: env.var(vars::HOME).map(path::from_path_env),
            runtime_prefix: runtime_prefix.map(<[u8]>::to_vec),
        }
    }

    /// `value` with `~/`, `~user/` (or `~`, `~user` alone) and
    /// `%(prefix)/` at its start expanded as git expands a path.
    pub fn expand(&self, value: &[u8]) -> Result<Vec<u8>, DiscoverError> {
        if let Some(rest) = value.strip_prefix(b"%(prefix)/") {
            let prefix = self
                .runtime_prefix
                .as_ref()
                .ok_or_else(|| DiscoverError::NoRuntimePrefix(value.to_vec()))?;
            return Ok(path::join(prefix, rest));
        }
        let Some(rest) = value.strip_prefix(b"~") else {
            return Ok(value.to_vec());
        };
        let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
        let (user, tail) = rest.split_at(end);
        let home = if user.is_empty() {
            self.home.clone()
        } else {
            user::home_of(user)
        };
        let home = home.ok_or_else(|| DiscoverError::ExpandUserDir(value.to_vec()))?;
        Ok([&home[..], tail].concat())
    }
}

/// Whether the `safe.directory` entries in `loaded` let git use the
/// repository at `dir` ([`safe_directory_values`]).
pub(crate) fn safe_directory(
    dir: &[u8],
    cwd: &[u8],
    loaded: &[Loaded],
    interpolation: &Interpolation,
    warnings: &mut Vec<Warning>,
) -> Result<bool, DiscoverError> {
    let mut keys = config::KeyResolver::default();
    let values = loaded
        .iter()
        .filter(|item| keys.resolve(&item.entry) == b"safe.directory")
        .map(|item| item.entry.value());
    safe_directory_values(dir, cwd, values, interpolation, warnings)
}

/// Whether the `safe.directory` values `values` (`None` for an entry with
/// no `=`), in the order git reads them, let git use the repository at
/// `dir` (a real path: the work tree, or the git dir of a bare
/// repository), from the directory `cwd`. Each value in turn: none or an
/// empty one empties the list so far, `*` takes any directory, then the
/// value is expanded ([`Interpolation`]); a relative one other than `.` is
/// warned about and skipped; one ending in `/*` takes every directory
/// below the real path of what comes before, and any other one the
/// directory that is its real path. git reads them all, warnings and
/// expansion errors included, whatever came before.
pub fn safe_directory_values<'a>(
    dir: &[u8],
    cwd: &[u8],
    values: impl IntoIterator<Item = Option<&'a [u8]>>,
    interpolation: &Interpolation,
    warnings: &mut Vec<Warning>,
) -> Result<bool, DiscoverError> {
    let mut safe = false;
    for value in values {
        let value = value.unwrap_or_default();
        if value.is_empty() {
            safe = false;
            continue;
        }
        if value == b"*" {
            safe = true;
            continue;
        }
        // `:(optional)` before a path, as git reads a path value: the
        // entry counts only if what it names exists (from `cwd`), and is
        // skipped without a word otherwise, a relative one included.
        let (optional, value) = match value.strip_prefix(b":(optional)") {
            Some(rest) => (true, rest),
            None => (false, value),
        };
        let value = interpolation.expand(value)?;
        if optional && !exists(cwd, &value) {
            continue;
        }
        if !path::is_absolute(&value) && value != b"." {
            warnings.push(Warning::SafeDirectoryNotAbsolute(value));
            continue;
        }
        if matches_entry(dir, cwd, &value) {
            safe = true;
        }
    }
    Ok(safe)
}

/// Whether `value` (relative to `cwd`) names something that exists.
pub fn path_exists(cwd: &[u8], value: &[u8]) -> bool {
    exists(cwd, value)
}

/// Whether `value` (relative to `cwd`) names something that exists.
fn exists(cwd: &[u8], value: &[u8]) -> bool {
    !value.is_empty() && path::os_path(cwd, value).is_ok_and(|os| std::fs::metadata(os).is_ok())
}

/// Whether the expanded `safe.directory` value `value` (absolute, or `.`)
/// takes `dir`: its real path is `dir`, or ends in `/*` and `dir` is below
/// what comes before. The whole value is resolved first, as git resolves
/// it, so a link named `*` is followed. A value whose path does not
/// resolve takes nothing.
pub fn matches_entry(dir: &[u8], cwd: &[u8], value: &[u8]) -> bool {
    matches_entry_as(dir, cwd, value, cfg!(windows))
}

/// [`matches_entry`], on Windows (`windows`) or not. Windows resolves `..`
/// by text when it can open the whole path, so there a value that exists
/// once its dots are collapsed is taken as that (Git for Windows takes
/// `<work>/sub/../r` for `<work>/r` when `sub` is not there, the oracle's
/// `safe_directory_that_does_not_match`). A value that does not exist
/// collapsed (a `*` at its end, a last part that is missing) is resolved
/// as written, step by step, where a missing directory in the middle
/// takes nothing: the ownership check is never more permissive than git.
fn matches_entry_as(dir: &[u8], cwd: &[u8], value: &[u8], windows: bool) -> bool {
    let collapsed = path::collapse_dots(value);
    let value = if windows && exists(cwd, &collapsed) {
        &collapsed[..]
    } else {
        value
    };
    let Ok(real) = path::realpath(cwd, value, Missing::Last) else {
        return false;
    };
    match real.strip_suffix(b"*").filter(|p| p.ends_with(b"/")) {
        Some(prefix) => dir.starts_with(prefix),
        None => real == dir,
    }
}

/// `path` as git writes it for a shell in its advice: as it is when it is
/// only letters, digits and `+,-./:=@_^`, else in single quotes, a `'` or
/// `!` in it outside them as `\'` or `\!`.
pub fn shell_word(path: &[u8]) -> Vec<u8> {
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"+,-./:=@_^".contains(b);
    if !path.is_empty() && path.iter().all(plain) {
        return path.to_vec();
    }
    let mut out = Vec::new();
    grft_config::command_line::sq_quote(&mut out, path);
    out
}

#[cfg(test)]
mod tests;
