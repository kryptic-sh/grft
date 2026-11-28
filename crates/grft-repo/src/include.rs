//! `include` and `includeIf`: config files read from inside others, as
//! `git-config(1)` "Includes" and "Conditional includes" describe them and
//! as git 2.56.1 was seen to read them (each rule's probe is in the tests).
//!
//! An `include.path` (or a true `includeIf.<condition>.path`) is read where
//! it stands, its entries in the including file's scope. Its path has `~`
//! expanded and is relative to the including file; one from the command
//! line must be absolute. A file that is not there is skipped, a directory
//! warned about and refused at the including line, one that cannot be
//! opened is fatal, and more than [`MAX_INCLUDE_DEPTH`] files deep is
//! fatal too, which is how a cycle ends.
//!
//! The conditions: `gitdir:`, `gitdir/i:`, `worktree:`, `worktree/i:` and
//! `onbranch:` need a repository, and are false where git reads config
//! without one (before setup, and for `safe.*`); `hasconfig:remote.*.url:`
//! looks at the `remote.<name>.url` of every source being read, found by a
//! first pass that also refuses such URLs in any file an `includeIf`
//! brings in. Any other condition is false.

use std::io;

use grft_config::wildmatch::{Flags, wildmatch};
use grft_config::{CommandLineError, Entry, Parser};

use crate::config::{Loaded, Scope};
use crate::discover::{DiscoverError, Warning};
use crate::path::{self, Missing};
use crate::settings::{ConfigFile, SettingError};
use crate::user;

/// How many files deep includes may go: git refuses the eleventh.
pub const MAX_INCLUDE_DEPTH: usize = 10;

/// Why an include line is refused, as git's `error:` line says.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IncludeProblem {
    /// `include.path` (or a true `includeIf.*.path`) with no `=`.
    #[error("missing value for 'include.path'")]
    MissingValue,
    /// A `~user` naming no one, or `~` with no `HOME`.
    #[error("could not expand include path '{}'", path::display(.0))]
    Expand(Vec<u8>),
    /// A relative path from the command line.
    #[error("relative config includes must come from files")]
    Relative,
}

/// A config source to read, with what it includes.
#[derive(Debug)]
pub(crate) enum Source {
    /// A file, by the name its messages give it, as read.
    File {
        scope: Scope,
        name: Vec<u8>,
        file: ConfigFile,
    },
    /// The command line's config, or why it cannot be read.
    CommandLine(Result<Vec<Entry>, CommandLineError>),
}

/// The repository `includeIf` conditions look at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoContext {
    /// The git dir as git holds it, made absolute from where git runs
    /// without resolving anything (`/repo/b.git/.` for `.` in `/repo/b.git`).
    pub git_dir: Vec<u8>,
    /// The git dir's real path, when it has one.
    pub git_dir_real: Option<Vec<u8>>,
    /// The work tree's real path; `None` without one.
    pub work_tree: Option<Vec<u8>>,
    /// The branch `HEAD` names (after `refs/heads/`), if it names one.
    pub branch: Option<Vec<u8>>,
}

/// What reading includes needs from the setting it is done in.
#[derive(Debug, Clone, Default)]
pub(crate) struct IncludeContext {
    /// Follow includes at all.
    pub follow: bool,
    /// Where relative file names are taken from.
    pub cwd: Vec<u8>,
    /// `HOME`.
    pub home: Option<Vec<u8>>,
    /// The repository, once there is one.
    pub repo: Option<RepoContext>,
}

/// Where an include line stands.
#[derive(Clone, Copy)]
enum From<'a> {
    File { name: &'a [u8], line: usize },
    CommandLine,
}

impl From<'_> {
    /// The error for a refused include line here.
    fn refusal(self, problem: Option<IncludeProblem>) -> DiscoverError {
        match self {
            Self::File { name, line } => DiscoverError::IncludeLine {
                problem,
                path: name.to_vec(),
                line,
            },
            Self::CommandLine => DiscoverError::CommandLineInclude(problem),
        }
    }

    /// The name of the including file, for the depth message.
    fn name(self) -> Vec<u8> {
        match self {
            Self::File { name, .. } => name.to_vec(),
            Self::CommandLine => Vec::new(),
        }
    }
}

