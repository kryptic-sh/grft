//! `include` and `includeIf`: config files read from inside others, as
//! `git-config(1)` "Includes" and "Conditional includes" describe them and
//! as git 2.56.1 was seen to read them (each rule's probe is in the tests).
//!
//! An `include.path` (or a true `includeIf.<condition>.path`) is read where
//! it stands, its entries in the including file's scope. Its path has `~`,
//! `~user` and `%(prefix)/` expanded ([`Interpolation`]) and is relative to
//! the including file; one from the command line must be absolute. A file
//! that is not there is skipped, a directory warned about and refused at the
//! including line, one that cannot be opened is fatal, and more than
//! [`MAX_INCLUDE_DEPTH`] files deep is fatal too, which is how a cycle ends.
//!
//! The conditions: `gitdir:`, `gitdir/i:`, `worktree:`, `worktree/i:` and
//! `onbranch:` need a repository, and are false where git reads config
//! without one (before setup, and for `safe.*`); `hasconfig:remote.*.url:`
//! looks at the `remote.<name>.url` of every source being read, found by a
//! first pass that also refuses such URLs in any file an `includeIf`
//! brings in. Any other condition is false.

use std::io;

use grft_config::wildmatch::{
    Flags,
    wildmatch,
};
use grft_config::{
    CommandLineError,
    Entry,
    Origin,
    Parser,
};

use crate::config::{
    Loaded,
    Scope,
};
use crate::discover::{
    DiscoverError,
    Warning,
};
use crate::path::{
    self,
    Missing,
};
use crate::safe::Interpolation;
use crate::settings::{
    ConfigFile,
    SettingError,
};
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
    /// Standard input (`--file -`).
    Stdin { scope: Scope, data: Vec<u8> },
    /// A git blob (`--blob <rev>`).
    Blob {
        scope: Scope,
        name: Vec<u8>,
        data: Vec<u8>,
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
    /// What `~` and `%(prefix)/` in an include path or a condition expand
    /// to.
    pub interpolation: Interpolation,
    /// The repository, once there is one.
    pub repo: Option<RepoContext>,
}

/// Where an include line stands.
#[derive(Clone, Copy)]
enum From<'a> {
    File { name: &'a [u8], line: usize },
    Stdin { line: usize },
    Blob { name: &'a [u8], line: usize },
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
            Self::Stdin { line } => DiscoverError::IncludeOriginLine {
                problem,
                origin: Origin::Stdin,
                line,
            },
            Self::Blob { name, line } => DiscoverError::IncludeOriginLine {
                problem,
                origin: Origin::Blob(name.to_vec()),
                line,
            },
            Self::CommandLine => DiscoverError::CommandLineInclude(problem),
        }
    }

    /// The name of the including source, for the depth message.
    fn name(self) -> Vec<u8> {
        match self {
            Self::File { name, .. } | Self::Blob { name, .. } => name.to_vec(),
            Self::Stdin { .. } | Self::CommandLine => Vec::new(),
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
    let mut out = Vec::new();
    let mut walk = Walk::new(sources, cx, Load { out: &mut out });
    let unreadable = walk.sources(warnings)?;
    drop(walk);
    Ok((out, unreadable))
}

/// How a file was reached: `Conditional` when through an `includeIf`
/// while the remote URLs are being found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Direct,
    Conditional,
}

/// What a walk does with the entries it meets.
trait Visit {
    /// Whether this walk reads the file of every `hasconfig` condition
    /// instead of asking whether it holds.
    const READS_EVERY_HASCONFIG: bool;

    fn entry(
        &mut self,
        entry: &Entry,
        scope: Scope,
        from: From<'_>,
        reach: Reach,
    ) -> Result<(), DiscoverError>;
}

/// The walk that keeps the entries.
struct Load<'o> {
    out: &'o mut Vec<Loaded>,
}

impl Visit for Load<'_> {
    const READS_EVERY_HASCONFIG: bool = false;

    fn entry(
        &mut self,
        entry: &Entry,
        scope: Scope,
        from: From<'_>,
        _: Reach,
    ) -> Result<(), DiscoverError> {
        self.out.push(Loaded {
            entry: entry.clone(),
            scope,
            file: match from {
                From::File { name, .. } => Some(name.to_vec()),
                From::Stdin { .. } | From::Blob { .. } | From::CommandLine => None,
            },
        });
        Ok(())
    }
}

/// The walk that finds every `remote.<name>.url`, and refuses one in a
/// file an `includeIf` brought in.
#[derive(Default)]
struct FindUrls {
    urls: Vec<Vec<u8>>,
}

impl Visit for FindUrls {
    const READS_EVERY_HASCONFIG: bool = true;