/// Read `sources` in order with their includes: every entry, and whether a
/// file was a directory, which git warns about and fails for once it has
/// read the rest.
pub(crate) fn read(
    sources: &[Source],
    cx: &IncludeContext,
    warnings: &mut Vec<Warning>,
) -> Result<(Vec<Loaded>, bool), DiscoverError> {
    let mut walk = Walk {
        sources,
        cx,
        urls: None,
        scanning: false,
    };
    let mut out = Vec::new();
    let unreadable = walk.sources(&mut out, warnings)?;
    Ok((out, unreadable))
}

struct Walk<'a> {
    sources: &'a [Source],
    cx: &'a IncludeContext,
    /// The `remote.*.url` values, once a `hasconfig` condition needed them.
    urls: Option<Vec<Vec<u8>>>,
    /// This walk is the first pass, which only finds the URLs.
    scanning: bool,
}

impl Walk<'_> {
    fn sources(
        &mut self,
        out: &mut Vec<Loaded>,
        warnings: &mut Vec<Warning>,
    ) -> Result<bool, DiscoverError> {
        let mut unreadable = false;
        for source in self.sources {
            match source {
                Source::File { scope, name, file } => {
                    let data = match file {
                        ConfigFile::Missing => continue,
                        ConfigFile::Unreadable(e)
                            if *scope == Scope::Global
                                && e.kind() == io::ErrorKind::PermissionDenied =>
                        {
                            continue;
                        }
                        ConfigFile::Unreadable(e) => {
                            return Err(SettingError::Access {
                                path: name.clone(),
                                source: copy_error(e),
                            }
                            .into());
                        }
                        ConfigFile::Directory => {
                            warnings.extend(ConfigFile::Directory.warning(name));
                            unreadable = true;
                            continue;
                        }
                        ConfigFile::Data(data) => data,
                    };
                    self.file(name, data, 0, false, out, warnings)?;
                }
                Source::CommandLine(entries) => {
                    let entries = entries
                        .as_ref()
                        .map_err(|e| DiscoverError::CommandLine(e.clone()))?;
                    for entry in entries {
                        self.entry(entry, From::CommandLine, 0, false, out, warnings)?;
                    }
                }
            }
        }
        Ok(unreadable)
    }

    /// The entries of the file `name` (`depth` files deep), `forbid` when
    /// it is under an `includeIf` during the first pass, where a remote URL
    /// is refused.
    fn file(
        &mut self,
        name: &[u8],
        data: &[u8],
        depth: usize,
        forbid: bool,
        out: &mut Vec<Loaded>,
        warnings: &mut Vec<Warning>,
    ) -> Result<(), DiscoverError> {
        let os = path::to_os(name).map_err(|source| DiscoverError::InvalidPath {
            path: name.to_vec(),
            source,
        })?;
        for entry in Parser::file(data, &os) {
            let entry = entry?;
            let from = From::File {
                name,
                line: entry.line(),
            };
            self.entry(&entry, from, depth, forbid, out, warnings)?;
        }
        Ok(())
    }

    fn entry(
        &mut self,
        entry: &Entry,
        from: From<'_>,
        depth: usize,
        forbid: bool,
        out: &mut Vec<Loaded>,
        warnings: &mut Vec<Warning>,
    ) -> Result<(), DiscoverError> {
        if self.scanning && is_remote_url(entry) {
            if forbid {
                return Err(DiscoverError::RemoteUrlInHasconfigInclude);
            }
            if let Some(url) = entry.value() {
                self.urls.get_or_insert_with(Vec::new).push(url.to_vec());
            }
        }
        let include = if self.cx.follow {
            self.include_of(entry, from, forbid, warnings)?
        } else {
            None
        };
        if !self.scanning {
            out.push(Loaded {
                entry: entry.clone(),
                file: match from {
                    From::File { name, .. } => Some(name.to_vec()),
                    From::CommandLine => None,
                },
            });
        }
        if let Some((target, forbid)) = include {
            self.include(&target, from, depth + 1, forbid, out, warnings)?;
        }
        Ok(())
    }

    /// The file `entry` includes, and whether it is under an `includeIf`
    /// while finding URLs; `None` when it includes nothing.
    fn include_of(
        &mut self,
        entry: &Entry,
        from: From<'_>,
        forbid: bool,
        warnings: &mut Vec<Warning>,
    ) -> Result<Option<(Vec<u8>, bool)>, DiscoverError> {
        let conditional = match (entry.section(), entry.subsection(), entry.key()) {
            (b"include", None, b"path") => None,
            (b"includeif", Some(condition), b"path") => Some(condition.to_vec()),
            _ => return Ok(None),
        };
        if let Some(condition) = &conditional {
            // While URLs are being found, every `hasconfig` file is read,
            // so that one holding a URL is refused whatever it matches.
            let hasconfig = self.scanning && condition.starts_with(HASCONFIG_URL);
            if !hasconfig && !self.condition(condition, from, warnings)? {
                return Ok(None);
            }
        }
        let Some(value) = entry.value() else {
            return Err(from.refusal(Some(IncludeProblem::MissingValue)));
        };
        let expanded = expand_home(value, self.cx.home.as_deref())
            .ok_or_else(|| from.refusal(Some(IncludeProblem::Expand(value.to_vec()))))?;
        let target = if path::is_absolute(&expanded) {
            expanded
        } else {
            match from {
                From::File { name, .. } => [dir_of(name), &expanded].concat(),
                From::CommandLine => return Err(from.refusal(Some(IncludeProblem::Relative))),
            }
        };
        let forbid = forbid || (self.scanning && conditional.is_some());
        Ok(Some((target, forbid)))
    }

    fn include(
        &mut self,
        target: &[u8],
        from: From<'_>,
        depth: usize,
        forbid: bool,
        out: &mut Vec<Loaded>,
        warnings: &mut Vec<Warning>,
    ) -> Result<(), DiscoverError> {
        if depth > MAX_INCLUDE_DEPTH {
            return Err(DiscoverError::IncludeDepth {
                included: target.to_vec(),
                from: from.name(),
            });
        }
        let os =
            path::os_path(&self.cx.cwd, target).map_err(|source| DiscoverError::InvalidPath {
                path: target.to_vec(),
                source,
            })?;
        match ConfigFile::read(&os) {
            ConfigFile::Missing => Ok(()),
            ConfigFile::Unreadable(source) => Err(SettingError::Access {
                path: target.to_vec(),
                source,
            }
            .into()),
            ConfigFile::Directory => {
                warnings.extend(ConfigFile::Directory.warning(target));
                Err(from.refusal(None))
            }
            ConfigFile::Data(data) => self.file(target, &data, depth, forbid, out, warnings),
        }
    }

    /// Whether the `includeIf` condition `condition` holds.
    fn condition(
        &mut self,
        condition: &[u8],
        from: From<'_>,
        warnings: &mut Vec<Warning>,
    ) -> Result<bool, DiscoverError> {
        let (pattern, casefold, kind) = if let Some(p) = condition.strip_prefix(b"gitdir:") {
            (p, false, Kind::GitDir)
        } else if let Some(p) = condition.strip_prefix(b"gitdir/i:") {
            (p, true, Kind::GitDir)
        } else if let Some(p) = condition.strip_prefix(b"worktree:") {
            (p, false, Kind::WorkTree)
        } else if let Some(p) = condition.strip_prefix(b"worktree/i:") {
            (p, true, Kind::WorkTree)
        } else if let Some(p) = condition.strip_prefix(b"onbranch:") {
            (p, false, Kind::Branch)
        } else if let Some(p) = condition.strip_prefix(HASCONFIG_URL) {
            (p, false, Kind::Url)
        } else {
            return Ok(false);
        };
        let flags = Flags { casefold };
        Ok(match kind {
            Kind::GitDir | Kind::WorkTree => {
                let Some(repo) = &self.cx.repo else {
                    return Ok(false);
                };
                let pattern = match self.path_pattern(pattern, from, warnings) {
                    Prepared::Pattern(p) => p,
                    // git takes the condition for true when it cannot
                    // make its pattern (`./` from the command line).
                    Prepared::Error => return Ok(true),
                    Prepared::Never => return Ok(false),
                };
                let texts: Vec<&[u8]> = if kind == Kind::GitDir {
                    std::iter::once(&repo.git_dir[..])
                        .chain(repo.git_dir_real.as_deref())
                        .collect()
                } else {
                    repo.work_tree.as_deref().into_iter().collect()
                };
                texts.iter().any(|text| wildmatch(&pattern, text, flags))
            }
            Kind::Branch => {
                let Some(branch) = self.cx.repo.as_ref().and_then(|r| r.branch.as_ref()) else {
                    return Ok(false);
                };
                wildmatch(&with_trailing_star_star(pattern), branch, flags)
            }
            Kind::Url => {
                if self.urls.is_none() && !self.scanning {
                    self.find_urls()?;
                }
                self.urls
                    .iter()
                    .flatten()
                    .any(|url| wildmatch(pattern, url, flags))
            }
        })
    }

    /// The first pass: every source again, for its remote URLs.
    fn find_urls(&mut self) -> Result<(), DiscoverError> {
        let mut scan = Walk {
            sources: self.sources,
            cx: self.cx,
            urls: Some(Vec::new()),
            scanning: true,
        };
        // What git warns about it warns about once, on the reading itself.
        scan.sources(&mut Vec::new(), &mut Vec::new())?;
        self.urls = scan.urls;
        Ok(())
    }

    /// A `gitdir` or `worktree` pattern made whole: `~/` is the real path
    /// of `HOME`, `./` the directory holding the including file (by its
    /// real path), anything else relative gets `**/` before it, and one
    /// ending in `/` gets `**` after.
    fn path_pattern(
        &self,
        pattern: &[u8],
        from: From<'_>,
        warnings: &mut Vec<Warning>,
    ) -> Prepared {
        let mut out = if let Some(rest) = pattern.strip_prefix(b"~/") {
            let Some(home) = &self.cx.home else {
                return Prepared::Never;
            };
            let home =
                path::realpath(&self.cx.cwd, home, Missing::Last).unwrap_or_else(|_| home.clone());
            [&home[..], b"/", rest].concat()
        } else if let Some(rest) = pattern.strip_prefix(b"./") {
            let From::File { name, .. } = from else {
                warnings.push(Warning::RelativeIncludeCondition);
                return Prepared::Error;
            };
            let real = path::realpath(&self.cx.cwd, name, Missing::Last)
                .unwrap_or_else(|_| path::join(&self.cx.cwd, name));
            [dir_of(&real), rest].concat()
        } else if path::is_absolute(pattern) {
            pattern.to_vec()
        } else {
            [b"**/", pattern].concat()
        };
        if out.ends_with(b"/") {
            out.extend_from_slice(b"**");
        }
        Prepared::Pattern(out)
    }
}