    fn entry(
        &mut self,
        entry: &Entry,
        _: Scope,
        _: From<'_>,
        reach: Reach,
    ) -> Result<(), DiscoverError> {
        if !is_remote_url(entry) {
            return Ok(());
        }
        if reach == Reach::Conditional {
            return Err(DiscoverError::RemoteUrlInHasconfigInclude);
        }
        self.urls.extend(entry.value().map(<[u8]>::to_vec));
        Ok(())
    }
}

struct Walk<'a, V> {
    sources: &'a [Source],
    cx: &'a IncludeContext,
    visit: V,
    /// What [`FindUrls`] found, once a `hasconfig` condition asked.
    found: Option<Vec<Vec<u8>>>,
}

impl<'a, V: Visit> Walk<'a, V> {
    fn new(sources: &'a [Source], cx: &'a IncludeContext, visit: V) -> Self {
        Self {
            sources,
            cx,
            visit,
            found: None,
        }
    }

    fn sources(&mut self, warnings: &mut Vec<Warning>) -> Result<bool, DiscoverError> {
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
                    self.file(name, data, *scope, 0, Reach::Direct, warnings)?;
                }
                Source::Stdin { scope, data } => {
                    for entry in Parser::stdin(data) {
                        let entry = entry?;
                        let from = From::Stdin { line: entry.line() };
                        self.entry(&entry, *scope, from, 0, Reach::Direct, warnings)?;
                    }
                }
                Source::Blob { scope, name, data } => {
                    for entry in Parser::blob(data, name) {
                        let entry = entry?;
                        let from = From::Blob {
                            name,
                            line: entry.line(),
                        };
                        self.entry(&entry, *scope, from, 0, Reach::Direct, warnings)?;
                    }
                }
                Source::CommandLine(entries) => {
                    let entries = entries
                        .as_ref()
                        .map_err(|e| DiscoverError::CommandLine(e.clone()))?;
                    for entry in entries {
                        self.entry(
                            entry,
                            Scope::Command,
                            From::CommandLine,
                            0,
                            Reach::Direct,
                            warnings,
                        )?;
                    }
                }
            }
        }
        Ok(unreadable)
    }

    /// The entries of the file `name`, `depth` files deep.
    fn file(
        &mut self,
        name: &[u8],
        data: &[u8],
        scope: Scope,
        depth: usize,
        reach: Reach,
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
            self.entry(&entry, scope, from, depth, reach, warnings)?;
        }
        Ok(())
    }

    fn entry(
        &mut self,
        entry: &Entry,
        scope: Scope,
        from: From<'_>,
        depth: usize,
        reach: Reach,
        warnings: &mut Vec<Warning>,
    ) -> Result<(), DiscoverError> {
        self.visit.entry(entry, scope, from, reach)?;
        if !self.cx.follow {
            return Ok(());
        }
        if let Some((target, reach)) = self.include_of(entry, from, reach, warnings)? {
            self.include(&target, scope, from, depth + 1, reach, warnings)?;
        }
        Ok(())
    }

    /// The file `entry` includes and how it is reached; `None` when it
    /// includes nothing.
    fn include_of(
        &mut self,
        entry: &Entry,
        from: From<'_>,
        reach: Reach,
        warnings: &mut Vec<Warning>,
    ) -> Result<Option<(Vec<u8>, Reach)>, DiscoverError> {
        let conditional = match (entry.section(), entry.subsection()) {
            (b"include", None) if entry.key() == b"path" => None,
            // The condition is read for any key of the section, so what
            // it prints is printed whatever the key is.
            (b"includeif", Some(condition)) => Some(condition),
            _ => return Ok(None),
        };
        if let Some(condition) = conditional {
            // While URLs are being found, every `hasconfig` file is read,
            // so that one holding a URL is refused whatever it matches.
            let read_anyway = V::READS_EVERY_HASCONFIG && condition.starts_with(HASCONFIG_URL);
            if !read_anyway && !self.condition(condition, from, warnings)? {
                return Ok(None);
            }
        }
        if entry.key() != b"path" {
            return Ok(None);
        }
        let Some(value) = entry.value() else {
            return Err(from.refusal(Some(IncludeProblem::MissingValue)));
        };
        let expanded = match self.cx.interpolation.expand(value) {
            Ok(expanded) => expanded,
            Err(DiscoverError::ExpandUserDir(_)) => {
                return Err(from.refusal(Some(IncludeProblem::Expand(value.to_vec()))));
            }
            Err(e) => return Err(e),
        };
        let target = if path::is_absolute(&expanded) {
            expanded
        } else {
            match from {
                From::File { name, .. } => [dir_of(name), &expanded].concat(),
                From::Stdin { .. } | From::Blob { .. } | From::CommandLine => {
                    return Err(from.refusal(Some(IncludeProblem::Relative)));
                }
            }
        };
        let reach = if V::READS_EVERY_HASCONFIG && conditional.is_some() {
            Reach::Conditional
        } else {
            reach
        };
        Ok(Some((target, reach)))
    }

    fn include(
        &mut self,
        target: &[u8],
        scope: Scope,
        from: From<'_>,
        depth: usize,
        reach: Reach,
        warnings: &mut Vec<Warning>,
    ) -> Result<(), DiscoverError> {
        let os =
            path::os_path(&self.cx.cwd, target).map_err(|source| DiscoverError::InvalidPath {
                path: target.to_vec(),
                source,
            })?;
        let file = ConfigFile::read(&os);
        // The depth is checked once the file is known to be there: a
        // missing one is skipped and an unreadable one fails on its own
        // account, however deep.
        if depth > MAX_INCLUDE_DEPTH
            && !matches!(file, ConfigFile::Missing | ConfigFile::Unreadable(_))
        {
            return Err(DiscoverError::IncludeDepth {
                included: target.to_vec(),
                from: from.name(),
            });
        }
        match file {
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
            ConfigFile::Data(data) => self.file(target, &data, scope, depth, reach, warnings),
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
        let flags = Flags {
            casefold,
            ..Flags::default()
        };
        Ok(match kind {
            Kind::GitDir | Kind::WorkTree => {
                let Some(repo) = &self.cx.repo else {
                    return Ok(false);
                };
                // No work tree, nothing to match, and no pattern is made.
                if kind == Kind::WorkTree && repo.work_tree.is_none() {
                    return Ok(false);
                }
                let pattern = match self.path_pattern(pattern, from, warnings)? {
                    Prepared::Pattern(p) => p,
                    // git takes the condition for true when it cannot
                    // make its pattern (`./` from the command line).
                    Prepared::Error => return Ok(true),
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
                if self.found.is_none() {
                    self.found = Some(self.find_urls(warnings)?);
                }
                self.found
                    .iter()
                    .flatten()
                    .any(|url| wildmatch(pattern, url, flags))
            }
        })
    }

    /// The first pass: every source again, for its remote URLs. It reads
    /// as the real one does, so what that prints is printed again.
    fn find_urls(&self, warnings: &mut Vec<Warning>) -> Result<Vec<Vec<u8>>, DiscoverError> {
        let mut scan = Walk::new(self.sources, self.cx, FindUrls::default());
        scan.sources(warnings)?;
        Ok(scan.visit.urls)
    }

    /// A `gitdir` or `worktree` pattern made whole: `%(prefix)/` is git's
    /// runtime prefix, `~` and `~/` the real path of `HOME` (which git dies
    /// over when it has none), `~user` and `~user/` that user's home as the
    /// system gives it (a pattern whose home is unknown goes on as
    /// written), `./` the directory holding the including file (by its
    /// real path, taken literally: only what follows it is a pattern),
    /// anything else relative gets `**/` before it, and one ending in `/`
    /// gets `**` after.
    fn path_pattern(
        &self,
        pattern: &[u8],
        from: From<'_>,
        warnings: &mut Vec<Warning>,
    ) -> Result<Prepared, DiscoverError> {
        let mut out = if let Some(rest) = pattern.strip_prefix(b"./") {
            let From::File { name, .. } = from else {
                warnings.push(Warning::RelativeIncludeCondition);
                return Ok(Prepared::Error);
            };
            let real = path::realpath(&self.cx.cwd, name, Missing::Last)?;
            [&escape_wildcards(dir_of(&real))[..], rest].concat()
        } else if let Some(home) = self.home_prefix(pattern)? {
            home
        } else if path::is_absolute(pattern) {
            pattern.to_vec()
        } else {
            [b"**/", pattern].concat()
        };
        if out.ends_with(b"/") {
            out.extend_from_slice(b"**");
        }
        Ok(Prepared::Pattern(out))
    }

    /// `pattern` with its leading `%(prefix)/` replaced by git's runtime
    /// prefix, or `~`, `~/`, `~user` or `~user/` by that home; `None` when
    /// it has none or the home is not known.
    fn home_prefix(&self, pattern: &[u8]) -> Result<Option<Vec<u8>>, DiscoverError> {
        if pattern.starts_with(b"%(prefix)/") {
            return self.cx.interpolation.expand(pattern).map(Some);
        }
        let Some(rest) = pattern.strip_prefix(b"~") else {
            return Ok(None);
        };
        let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
        let (user, tail) = rest.split_at(end);
        let home = if user.is_empty() {
            match &self.cx.interpolation.home {
                Some(home) => path::realpath(&self.cx.cwd, home, Missing::Last)?,
                None => return Ok(None),
            }
        } else {
            match user::home_of(user) {
                Some(home) => home,
                None => return Ok(None),
            }
        };
        Ok(Some([&home[..], tail].concat()))
    }
}

enum Prepared {
    Pattern(Vec<u8>),
    /// git reports an error, and takes the condition for true.
    Error,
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

/// `text` with every character a pattern would take for its own escaped,
/// so that it matches only itself.
fn escape_wildcards(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &b in text {
        if matches!(b, b'*' | b'?' | b'[' | b'\\') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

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