enum Prepared {
    Pattern(Vec<u8>),
    /// git reports an error, and takes the condition for true.
    Error,
    /// Nothing can match.
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    GitDir,
    WorkTree,
    Branch,
    Url,
}

/// The condition for a remote's URL.
const HASCONFIG_URL: &[u8] = b"hasconfig:remote.*.url:";

/// `pattern`, with `**` after a final `/`.
fn with_trailing_star_star(pattern: &[u8]) -> Vec<u8> {
    let mut out = pattern.to_vec();
    if out.ends_with(b"/") {
        out.extend_from_slice(b"**");
    }
    out
}

/// Whether `entry` is a `remote.<name>.url`.
fn is_remote_url(entry: &Entry) -> bool {
    entry.section() == b"remote" && entry.subsection().is_some() && entry.key() == b"url"
}

/// `value` with `~` or `~/...` (`HOME`) or `~user/...` expanded; `None`
/// when that cannot be done.
fn expand_home(value: &[u8], home: Option<&[u8]>) -> Option<Vec<u8>> {
    let Some(rest) = value.strip_prefix(b"~") else {
        return Some(value.to_vec());
    };
    let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
    let (name, tail) = rest.split_at(end);
    let dir = if name.is_empty() {
        home?.to_vec()
    } else {
        user::home_of(name)?
    };
    Some([&dir[..], tail].concat())
}

/// The directory part of `name`, with its `/` (empty when there is none).
fn dir_of(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| path::is_dir_sep(b)) {
        Some(i) => &name[..=i],
        None => b"",
    }
}

/// An I/O error as a value of its own.
fn copy_error(e: &io::Error) -> io::Error {
    e.raw_os_error().map_or_else(
        || io::Error::new(e.kind(), e.to_string()),
        io::Error::from_raw_os_error,
    )
}

#[cfg(test)]
mod tests;
