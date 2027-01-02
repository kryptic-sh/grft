//! Finding the repository a command runs in, as git 2.56.1 sets one up:
//! the git dir ([`crate::search`]), its format, the work tree, where the
//! command ends up running, and the config read after setup
//! ([`crate::settings`]).
//!
//! Setup goes in steps, each deciding one thing from what the steps
//! before it found: where the git dir is; what its config says; which
//! work tree applies (a precedence table, [`choose_work_tree`]); where
//! git then runs and how it names the git dir from there; and last the
//! config checks git makes before any command. git changes directory as
//! it goes; grft never changes the process's directory, and
//! [`Repository::cwd`] reports where git would be.

use std::ffi::{
    OsStr,
    OsString,
};
use std::fs;
use std::io::{
    self,
    BufRead,
    Read,
};
use std::path::Path;

use grft_config::{
    CommandLineError,
    Entry,
    Origin,
    ParseError,
    Parser,
    ValueError,
};
use grft_hash::ObjectFormat;

use crate::config::{
    self,
    Locations,
    Scope,
};
use crate::environment::Environment;
use crate::format::{
    Format,
    FormatError,
    RefStorage,
};
use crate::include::{
    IncludeContext,
    IncludeProblem,
    RepoContext,
};
use crate::layout::{
    self,
    CommonDirError,
    Overrides,
};
use crate::path::{
    self,
    Missing,
    RealpathError,
};
use crate::safe::{
    self,
    Interpolation,
};
use crate::search::{
    self,
    Found,
    Location,
};
use crate::settings::{
    ConfigFile,
    Reader,
    SettingError,
    Settings,
};
use crate::user::OwnerContext;

/// The longest `GIT_DIR` git 2.56.1 takes, in bytes: one of 4057 is
/// refused with `'$GIT_DIR' too big` (`GIT_DIR=$(printf '%04057d' 0)
/// git rev-parse`), one of 4056 is looked at. Measured on Linux; git
/// derives it from the platform's path limit, so elsewhere it may differ.
pub const GIT_DIR_MAX: usize = 4056;

/// The name of a repository's directory inside its work tree.
pub const DOT_GIT: &[u8] = b".git";

/// Where and how to look for a repository: the working directory and the
/// variables git reads for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The directory the command runs in, absolute.
    pub cwd: Vec<u8>,
    /// `GIT_DIR`, or `--git-dir`: the git dir, with no search.
    pub git_dir: Option<Vec<u8>>,
    /// `GIT_WORK_TREE`, or `--work-tree`.
    pub work_tree: Option<Vec<u8>>,
    /// `GIT_COMMON_DIR` and `GIT_OBJECT_DIRECTORY`.
    pub overrides: Overrides,
    /// `GIT_CEILING_DIRECTORIES`: directories the search does not enter.
    pub ceiling_directories: Option<Vec<u8>>,
    /// `GIT_DISCOVERY_ACROSS_FILESYSTEM`: whether the search goes on past
    /// a filesystem boundary.
    pub across_filesystem: bool,
    /// `GIT_IMPLICIT_WORK_TREE`: whether a `GIT_DIR` with no work tree
    /// configured takes the working directory as its work tree.
    pub implicit_work_tree: bool,
    /// `--bare`: the repository is bare whatever its config says.
    pub force_bare: bool,
    /// `GIT_REFERENCE_BACKEND`: the ref storage, over the config's.
    pub ref_backend: Option<Vec<u8>>,
    /// `GIT_SHALLOW_FILE`: the shallow file, over `<common dir>/shallow`.
    pub shallow_file: Option<Vec<u8>>,
    /// Boolean variables set to no boolean, which fail setup only where
    /// git reads them: `GIT_DISCOVERY_ACROSS_FILESYSTEM` when it searches,
    /// `GIT_IMPLICIT_WORK_TREE` for a `GIT_DIR` with no work tree set.
    pub bad_booleans: Vec<BadBoolean>,
    /// Also check the settings git reads for a command that goes on to use
    /// the repository (`rev-parse` with any argument), last values only:
    /// `core.commitGraph`, `index.version`, `fetch.negotiationAlgorithm`
    /// and the rest ([`settings`](crate::settings)).
    pub repository_settings: bool,
    /// The system and global config files ([`crate::config`]).
    pub locations: Locations,
    /// The command line's config (`-c`, `GIT_CONFIG_PARAMETERS`,
    /// `GIT_CONFIG_COUNT`), or why git cannot read it, which fails setup
    /// only where git reads it.
    pub command_line: Result<Vec<Entry>, CommandLineError>,
    /// `GIT_TEST_ASSUME_DIFFERENT_OWNER`: git's test knob, honoured as git
    /// honours it, that takes every repository found by the search for
    /// someone else's, so the `safe.directory` rules can be tested by one
    /// user.
    pub assume_different_owner: bool,
    /// What the ownership check reads from the environment.
    pub owner: OwnerContext,
    /// What `~` and `%(prefix)/` in `safe.directory`, include paths and
    /// `gitdir:` and `worktree:` conditions expand to.
    pub interpolation: Interpolation,
}

/// A boolean variable set to something that is no boolean, as
/// [`Options::from_env`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadBoolean {
    pub name: &'static str,
    pub value: Vec<u8>,
}

impl BadBoolean {
    /// The error git dies with when it reads the variable.
    pub(crate) fn error(&self) -> DiscoverError {
        DiscoverError::BadEnvBool {
            name: self.name.to_owned(),
            value: self.value.clone(),
        }
    }
}

/// The variables [`Options::from_env`] reads.
pub mod vars {
    pub const GIT_DIR: &str = "GIT_DIR";
    pub const GIT_WORK_TREE: &str = "GIT_WORK_TREE";
    pub const GIT_COMMON_DIR: &str = "GIT_COMMON_DIR";
    pub const GIT_OBJECT_DIRECTORY: &str = "GIT_OBJECT_DIRECTORY";
    pub const GIT_ALTERNATE_OBJECT_DIRECTORIES: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";
    pub const GIT_CEILING_DIRECTORIES: &str = "GIT_CEILING_DIRECTORIES";
    pub const GIT_DISCOVERY_ACROSS_FILESYSTEM: &str = "GIT_DISCOVERY_ACROSS_FILESYSTEM";
    pub const GIT_IMPLICIT_WORK_TREE: &str = "GIT_IMPLICIT_WORK_TREE";
    pub const GIT_REFERENCE_BACKEND: &str = "GIT_REFERENCE_BACKEND";
    pub const GIT_SHALLOW_FILE: &str = "GIT_SHALLOW_FILE";
    pub const GIT_TEST_ASSUME_DIFFERENT_OWNER: &str = "GIT_TEST_ASSUME_DIFFERENT_OWNER";
    pub const SUDO_UID: &str = "SUDO_UID";
    pub const HOME: &str = "HOME";
}

impl Options {
    /// Search from `cwd` with no variables set and no environment: no
    /// config file outside the repository is read, nor `HOME`. A program
    /// using grft as git would use [`from_env`](Self::from_env), which
    /// reads the protected configuration.
    pub fn new(cwd: &Path) -> Self {
        Self {
            cwd: path::from_os(cwd),
            git_dir: None,
            work_tree: None,
            overrides: Overrides::default(),
            ceiling_directories: None,
            across_filesystem: false,
            implicit_work_tree: true,
            force_bare: false,
            ref_backend: None,
            shallow_file: None,
            bad_booleans: Vec::new(),
            repository_settings: false,
            locations: Locations::default(),
            command_line: Ok(Vec::new()),
            assume_different_owner: false,
            owner: OwnerContext::default(),
            interpolation: Interpolation::default(),
        }
    }

    /// These options with no system or global config file read: only the
    /// repository's own and the command line's. This drops the
    /// protected configuration's `safe.directory` and
    /// `safe.bareRepository` too, so a repository someone else owns is
    /// refused whatever those files say, and a bare one is used whatever
    /// they say; for a caller that knows it wants exactly that.
    #[must_use]
    pub fn without_config_files(mut self) -> Self {
        self.locations = Locations::default();
        self
    }

    /// The error for the boolean variable `name` when it was set to no
    /// boolean.
    pub(crate) fn bad_boolean(&self, name: &str) -> Option<DiscoverError> {
        self.bad_booleans
            .iter()
            .find(|bad| bad.name == name)
            .map(BadBoolean::error)
    }

    /// Search from `env`'s working directory with its variables, as git
    /// reads them. A working directory that cannot be read is an error, as
    /// in git; a boolean variable that is no boolean is kept in
    /// [`bad_booleans`](Self::bad_booleans), for setup to refuse where git
    /// reads it. The protected configuration is read from where `env`
    /// says, as git reads it: the system file (`GIT_CONFIG_SYSTEM`, else
    /// [`PLATFORM_SYSTEM_CONFIG`](crate::config::PLATFORM_SYSTEM_CONFIG);
    /// a caller that can ask the installed git for its own sets
    /// [`locations`](Self::locations) from [`Locations::from_env`]), the
    /// global files and the command line, so `safe.directory` and
    /// `safe.bareRepository` there apply.
    /// [`without_config_files`](Self::without_config_files) opts out of the
    /// files. git's runtime
    /// prefix, for `%(prefix)/`, is the caller's to give ([`Interpolation`]).
    pub fn from_env(env: &Environment) -> Result<Self, DiscoverError> {
        let cwd = env.cwd().map_err(|e| DiscoverError::Cwd(copy_error(e)))?;
        let var = |name: &str| env.var(name).map(OsStr::to_owned);
        let bytes = |name| var(name).map(|v| path::from_arg(&v));
        let mut bad_booleans = Vec::new();
        let mut boolean = |name, default| {
            env_bool(&var, name, default).unwrap_or_else(|bad| {
                bad_booleans.push(bad);
                default
            })
        };
        let across_filesystem = boolean(vars::GIT_DISCOVERY_ACROSS_FILESYSTEM, false);
        let implicit_work_tree = boolean(vars::GIT_IMPLICIT_WORK_TREE, true);
        let assume_different_owner = boolean(vars::GIT_TEST_ASSUME_DIFFERENT_OWNER, false);
        let home = var(vars::HOME).map(|v| path::from_path_env(&v));
        Ok(Self {
            git_dir: bytes(vars::GIT_DIR),
            work_tree: bytes(vars::GIT_WORK_TREE),
            overrides: Overrides {
                common_dir: bytes(vars::GIT_COMMON_DIR),
                object_directory: bytes(vars::GIT_OBJECT_DIRECTORY),
            },
            ceiling_directories: bytes(vars::GIT_CEILING_DIRECTORIES),
            across_filesystem,
            implicit_work_tree,
            bad_booleans,
            ref_backend: bytes(vars::GIT_REFERENCE_BACKEND),
            shallow_file: bytes(vars::GIT_SHALLOW_FILE),
            locations: Locations::from_env(env, config::PLATFORM_SYSTEM_CONFIG)?,
            command_line: config::command_line_from_env(env),
            assume_different_owner,
            owner: OwnerContext {
                sudo_uid: bytes(vars::SUDO_UID),
                // Compared as it is, unlike the `~` below.
                home: var(vars::HOME).map(|v| path::from_arg(&v)),
            },
            interpolation: Interpolation {
                home,
                runtime_prefix: None,
            },
            ..Self::new(cwd)
        })
    }
}

/// An I/O error as a value of its own: the same OS error, or the same kind
/// and message.
fn copy_error(e: &io::Error) -> io::Error {
    e.raw_os_error().map_or_else(
        || io::Error::new(e.kind(), e.to_string()),
        io::Error::from_raw_os_error,
    )
}

/// The boolean variable `name`, `default` when unset, read as git reads
/// a config boolean (`true`, `no`, `1`, an empty value for false, ...).
pub fn env_bool(
    var: &dyn Fn(&str) -> Option<OsString>,
    name: &'static str,
    default: bool,
) -> Result<bool, BadBoolean> {
    let Some(value) = var(name) else {
        return Ok(default);
    };
    let value = path::from_arg(&value);
    config_bool(&value).ok_or(BadBoolean { name, value })
}

/// `value` as git reads a boolean. grft-config reads booleans from
/// entries, so the value is put in one, quoted so that every byte reaches
/// the value as it is.
fn config_bool(value: &[u8]) -> Option<bool> {
    let mut data = b"[v]\n\tv = \"".to_vec();
    for &b in value {
        match b {
            b'\\' => data.extend_from_slice(b"\\\\"),
            b'"' => data.extend_from_slice(b"\\\""),
            b'\n' => data.extend_from_slice(b"\\n"),
            _ => data.push(b),
        }
    }
    data.extend_from_slice(b"\"\n");
    let mut entries = Parser::file(&data, Path::new(""));
    match entries.next() {
        Some(Ok(entry)) if entry.value() == Some(value) => entry.bool().ok(),
        _ => None,
    }
}

/// Something git warns about while setting up, and carries on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Warning {
    #[error("core.bare and core.worktree do not make sense")]
    BareWithWorkTree,
    /// A config file that exists but cannot be opened.
    #[error("unable to access '{}': {}", path::display(.path), .reason)]
    Unreadable { path: Vec<u8>, reason: String },
    /// `core.fsyncObjectFiles` is set.
    #[error("core.fsyncObjectFiles is deprecated; use core.fsync instead")]
    FsyncObjectFilesDeprecated,
    /// `core.fsync` names a component git does not know.
    #[error("ignoring unknown core.fsync component '{}'", path::display(.0))]
    UnknownFsyncComponent(Vec<u8>),
    /// `core.fsync` has a `-` with no component after it.
    #[error("invalid value for variable core.fsync")]
    InvalidFsync,
    /// `core.fsyncMethod` names no method git knows.
    #[error("ignoring unknown core.fsyncMethod value '{}'", path::display(.0))]
    UnknownFsyncMethod(Vec<u8>),
    /// A `safe.directory` entry that is relative, and so ignored.
    #[error("safe.directory '{}' not absolute", path::display(.0))]
    SafeDirectoryNotAbsolute(Vec<u8>),
    /// An `includeIf` condition starting `./` from the command line, which
    /// git reports as an error and then takes for true.
    #[error("relative config include conditionals must come from files")]
    RelativeIncludeCondition,
    /// Git for Windows could not find who owns a path, which it reports
    /// as an error and goes on taking the path for someone else's.
    #[error("{0}")]
    OwnerUnknown(String),
}

impl Warning {
    /// The level git reports it at: `warning`, or `error` for one git
    /// reports as an error and carries on.
    pub const fn level(&self) -> &'static str {
        match self {
            Self::OwnerUnknown(_) | Self::RelativeIncludeCondition => "error",
            _ => "warning",
        }
    }
}

/// Why no repository could be used. `Display` is git's message, which it
/// prints after `fatal: `.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DiscoverError {
    #[error("Unable to read current working directory: {}", path::os_error_message(.0))]
    Cwd(io::Error),
    /// [`Options::cwd`] is not absolute; grft never resolves a path
    /// against the process's own directory.
    #[error("the working directory '{}' is not absolute", path::display(.0))]
    RelativeCwd(Vec<u8>),
    #[error("not a git repository (or any of the parent directories): .git")]
    NotARepository,
    #[error(
        "not a git repository (or any parent up to mount point {})\nStopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).",
        path::display(.0)
    )]
    MountPoint(Vec<u8>),
    /// `GIT_DIR` names no repository.
    #[error("not a git repository: '{}'", path::display(.0))]
    NotAGitDir(Vec<u8>),
    /// `GIT_DIR` is longer than [`GIT_DIR_MAX`].
    #[error("'$GIT_DIR' too big")]
    GitDirTooBig,
    #[error("failed to stat '{}': {}", path::display(.path), path::os_error_message(.source))]
    Stat { path: Vec<u8>, source: io::Error },
    #[error("error reading '{}'", path::display(.0))]
    ErrorReading(Vec<u8>),
    #[error("not a regular file: '{}'", path::display(.0))]
    NotARegularFile(Vec<u8>),
    #[error("error opening '{}': {}", path::display(.path), path::os_error_message(.source))]
    GitfileOpen { path: Vec<u8>, source: io::Error },
    #[error("too large to be a .git file: '{}'", path::display(.0))]
    GitfileTooLarge(Vec<u8>),
    #[error("error reading {}", path::display(.0))]
    GitfileRead(Vec<u8>),
    #[error("invalid gitfile format: {}", path::display(.0))]
    GitfileFormat(Vec<u8>),
    #[error("no path in gitfile: {}", path::display(.0))]
    GitfileNoPath(Vec<u8>),
    #[error("gitfile does not point to a valid repository: {}", path::display(.0))]
    GitfileNotARepository(Vec<u8>),
    /// A path the OS cannot name (on Windows, bytes that are not UTF-8).
    #[error("Invalid path '{}': {}", path::display(.path), path::os_error_message(.source))]
    InvalidPath { path: Vec<u8>, source: io::Error },
    #[error(transparent)]
    Realpath(#[from] RealpathError),
    #[error("cannot chdir to '{}': {}", path::display(.path), path::os_error_message(.source))]
    Chdir { path: Vec<u8>, source: io::Error },
    #[error(transparent)]
    CommonDir(#[from] CommonDirError),
    #[error(transparent)]
    Format(#[from] FormatError),
    #[error("bad boolean environment value '{}' for '{name}'", path::display(.value))]
    BadEnvBool { name: String, value: Vec<u8> },
    #[error("unknown ref storage format: '{}'", path::display(.0))]
    UnknownRefStorage(Vec<u8>),
    /// The config read once the repository is set up refuses a value or
    /// cannot be read.
    #[error(transparent)]
    Setting(#[from] SettingError),
    /// The command line's config cannot be read, for the reason
    /// [`errors`](Self::errors) gives.
    #[error("unable to parse command-line config")]
    CommandLine(CommandLineError),
    /// The repository found is not the user's, and `safe.directory` does
    /// not take it. `path` is its work tree, or the git dir of a bare
    /// repository; `report` is what Git for Windows adds about who owns
    /// what (empty elsewhere).
    #[error(
        "detected dubious ownership in repository at '{}'\n{report}To add an exception for this directory, call:\n\n\tgit config --global --add safe.directory {}",
        path::display(.path),
        path::display(&safe::shell_word(.path))
    )]
    DubiousOwnership { path: Vec<u8>, report: String },
    /// A bare repository the search found, under
    /// `safe.bareRepository=explicit`.
    #[error("cannot use bare repository '{}' (safe.bareRepository is 'explicit')", path::display(.0))]
    BareRepositoryNotAllowed(Vec<u8>),
    /// An include line git refuses (with the `error:` line
    /// [`errors`](Self::errors) gives, or after a warning for a directory),
    /// named as a bad config line.
    #[error("bad config line {line} in file {}", path::display(.path))]
    IncludeLine {
        problem: Option<IncludeProblem>,
        path: Vec<u8>,
        line: usize,
    },
    /// An include line from stdin or a blob that git refuses.
    #[error("bad config line {line}{}", .origin.phrase())]
    IncludeOriginLine {
        problem: Option<IncludeProblem>,
        origin: Origin,
        line: usize,
    },
    /// A config file named explicitly (`--file`, `--global`, etc.) could
    /// not be read.
    #[error("unable to read config file '{}': {}", path::display(.path), path::os_error_message(.source))]
    ConfigFileUnreadable { path: Vec<u8>, source: io::Error },
    /// `$HOME` is unset when `--global` needs it.
    #[error("$HOME not set")]
    HomeNotSet,
    /// An include from the command line git refuses.
    #[error("unable to parse command-line config")]
    CommandLineInclude(Option<IncludeProblem>),
    /// Includes more than [`MAX_INCLUDE_DEPTH`](crate::include::MAX_INCLUDE_DEPTH)
    /// deep: `included` from `from`.
    #[error(
        "exceeded maximum include depth ({}) while including\n\t{}\nfrom\n\t{}\nThis might be due to circular includes.",
        crate::include::MAX_INCLUDE_DEPTH,
        path::display(.included),
        path::display(.from)
    )]
    IncludeDepth { included: Vec<u8>, from: Vec<u8> },
    /// A `remote.<name>.url` in a file an `includeIf` brings in, where a
    /// `hasconfig:remote.*.url` condition is being decided.
    #[error(
        "remote URLs cannot be configured in file directly or indirectly included by includeIf.hasconfig:remote.*.url"
    )]
    RemoteUrlInHasconfigInclude,
    /// A `~user` in `safe.directory` naming no user, or `~` with no
    /// `HOME`.
    #[error("failed to expand user dir in: '{}'", path::display(.0))]
    ExpandUserDir(Vec<u8>),
    /// A path starting `%(prefix)/` (a `safe.directory` value, an include
    /// path or a `gitdir:` or `worktree:` condition), with no runtime
    /// prefix given ([`Interpolation::runtime_prefix`]): grft has no
    /// install of its own, so git's is needed, and a caller that can ask
    /// the installed git sets it and sets up again.
    #[error("cannot expand '{}': git's runtime prefix is not known (grft takes it from the git GRFT_GIT names)", path::display(.0))]
    NoRuntimePrefix(Vec<u8>),
}

impl DiscoverError {
    /// The `error:` lines git prints before the `fatal:` line with this
    /// error's message: what is wrong with the entry it then names.
    pub fn errors(&self) -> Vec<String> {
        match self {
            Self::Format(FormatError::Entry { problem, .. }) => vec![problem.to_string()],
            Self::Setting(e) => e.errors(),
            Self::CommandLine(e) => vec![e.to_string()],
            Self::IncludeLine { problem, .. }
            | Self::IncludeOriginLine { problem, .. }
            | Self::CommandLineInclude(problem) => {
                problem.iter().map(ToString::to_string).collect()
            }
            _ => Vec::new(),
        }
    }
}

impl From<ParseError> for DiscoverError {
    fn from(e: ParseError) -> Self {
        Self::Format(e.into())
    }
}

impl From<ValueError> for DiscoverError {
    fn from(e: ValueError) -> Self {
        Self::Format(e.into())
    }
}

/// A repository as git sets it up for a command. Paths are in git's form
/// ([`crate::path`]) and, where relative, relative to [`cwd`](Self::cwd).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    cwd: Vec<u8>,
    git_dir: Vec<u8>,
    git_dir_var: Option<Vec<u8>>,
    common_dir: Vec<u8>,
    work_tree: Option<Vec<u8>>,
    prefix: Option<Vec<u8>>,
    bare_config: Option<bool>,
    quote_path: bool,
    abbrev: Option<usize>,
    commit_graph: bool,
    multi_pack_index: bool,
    format: Format,
    shallow_file: Option<Vec<u8>>,
}

impl Repository {
    /// The directory git is in once set up: the top of the work tree when
    /// the command ran inside it, else where it ran.
    pub fn cwd(&self) -> &[u8] {
        &self.cwd
    }

    /// The git dir, as git holds it: `.git`, or a path the search or a
    /// gitfile gave, or `GIT_DIR` as set.
    pub fn git_dir(&self) -> &[u8] {
        &self.git_dir
    }

    /// `GIT_DIR` as git sets it for the command and the programs it runs:
    /// the git dir found, or the variable as given; `None` when git found
    /// `.git` at the top of the work tree and left the variable unset.
    pub fn git_dir_var(&self) -> Option<&[u8]> {
        self.git_dir_var.as_deref()
    }

    /// The git dir as `git rev-parse --git-dir` reports it: `GIT_DIR` as
    /// git set it, else `.git` at the top of the work tree, else the real
    /// path of `.git` in [`cwd`](Self::cwd) (as far as it exists).
    pub fn reported_git_dir(&self) -> Result<Vec<u8>, RealpathError> {
        match self.git_dir_var() {
            Some(dir) => Ok(dir.to_vec()),
            None if self.prefix.is_none() => Ok(DOT_GIT.to_vec()),
            None => self.dot_git_here(),
        }
    }

    /// The git dir by its real path, as `git rev-parse --absolute-git-dir`
    /// reports it.
    pub fn absolute_git_dir(&self) -> Result<Vec<u8>, RealpathError> {
        let dir = self
            .git_dir_var()
            .or_else(|| self.prefix.is_none().then_some(DOT_GIT));
        match dir {
            Some(dir) => path::realpath(&self.cwd, dir, Missing::Last),
            None => self.dot_git_here(),
        }
    }

    /// `.git` in [`cwd`](Self::cwd), by its real path as far as it exists.
    fn dot_git_here(&self) -> Result<Vec<u8>, RealpathError> {
        path::realpath(&self.cwd, &path::join(&self.cwd, DOT_GIT), Missing::Any)
    }

    /// The common directory: the main repository's git dir for a linked
    /// worktree, else the git dir.
    pub fn common_dir(&self) -> &[u8] {
        &self.common_dir
    }

    /// The work tree, by its real path; `None` for a bare repository or a
    /// git dir with no work tree.
    pub fn work_tree(&self) -> Option<&[u8]> {
        self.work_tree.as_deref()
    }

    /// Where the command ran, relative to the top of the work tree, with a
    /// `/` at the end (`a/b/`); `None` at the top or outside the work tree.
    pub fn prefix(&self) -> Option<&[u8]> {
        self.prefix.as_deref()
    }

    /// Whether the repository is bare: `core.bare` is not false (or
    /// `--bare` was given), and there is no work tree.
    pub fn is_bare(&self) -> bool {
        self.bare_config != Some(false) && self.work_tree.is_none()
    }

    /// `core.bare` as git ends up holding it: from `--bare`, the config,
    /// or `None` when nothing says (which git reads as bare).
    pub const fn bare_config(&self) -> Option<bool> {
        self.bare_config
    }

    /// Whether `core.quotePath` is enabled (git's default is `true`).
    pub const fn quote_path(&self) -> bool {
        self.quote_path
    }

    /// The configured minimum abbreviation length from `core.abbrev`
    /// (`Some(7)` for `auto` or unset, `None` for `no`/`false`/`off`/empty).
    pub const fn abbrev(&self) -> Option<usize> {
        self.abbrev
    }

    /// Whether `core.commitGraph` is enabled (git's default is `true`).
    pub const fn commit_graph(&self) -> bool {
        self.commit_graph
    }

    /// Whether `core.multiPackIndex` is enabled (git's default is `true`).
    pub const fn multi_pack_index(&self) -> bool {
        self.multi_pack_index
    }

    /// The repository format read from its config.
    pub const fn format(&self) -> &Format {
        &self.format
    }

    /// The hash the repository names its objects with.
    pub const fn object_format(&self) -> ObjectFormat {
        self.format.object_format
    }

    /// `extensions.compatObjectFormat`.
    pub const fn compat_object_format(&self) -> Option<ObjectFormat> {
        self.format.compat_object_format
    }

    /// How the repository stores its refs.
    pub const fn ref_storage(&self) -> RefStorage {
        self.format.ref_storage
    }

    /// Whether [`cwd`](Self::cwd) is inside the git dir. A git dir whose
    /// path no longer resolves is an error, as in git.
    pub fn is_inside_git_dir(&self) -> Result<bool, DiscoverError> {
        self.is_inside(&self.git_dir)
    }

    /// Whether [`cwd`](Self::cwd) is inside the work tree.
    pub fn is_inside_work_tree(&self) -> Result<bool, DiscoverError> {
        match &self.work_tree {
            Some(tree) => self.is_inside(tree),
            None => Ok(false),
        }
    }

    fn is_inside(&self, dir: &[u8]) -> Result<bool, DiscoverError> {
        let real = path::realpath(&self.cwd, dir, Missing::Last)?;
        Ok(path::dir_inside_of(&self.cwd, &real).is_some())
    }

    /// Whether the repository is shallow: its shallow file
    /// (`GIT_SHALLOW_FILE`, else `<common dir>/shallow`) can be opened.
    /// Each line must start with an object ID, or git refuses the file.
    /// git reads it in pieces of at most [`SHALLOW_PIECE_MAX`] bytes, each
    /// ending at a newline if one comes first, so a longer line is several
    /// pieces and each must start with an ID.
    pub fn is_shallow(&self) -> Result<bool, ShallowError> {
        let file = match &self.shallow_file {
            Some(file) if file.is_empty() => return Ok(false),
            Some(file) => file.clone(),
            None => [&self.common_dir[..], b"/shallow"].concat(),
        };
        let Ok(os) = path::os_path(&self.cwd, &file) else {
            return Ok(false);
        };
        // A directory is no shallow file to git, which cannot open one.
        let Ok(file) = fs::File::open(os) else {
            return Ok(false);
        };
        if file.metadata().is_ok_and(|meta| meta.is_dir()) {
            return Ok(false);
        }
        let hex_len = self.object_format().hex_len();
        let mut reader = io::BufReader::new(file);
        let mut piece = Vec::new();
        loop {
            piece.clear();
            let read = (&mut reader)
                .take(SHALLOW_PIECE_MAX)
                .read_until(b'\n', &mut piece);
            match read {
                Ok(0) | Err(_) => return Ok(true),
                Ok(_) => {}
            }
            let id = piece.get(..hex_len);
            if !id.is_some_and(|id| id.iter().all(u8::is_ascii_hexdigit)) {
                // git prints the piece as a C string.
                let shown = piece.split(|&b| b == 0).next().unwrap_or_default();
                return Err(ShallowError(shown.to_vec()));
            }
        }
    }

    /// The repository context used when evaluating `includeIf` conditions.
    pub fn include_context(&self) -> RepoContext {
        RepoContext {
            git_dir: path::join(&self.cwd, &self.git_dir),
            git_dir_real: path::realpath(&self.cwd, &self.git_dir, Missing::Last).ok(),
            work_tree: self.work_tree.clone(),
            branch: head_branch(
                &self.cwd,
                &self.git_dir,
                &self.common_dir,
                self.format.ref_storage,
                self.format.object_format,
            ),
        }
    }
}

/// The longest piece of the shallow file git reads at once: its line
/// buffer's size, less the NUL. `git rev-parse --is-shallow-repository`
/// refuses a shallow file whose line is an ID and 1000 more letters `z`,
/// and takes one with 900.
pub const SHALLOW_PIECE_MAX: u64 = 1023;

/// A shallow file line that does not start with an object ID. `Display`
/// is git's message, the line with its newline.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("bad shallow line: {}", path::display(.0))]
#[non_exhaustive]
pub struct ShallowError(pub Vec<u8>);

/// What setting up a repository gave: what git warned about on the way,
/// in order, and the repository or why there is none. git prints the
/// warnings whether or not setup then fails; [`report`](Self::report)
/// gives everything git prints.
#[derive(Debug)]
pub struct Discovery {
    pub warnings: Vec<Warning>,
    pub result: Result<Repository, DiscoverError>,
}

impl Discovery {
    /// What git writes to stderr for this setup, as git writes it: a
    /// `warning: ` line for each warning, then for a failure its `error: `
    /// lines and the `fatal: ` line (exit code 128).
    pub fn report(&self) -> Vec<u8> {
        report(&self.warnings, self.result.as_ref().err())
    }
}

/// What git writes to stderr for `warnings` and then, if there is one,
/// the failure `error`: each warning at its level, then the failure's
/// `error: ` lines and its `fatal: ` line.
pub fn report(warnings: &[Warning], error: Option<&DiscoverError>) -> Vec<u8> {
    let mut out = Vec::new();
    for warning in warnings {
        out.extend(report_line(warning.level(), warning.to_string().as_bytes()));
    }
    if let Some(e) = error {
        for line in e.errors() {
            out.extend(report_line("error", line.as_bytes()));
        }
        out.extend(report_line("fatal", e.to_string().as_bytes()));
    }
    out
}

/// The longest message line git writes, its newline aside: git formats
/// each into a buffer of 4096 bytes, its terminating NUL included, and
/// cuts what does not fit.
pub const REPORT_LINE_MAX: usize = 4095;

/// One line of a message as git reports it: `<level>: <message>`, cut to
/// [`REPORT_LINE_MAX`] bytes, then a newline, with each control
/// character but a tab and a newline written as `?`, as git writes them.
pub fn report_line(level: &str, message: &[u8]) -> Vec<u8> {
    let mut out = format!("{level}: ").into_bytes();
    out.extend_from_slice(message);
    out.truncate(REPORT_LINE_MAX);
    for b in &mut out {
        let control = *b < 0x20 || *b == 0x7f;
        if control && *b != b'\t' && *b != b'\n' {
            *b = b'?';
        }
    }
    out.push(b'\n');
    out
}

/// Find and read the repository `opts` describe, as git sets one up for a
/// command that needs a repository. This gives the outcome alone: for the
/// warnings git prints, on success or failure, and the `error:` lines of
/// a failure, use [`discover_with_warnings`] and [`Discovery::report`].
pub fn discover(opts: &Options) -> Result<Repository, DiscoverError> {
    discover_with_warnings(opts).result
}

/// [`discover`], with what git warned about whether or not it succeeded.
pub fn discover_with_warnings(opts: &Options) -> Discovery {
    let mut warnings = Vec::new();
    let result = set_up(opts, &mut warnings);
    // git warns about a deprecated key once per process, however many
    // entries (and reads of the config) name it.
    let mut deprecated_seen = false;
    warnings.retain(|warning| {
        *warning != Warning::FsyncObjectFilesDeprecated
            || !std::mem::replace(&mut deprecated_seen, true)
    });
    Discovery { warnings, result }
}

/// Every step of setup, warnings going to `warnings` as git prints them.
fn set_up(opts: &Options, warnings: &mut Vec<Warning>) -> Result<Repository, DiscoverError> {
    if !path::is_absolute(&opts.cwd) {
        return Err(DiscoverError::RelativeCwd(opts.cwd.clone()));
    }
    let start = real_cwd(&opts.cwd)?;
    let location = search::locate(opts, &start)?;
    if location.found != Found::Variable {
        safe::check(opts, &start, &location, warnings)?;
    }
    let common = CommonDir::of(&location, opts)?;
    let mut format = read_format(&location, &common, warnings)?;
    if opts.work_tree.is_some() && location.found != Found::Variable {
        // git reads the config once more before it takes GIT_WORK_TREE;
        // only a file it cannot read shows, by a second warning.
        let start_is_dir = start == location.dir;
        let name = |rep: &[u8]| {
            if start_is_dir {
                rep.to_vec()
            } else {
                absolute(&location.dir, rep)
            }
        };
        warn_unreadable(
            &location.dir,
            &name(&common.rep),
            &format,
            &name(&location.git_dir),
            warnings,
        );
    }
    let choice = choose_work_tree(location.found, opts, &format);
    let git_dir_abs = absolute(&location.dir, &location.git_dir);
    let work_tree = match choice.tree {
        Tree::Given(tree) => Some(path::realpath(&start, tree, Missing::Last)?),
        Tree::Setting(tree) => Some(enter_setting(&git_dir_abs, tree)?),
        Tree::Implicit => {
            if let Some(bad) = opts.bad_boolean(vars::GIT_IMPLICIT_WORK_TREE) {
                return Err(bad);
            }
            opts.implicit_work_tree.then(|| start.clone())
        }
        Tree::HoldingDir => Some(location.dir.clone()),
        Tree::None => None,
    };
    let holding_dir = matches!(choice.tree, Tree::HoldingDir);
    let warn_bare_with_work_tree = choice.warn_bare_with_work_tree;
    if let Some(backend) = &opts.ref_backend {
        let (name, payload) = split_payload(backend);
        format.ref_storage = RefStorage::from_name(name)
            .ok_or_else(|| DiscoverError::UnknownRefStorage(name.to_vec()))?;
        format.ref_storage_payload = payload.map(<[u8]>::to_vec);
    }
    if warn_bare_with_work_tree {
        warnings.push(Warning::BareWithWorkTree);
    }
    let (cwd, prefix) = where_git_runs(&start, work_tree.as_deref());
    // git names the git dir as it found it while it runs where it found
    // it, and absolutely once it has moved.
    let keep_relative = match location.found {
        Found::Variable => cwd == start,
        Found::Gitfile => true,
        Found::DotGit => cwd == location.dir && (start == location.dir || holding_dir),
        Found::ItSelf => cwd == location.dir && start == location.dir,
    };
    // Once it has moved, git holds the git dir by its real path, an
    // absolute `GIT_DIR` through a link included (`GIT_DIR=/link/.git
    // GIT_WORK_TREE=/link git -C /link/a rev-parse --git-dir` prints the
    // real path; from `/link` itself, `/link/.git`).
    let git_dir = if keep_relative {
        location.git_dir.clone()
    } else {
        git_dir_abs
    };
    let common_dir = if common.elsewhere {
        common.rep.clone()
    } else {
        git_dir.clone()
    };
    let settings = read_settings(
        &cwd,
        &common_dir,
        &git_dir,
        work_tree.as_deref(),
        &format,
        opts,
        warnings,
    )?;
    let git_dir_var =
        (location.found != Found::DotGit || git_dir != DOT_GIT).then(|| git_dir.clone());
    Ok(Repository {
        cwd,
        git_dir,
        git_dir_var,
        common_dir,
        work_tree,
        prefix,
        bare_config: settings.bare.or_else(|| opts.force_bare.then_some(true)),
        quote_path: settings.quote_path,
        abbrev: settings.abbrev,
        commit_graph: settings.commit_graph,
        multi_pack_index: settings.multi_pack_index,
        format,
        shallow_file: opts.shallow_file.clone(),
    })
}

/// The working directory as git's `getcwd` gives it: its real path. The
/// kernel gives git that path even when a directory above can no longer
/// be looked at; grft resolves the path it was given, and keeps it as
/// given when it cannot (for the search to fail where git does).
fn real_cwd(cwd: &[u8]) -> Result<Vec<u8>, DiscoverError> {
    let os = path::to_os(cwd).map_err(DiscoverError::Cwd)?;
    match fs::canonicalize(os) {
        Ok(real) => Ok(path::from_os(&real)),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(cwd.to_vec()),
        Err(e) => Err(DiscoverError::Cwd(e)),
    }
}

/// `rep` (relative to the real directory `dir`) by its real path, as far
/// as it exists; as joined when it does not resolve at all.
fn absolute(dir: &[u8], rep: &[u8]) -> Vec<u8> {
    path::realpath(dir, rep, Missing::Last).unwrap_or_else(|_| path::join(dir, rep))
}

/// The common directory, as the repository's config is first read from it.
struct CommonDir {
    /// Relative to [`Location::dir`] like the git dir, or absolute.
    rep: Vec<u8>,
    /// Set by `GIT_COMMON_DIR` or a `commondir` file, rather than being
    /// the git dir: a linked worktree's.
    elsewhere: bool,
}

impl CommonDir {
    fn of(location: &Location, opts: &Options) -> Result<Self, DiscoverError> {
        let (rep, elsewhere) =
            layout::common_dir(&location.dir, &location.git_dir, &opts.overrides)?;
        Ok(Self { rep, elsewhere })
    }
}

/// `dir` (a directory as git holds it) and `file` in it, as git names the
/// pair in messages.
fn file_in(dir: &[u8], file: &[u8]) -> Vec<u8> {
    let mut out = dir.to_vec();
    if !out.last().is_some_and(|&b| path::is_dir_sep(b)) {
        out.push(b'/');
    }
    out.extend_from_slice(file);
    out
}

/// `path` for the OS, or the error naming it.
fn os(path: &[u8]) -> Result<std::path::PathBuf, DiscoverError> {
    path::to_os(path)
        .map(std::borrow::Cow::into_owned)
        .map_err(|source| DiscoverError::InvalidPath {
            path: path.to_vec(),
            source,
        })
}

/// The config file `name` (relative to `dir`).
fn config_file(dir: &[u8], name: &[u8]) -> Result<ConfigFile, DiscoverError> {
    Ok(ConfigFile::read(&os(&path::join(dir, name))?))
}

/// The repository format, from the common dir's config and, with
/// `extensions.worktreeConfig`, the git dir's `config.worktree`. A file
/// that cannot be read is warned about and read as empty.
fn read_format(
    location: &Location,
    common: &CommonDir,
    warnings: &mut Vec<Warning>,
) -> Result<Format, DiscoverError> {
    let name = file_in(&common.rep, b"config");
    let mut format = match config_file(&location.dir, &name)? {
        ConfigFile::Data(data) => Format::read(&data, &os(&name)?)?,
        other => {
            warnings.extend(other.warning(&name));
            Format::default()
        }
    };
    format.verify()?;
    // A linked worktree takes core.bare and core.worktree from the main
    // repository's config only with extensions.worktreeConfig, which
    // adds its own config.worktree over them.
    if common.elsewhere && !format.worktree_config {
        format.bare = None;
        format.work_tree = None;
    }
    if format.worktree_config {
        let name = file_in(&location.git_dir, b"config.worktree");
        match config_file(&location.dir, &name)? {
            ConfigFile::Data(data) => format.read_worktree_settings(&data, &os(&name)?)?,
            other => warnings.extend(other.warning(&name)),
        }
    }
    Ok(format)
}

/// Warn about the config files git cannot read, named from the
/// directory `dir`: the common dir's config, and `config.worktree` when
/// the format reads it.
fn warn_unreadable(
    dir: &[u8],
    common: &[u8],
    format: &Format,
    git_dir: &[u8],
    warnings: &mut Vec<Warning>,
) {
    let mut names = vec![file_in(common, b"config")];
    if format.worktree_config {
        names.push(file_in(git_dir, b"config.worktree"));
    }
    for name in names {
        if let Ok(file) = config_file(dir, &name) {
            warnings.extend(file.warning(&name));
        }
    }
}

/// Which work tree applies, before any path is resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tree<'a> {
    /// `GIT_WORK_TREE`, relative to the working directory.
    Given(&'a [u8]),
    /// `core.worktree`, relative to the git dir.
    Setting(&'a [u8]),
    /// For a `GIT_DIR` with no work tree set: the working directory,
    /// unless `GIT_IMPLICIT_WORK_TREE` is false.
    Implicit,
    /// The directory holding `.git`.
    HoldingDir,
    /// None: the repository is bare, or only a git dir.
    None,
}

/// The work tree decided, and whether git warns that the config asks for
/// both a bare repository and a work tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Choice<'a> {
    tree: Tree<'a>,
    warn_bare_with_work_tree: bool,
}

/// The work tree, by git's precedence: `GIT_WORK_TREE`; then `--bare`;
/// then `core.bare` (which overrides `core.worktree` with a warning); then
/// `core.worktree`; then, for `GIT_DIR`, the working directory unless
/// `GIT_IMPLICIT_WORK_TREE` is false; then, for a `.git` found by the
/// search, the directory holding it; else none.
fn choose_work_tree<'a>(found: Found, opts: &'a Options, format: &'a Format) -> Choice<'a> {
    let choice = |tree| Choice {
        tree,
        warn_bare_with_work_tree: false,
    };
    if let Some(tree) = &opts.work_tree {
        return choice(Tree::Given(tree));
    }
    if opts.force_bare {
        return choice(Tree::None);
    }
    if format.bare == Some(true) {
        return Choice {
            tree: Tree::None,
            warn_bare_with_work_tree: format.work_tree.is_some(),
        };
    }
    if let Some(tree) = &format.work_tree {
        return choice(Tree::Setting(tree));
    }
    choice(match found {
        Found::Variable => Tree::Implicit,
        Found::ItSelf => Tree::None,
        Found::DotGit | Found::Gitfile => Tree::HoldingDir,
    })
}

/// The work tree `core.worktree` names: an absolute path as git resolves
/// any (its last component may be missing); a relative one is entered
/// from the git dir `git_dir` (a real path), so all of it must exist.
fn enter_setting(git_dir: &[u8], tree: &[u8]) -> Result<Vec<u8>, DiscoverError> {
    if path::is_absolute(tree) {
        return Ok(path::realpath(git_dir, tree, Missing::Last)?);
    }
    let chdir = |source| DiscoverError::Chdir {
        path: tree.to_vec(),
        source,
    };
    // `chdir("")`: no such directory, or on Windows not a name at all.
    if tree.is_empty() {
        let kind = if cfg!(windows) {
            io::ErrorKind::InvalidInput
        } else {
            io::ErrorKind::NotFound
        };
        return Err(chdir(kind.into()));
    }
    let meta = fs::metadata(os(&path::join(git_dir, tree))?).map_err(chdir)?;
    if !meta.is_dir() {
        return Err(chdir(io::ErrorKind::NotADirectory.into()));
    }
    Ok(path::realpath(git_dir, tree, Missing::Last)?)
}

/// `value` split at its first `://`.
fn split_payload(value: &[u8]) -> (&[u8], Option<&[u8]>) {
    match value.windows(3).position(|w| w == b"://") {
        Some(i) => (&value[..i], Some(&value[i + 3..])),
        None => (value, None),
    }
}

/// Where git runs once set up, and the prefix of where it started: the
/// top of the work tree when it started inside it, else where it started
/// with no prefix.
fn where_git_runs(start: &[u8], work_tree: Option<&[u8]>) -> (Vec<u8>, Option<Vec<u8>>) {
    let Some(tree) = work_tree else {
        return (start.to_vec(), None);
    };
    let Some(below) = path::dir_inside_of(start, tree) else {
        return (start.to_vec(), None);
    };
    let rest = &start[below..];
    let prefix = (!rest.is_empty()).then(|| file_in(rest, b""));
    (tree.to_vec(), prefix)
}

/// The config git reads once set up, from `cwd`: the system and global
/// files, the common dir's config, then `config.worktree` when the format
/// reads it, then the command line's. The file names are
/// the directories as git now holds them (`.` naming none). Gives the
/// last `core.bare`.
fn read_settings(
    cwd: &[u8],
    common_dir: &[u8],
    git_dir: &[u8],
    work_tree: Option<&[u8]>,
    format: &Format,
    opts: &Options,
    warnings: &mut Vec<Warning>,
) -> Result<Settings, DiscoverError> {
    let name = |dir: &[u8], file: &[u8]| {
        if dir == b"." {
            file.to_vec()
        } else {
            file_in(dir, file)
        }
    };
    let mut names = vec![(Scope::Local, name(common_dir, b"config"))];
    if format.worktree_config {
        names.push((Scope::Worktree, name(git_dir, b"config.worktree")));
    }
    let mut reader = Reader::default();
    reader.read_outside(cwd, &opts.locations)?;
    for (scope, name) in names {
        reader.read(config_file(cwd, &name)?, scope, &name);
    }
    reader.read_command_line(&opts.command_line);
    let cx = IncludeContext {
        follow: true,
        cwd: cwd.to_vec(),
        interpolation: opts.interpolation.clone(),
        repo: Some(RepoContext {
            git_dir: path::join(cwd, git_dir),
            git_dir_real: path::realpath(cwd, git_dir, Missing::Last).ok(),
            work_tree: work_tree.map(<[u8]>::to_vec),
            branch: head_branch(
                cwd,
                git_dir,
                common_dir,
                format.ref_storage,
                format.object_format,
            ),
        }),
    };
    reader.finish(opts.repository_settings, &cx, warnings)
}

/// The branch `HEAD` in `git_dir` resolves to, after `refs/heads/`: for
/// `files`, `HEAD` by a link's target or a `ref:` line (blanks around the
/// name dropped as git drops them), then each loose ref in `common_dir`
/// that is itself a `ref:` line, as many as [`MAX_SYMREF_READS`] allow; for
/// `reftable`, `HEAD` and chained symbolic refs read from the reftable
/// stacks. `None` for a detached `HEAD`, one resolving to no branch, or a
/// chain too long.
fn head_branch(
    cwd: &[u8],
    git_dir: &[u8],
    common_dir: &[u8],
    storage: RefStorage,
    object_format: ObjectFormat,
) -> Option<Vec<u8>> {
    if storage == RefStorage::Reftable {
        return head_branch_reftable(cwd, git_dir, common_dir, object_format);
    }
    let head = path::os_path(cwd, &file_in(git_dir, b"HEAD")).ok()?;
    let mut name = match fs::read_link(&head) {
        Ok(target) => path::from_os(&target),
        Err(_) => symref_target(&read_capped(&head)?)?,
    };
    for _ in 1..MAX_SYMREF_READS {
        if !name.starts_with(b"refs/") || name.split(|&b| b == b'/').any(is_unsafe_component) {
            break;
        }
        let loose = path::os_path(cwd, &file_in(common_dir, &name)).ok()?;
        match read_capped(&loose).as_deref().and_then(symref_target) {
            Some(next) => name = next,
            None => {
                let branch = name.strip_prefix(b"refs/heads/")?;
                return (!branch.is_empty()).then(|| branch.to_vec());
            }
        }
    }
    None
}

fn head_branch_reftable(
    cwd: &[u8],
    git_dir: &[u8],
    common_dir: &[u8],
    object_format: ObjectFormat,
) -> Option<Vec<u8>> {
    let git_os = path::os_path(cwd, git_dir).ok()?;
    let common_os = path::os_path(cwd, common_dir).ok()?;
    let store = grft_refs::RefStore::open_with_backend(
        git_os,
        common_os,
        object_format,
        grft_refs::RefBackend::Reftable,
    );
    let Some(grft_refs::Reference {
        target: grft_refs::RefTarget::Symbolic(mut name),
        ..
    }) = store.read_raw(b"HEAD").ok().flatten()
    else {
        return None;
    };
    for _ in 1..MAX_SYMREF_READS {
        if !name.starts_with(b"refs/") || name.split(|&b| b == b'/').any(is_unsafe_component) {
            break;
        }
        match store.read_raw(&name) {
            Ok(Some(grft_refs::Reference {
                target: grft_refs::RefTarget::Symbolic(next),
                ..
            })) => name = next,
            Ok(Some(grft_refs::Reference {
                target: grft_refs::RefTarget::Direct(_),
                ..
            }))
            | Ok(None) => {
                let branch = name.strip_prefix(b"refs/heads/")?;
                return (!branch.is_empty()).then(|| branch.to_vec());
            }
            Err(_) => return None,
        }
    }
    None
}

/// What `HEAD` or a loose ref names when it is a `ref:` line.
fn symref_target(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.strip_prefix(b"ref:")?.trim_ascii().to_vec())
}

/// A component no ref name has, which keeps the read inside the refs.
fn is_unsafe_component(part: &[u8]) -> bool {
    matches!(part, b"" | b"." | b"..")
}

/// A small file's bytes, at most [`HEAD_READ_MAX`] of them.
fn read_capped(path: &Path) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(HEAD_READ_MAX).read_to_end(&mut data))
        .ok()?;
    Some(data)
}

/// How many symbolic refs a name may go through, `HEAD` among them, before
/// git gives up on resolving it.
const MAX_SYMREF_READS: usize = 5;

/// The most of `HEAD` read for its branch: far more than a ref's name.
const HEAD_READ_MAX: u64 = 4096;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_working_directory_is_refused() {
        let err = discover(&Options::new(Path::new("rel"))).unwrap_err();
        assert!(matches!(err, DiscoverError::RelativeCwd(_)), "{err:?}");
        let env = Environment::new([], Ok("rel".into()));
        assert!(matches!(
            Options::from_env(&env),
            Err(DiscoverError::Cwd(_))
        ));
    }

    /// Git for Windows compares a directory with `HOME` as the variable
    /// has it, and turns its backslashes only where it expands `~`.
    #[test]
    fn only_the_tilde_home_converts_backslashes() {
        // `/` has no drive, so Windows does not count it as absolute.
        let cwd = if cfg!(windows) { r"C:\" } else { "/" };
        let env = Environment::new([("HOME".into(), r"C:\h".into())], Ok(cwd.into()));
        let options = Options::from_env(&env).unwrap();
        assert_eq!(options.owner.home.as_deref(), Some(&br"C:\h"[..]));
        let expanded: &[u8] = if cfg!(windows) { b"C:/h" } else { br"C:\h" };
        assert_eq!(options.interpolation.home.as_deref(), Some(expanded));
    }

    #[test]
    fn environment_booleans_read_as_git_reads_them() {
        for (value, want) in [
            ("1", Some(true)),
            ("true", Some(true)),
            ("Yes", Some(true)),
            ("", Some(false)),
            ("off", Some(false)),
            ("0", Some(false)),
            ("maybe", None),
            ("a\"b", None),
            ("tr\\ue", None),
        ] {
            assert_eq!(config_bool(value.as_bytes()), want, "{value:?}");
        }
    }

    /// git 2.56.1: `GIT_DISCOVERY_ACROSS_FILESYSTEM=maybe git rev-parse`
    /// dies with this when it searches, and `GIT_IMPLICIT_WORK_TREE=maybe`
    /// only for a `GIT_DIR` with no work tree set; in a repository, `git
    /// rev-parse` with the first alone, and `GIT_DIR=.git git rev-parse`
    /// with the second alone, succeed.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_bad_environment_boolean_is_refused_where_git_reads_it() {
        let (_d, root) = hand_made("");
        let env = |name: &str| {
            let mut env = Environment::new(
                [
                    (name.into(), "maybe".into()),
                    ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                ],
                Ok(path::to_os(&root).unwrap().into_owned()),
            );
            env.set_var(
                "GIT_CEILING_DIRECTORIES",
                path::to_os(&root).unwrap().into_owned(),
            );
            Options::from_env(&env).unwrap()
        };
        let across = env(vars::GIT_DISCOVERY_ACROSS_FILESYSTEM);
        assert_eq!(
            discover(&across).unwrap_err().to_string(),
            "bad boolean environment value 'maybe' for 'GIT_DISCOVERY_ACROSS_FILESYSTEM'"
        );
        let with_git_dir = Options {
            git_dir: Some(b".git".to_vec()),
            ..across
        };
        assert!(discover(&with_git_dir).is_ok());
        let implicit = env(vars::GIT_IMPLICIT_WORK_TREE);
        assert!(discover(&implicit).is_ok());
        let with_git_dir = Options {
            git_dir: Some(b".git".to_vec()),
            ..implicit
        };
        assert_eq!(
            discover(&with_git_dir).unwrap_err().to_string(),
            "bad boolean environment value 'maybe' for 'GIT_IMPLICIT_WORK_TREE'"
        );
        let with_work_tree = Options {
            work_tree: Some(b".".to_vec()),
            ..with_git_dir
        };
        assert!(discover(&with_work_tree).is_ok());
    }

    /// A git dir made by hand at `dir/.git` with `config`; the real path
    /// of `dir`.
    fn hand_made(config: &str) -> (tempfile::TempDir, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        fs::create_dir_all(git.join("objects")).unwrap();
        fs::create_dir_all(git.join("refs")).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(git.join("config"), config).unwrap();
        let real = path::from_os(&fs::canonicalize(dir.path()).unwrap());
        (dir, real)
    }

    /// `onbranch` names what `HEAD` resolves to. git 2.56.1, with `HEAD`
    /// naming `refs/heads/alias`, itself `ref: refs/heads/main`:
    /// `onbranch:main` holds and `onbranch:alias` does not; four symbolic
    /// refs deep resolve and five do not; and a reftable repository reads
    /// `HEAD` and chained symbolic refs from its reftable stack.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn head_branch_follows_symbolic_refs() {
        let dir = tempfile::tempdir().unwrap();
        let root = path::from_os(&fs::canonicalize(dir.path()).unwrap());
        fs::create_dir_all(dir.path().join("g/refs/heads")).unwrap();
        let head = |data: &str| fs::write(dir.path().join("g/HEAD"), data).unwrap();
        let branch = |storage| head_branch(&root, b"g", b"g", storage, ObjectFormat::Sha1);
        let files = RefStorage::Files;
        fs::write(dir.path().join("g/refs/heads/main"), "0".repeat(40)).unwrap();
        head("ref: refs/heads/main\n");
        assert_eq!(branch(files), Some(b"main".to_vec()));
        // Without a reftable stack, a reftable repo has no HEAD branch.
        assert_eq!(branch(RefStorage::Reftable), None);
        // An unborn branch is the branch all the same, and a blank-padded
        // name is trimmed.
        head("ref:   refs/heads/unborn \n");
        assert_eq!(branch(files), Some(b"unborn".to_vec()));
        head("0123456789012345678901234567890123456789\n");
        assert_eq!(branch(files), None);
        head("ref: refs/tags/t\n");
        assert_eq!(branch(files), None);
        // d1 names main, d2 names d1, and so on.
        let mut previous = "main".to_owned();
        for i in 1..=5 {
            fs::write(
                dir.path().join(format!("g/refs/heads/d{i}")),
                format!("ref: refs/heads/{previous}\n"),
            )
            .unwrap();
            previous = format!("d{i}");
            head(&format!("ref: refs/heads/{previous}\n"));
            let want = (i <= 3).then(|| b"main".to_vec());
            assert_eq!(branch(files), want, "{i} deep");
        }
        // A loose ref that leaves the refs is not followed.
        fs::write(
            dir.path().join("g/refs/heads/out"),
            "ref: refs/heads/../../HEAD\n",
        )
        .unwrap();
        head("ref: refs/heads/out\n");
        assert_eq!(branch(files), None);
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn head_branch_reads_reftable_symbolic_and_detached_head() {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = 0xffff_ffffu32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xedb8_8320 & mask);
                }
            }
            !crc
        }
        fn encode_varint(mut val: u64, out: &mut Vec<u8>) {
            let mut buf = [0u8; 10];
            let mut i = buf.len() - 1;
            buf[i] = (val & 0x7f) as u8;
            val >>= 7;
            while val > 0 {
                val -= 1;
                i -= 1;
                buf[i] = 0x80 | (val & 0x7f) as u8;
                val >>= 7;
            }
            out.extend_from_slice(&buf[i..]);
        }
        fn make_table(format: ObjectFormat, records: &[(&[u8], Option<&[u8]>)]) -> Vec<u8> {
            let mut header = b"REFT".to_vec();
            let version = match format {
                ObjectFormat::Sha1 => 1u8,
                ObjectFormat::Sha256 => 2u8,
            };
            header.push(version);
            header.extend_from_slice(&[0x00, 0x10, 0x00]); // block_size = 4096
            header.extend_from_slice(&1u64.to_be_bytes());
            header.extend_from_slice(&1u64.to_be_bytes());
            if version == 2 {
                header.extend_from_slice(b"s256");
            }

            let mut block = Vec::new();
            block.push(b'r');
            block.extend_from_slice(&[0, 0, 0]);
            let mut restarts = Vec::new();
            for (name, sym_target) in records {
                restarts.push(header.len() + block.len());
                encode_varint(0, &mut block);
                let vtype = if sym_target.is_some() { 0x3u64 } else { 0x1u64 };
                encode_varint(((name.len() as u64) << 3) | vtype, &mut block);
                block.extend_from_slice(name);
                encode_varint(0, &mut block);
                if let Some(target) = sym_target {
                    encode_varint(target.len() as u64, &mut block);
                    block.extend_from_slice(target);
                } else {
                    block.extend(std::iter::repeat_n(0x11u8, format.raw_len()));
                }
            }
            for off in &restarts {
                block.push(((off >> 16) & 0xff) as u8);
                block.push(((off >> 8) & 0xff) as u8);
                block.push((off & 0xff) as u8);
            }
            block.extend_from_slice(&(restarts.len() as u16).to_be_bytes());
            let total_len = header.len() + block.len();
            block[1] = ((total_len >> 16) & 0xff) as u8;
            block[2] = ((total_len >> 8) & 0xff) as u8;
            block[3] = (total_len & 0xff) as u8;

            let mut footer = header.clone();
            footer.extend_from_slice(&[0u8; 40]);
            let sum = crc32(&footer);
            footer.extend_from_slice(&sum.to_be_bytes());

            let mut out = header;
            out.extend_from_slice(&block);
            out.extend_from_slice(&footer);
            out
        }

        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            let dir = tempfile::tempdir().unwrap();
            let root = path::from_os(&fs::canonicalize(dir.path()).unwrap());
            let rt_dir = dir.path().join("g/reftable");
            fs::create_dir_all(&rt_dir).unwrap();
            fs::write(rt_dir.join("tables.list"), "0001.ref\n").unwrap();

            // Unborn HEAD -> refs/heads/main
            fs::write(
                rt_dir.join("0001.ref"),
                make_table(format, &[(b"HEAD", Some(b"refs/heads/main"))]),
            )
            .unwrap();
            assert_eq!(
                head_branch(&root, b"g", b"g", RefStorage::Reftable, format),
                Some(b"main".to_vec())
            );

            // Chained symref HEAD -> refs/heads/alias -> refs/heads/topic
            fs::write(
                rt_dir.join("0001.ref"),
                make_table(
                    format,
                    &[
                        (b"HEAD", Some(b"refs/heads/alias")),
                        (b"refs/heads/alias", Some(b"refs/heads/topic")),
                        (b"refs/heads/topic", None),
                    ],
                ),
            )
            .unwrap();
            assert_eq!(
                head_branch(&root, b"g", b"g", RefStorage::Reftable, format),
                Some(b"topic".to_vec())
            );

            // Detached HEAD -> None
            fs::write(
                rt_dir.join("0001.ref"),
                make_table(format, &[(b"HEAD", None)]),
            )
            .unwrap();
            assert_eq!(
                head_branch(&root, b"g", b"g", RefStorage::Reftable, format),
                None
            );
        }
    }

    fn options(cwd: &[u8]) -> Options {
        Options {
            cwd: cwd.to_vec(),
            ..Options::new(Path::new("/"))
        }
    }

    /// git 2.56.1 prints the warning, then dies on the bad value: `git
    /// init -q r && printf '[core]\n\tbare = true\n\tworktree = .\n\tfilemode
    /// = maybe\n' >>r/.git/config && git -C r rev-parse`.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn warnings_come_back_when_setup_fails() {
        let (_d, root) = hand_made(
            "[core]\n\trepositoryformatversion = 0\n\tbare = true\n\tworktree = .\n\tfilemode = maybe\n",
        );
        let found = discover_with_warnings(&options(&root));
        assert_eq!(found.warnings, [Warning::BareWithWorkTree]);
        let err = found.result.unwrap_err();
        assert!(
            matches!(err, DiscoverError::Setting(SettingError::Value(_))),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "bad boolean config value 'maybe' for 'core.filemode'"
        );
    }

    /// `core.fsyncObjectFiles` twice in the config warns once, as git
    /// does: `printf '[core]\n\tfsyncObjectFiles\n\tfsyncObjectFiles =
    /// true\n' >>.git/config && git rev-parse --git-dir` prints one warning.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_deprecated_key_is_warned_about_once() {
        let (_d, root) = hand_made("[core]\n\tfsyncObjectFiles\n\tfsyncObjectFiles = true\n");
        let found = discover_with_warnings(&options(&root));
        // Git for Windows does not warn at all (see `settings`).
        let once: &[Warning] = if cfg!(windows) {
            &[]
        } else {
            &[Warning::FsyncObjectFilesDeprecated]
        };
        assert_eq!(found.warnings, once);
    }

    /// A warning while git reads the format, then death when it reads the
    /// config again: `git init -q r && rm r/.git/config && ln -s config
    /// r/.git/config && git -C r rev-parse --git-dir`.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_config_that_cannot_be_opened_warns_then_fails() {
        let (dir, root) = hand_made("");
        let config = dir.path().join(".git/config");
        fs::remove_file(&config).unwrap();
        std::os::unix::fs::symlink("config", &config).unwrap();
        let found = discover_with_warnings(&options(&root));
        let warnings: Vec<_> = found.warnings.iter().map(ToString::to_string).collect();
        assert_eq!(
            warnings,
            ["unable to access '.git/config': Too many levels of symbolic links"]
        );
        assert_eq!(
            found.result.unwrap_err().to_string(),
            "unable to access '.git/config': Too many levels of symbolic links"
        );
    }

    /// A relative core.worktree is entered from the git dir: `git init -q
    /// r && git -C r config core.worktree inner && git -C r rev-parse` dies
    /// with this until `r/.git/inner` exists; `printf '[core]\n\tworktree
    /// =\n' >>r/.git/config` gives the empty one, which Git for Windows
    /// refuses as `Invalid argument`.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn core_worktree_is_relative_to_the_git_dir() {
        let (dir, root) = hand_made("[core]\n\trepositoryformatversion = 0\n\tworktree = inner\n");
        let err = discover(&options(&root)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "cannot chdir to 'inner': No such file or directory"
        );
        fs::create_dir(dir.path().join(".git/inner")).unwrap();
        let repo = discover(&options(&root)).unwrap();
        assert_eq!(
            repo.work_tree(),
            Some(&[&root[..], b"/.git/inner"].concat()[..])
        );
        assert_eq!(repo.git_dir(), b".git");
        assert_eq!(repo.prefix(), None);

        let (_d, root) = hand_made("[core]\n\trepositoryformatversion = 0\n\tworktree =\n");
        let err = discover(&options(&root)).unwrap_err();
        let reason = if cfg!(windows) {
            "Invalid argument"
        } else {
            "No such file or directory"
        };
        assert_eq!(err.to_string(), format!("cannot chdir to '': {reason}"));
    }

    /// The precedence git 2.56.1 shows with `git rev-parse --show-toplevel
    /// --is-bare-repository`: `GIT_WORK_TREE` over `--bare` (`GIT_DIR=.git
    /// git --bare --work-tree=.`), `--bare` over core.worktree with no
    /// warning, core.bare over core.worktree with the warning, and
    /// `GIT_IMPLICIT_WORK_TREE=0` deciding only for `GIT_DIR`.
    #[test]
    fn the_work_tree_precedence() {
        let format = |bare, work_tree: Option<&[u8]>| Format {
            bare,
            work_tree: work_tree.map(<[u8]>::to_vec),
            ..Format::default()
        };
        let opts = options(b"/");
        let given = Options {
            work_tree: Some(b"t".to_vec()),
            force_bare: true,
            ..opts.clone()
        };
        let both = format(Some(true), Some(b"w"));
        assert_eq!(
            choose_work_tree(Found::DotGit, &given, &both).tree,
            Tree::Given(b"t")
        );
        let bare = Options {
            force_bare: true,
            ..opts.clone()
        };
        assert_eq!(
            choose_work_tree(Found::ItSelf, &bare, &both),
            Choice {
                tree: Tree::None,
                warn_bare_with_work_tree: false
            }
        );
        assert_eq!(
            choose_work_tree(Found::DotGit, &opts, &both),
            Choice {
                tree: Tree::None,
                warn_bare_with_work_tree: true
            }
        );
        let setting = format(Some(false), Some(b"w"));
        assert_eq!(
            choose_work_tree(Found::ItSelf, &opts, &setting).tree,
            Tree::Setting(b"w")
        );
        let none = Format::default();
        assert_eq!(
            choose_work_tree(Found::Variable, &opts, &none).tree,
            Tree::Implicit
        );
        let no_implicit = Options {
            implicit_work_tree: false,
            ..opts.clone()
        };
        assert_eq!(
            choose_work_tree(Found::DotGit, &no_implicit, &none).tree,
            Tree::HoldingDir
        );
        assert_eq!(
            choose_work_tree(Found::Gitfile, &opts, &none).tree,
            Tree::HoldingDir
        );
        assert_eq!(
            choose_work_tree(Found::ItSelf, &opts, &none).tree,
            Tree::None
        );
    }

    /// git writes control characters in its messages as `?`, a tab and
    /// a newline aside, and cuts a line at 4095 bytes. After
    ///
    /// ```text
    /// git init -q r &&
    /// printf '[core]\n\tfsync = "\001x"\n\tcreateObject = "a\\tb\001c"\n' >>r/.git/config
    /// ```
    ///
    /// `git -C r rev-parse` warns about `'?x'` and dies with `a<tab>b?c`;
    /// a `createObject` of 5000 letters gives a stderr of 4096 bytes, the
    /// newline included.
    #[test]
    fn the_report_is_what_git_prints() {
        let found = Discovery {
            warnings: vec![Warning::UnknownFsyncComponent(b"\x01x\x7f".to_vec())],
            result: Err(SettingError::CreateObject(b"a\tb\x01c".to_vec()).into()),
        };
        assert_eq!(
            found.report(),
            b"warning: ignoring unknown core.fsync component '?x?'\nfatal: invalid mode for object creation: a\tb?c\n"
        );
        // git's stderr for the createObject of 5000 letters is 4096 bytes.
        let long = report_line("fatal", &[b'x'; 5000]);
        assert_eq!(long.len(), 4096);
        assert!(long.ends_with(b"x\n"));
        assert_eq!(report_line("fatal", &[b'x'; 4088]).len(), 4096);
        assert_eq!(report_line("fatal", &[b'x'; 4087]).len(), 4095);
    }

    /// git reads the shallow file in pieces: `git init -q r && { printf
    /// '%040d' 0; printf 'z%.0s' $(seq 1000); echo; } >r/.git/shallow &&
    /// git -C r rev-parse --is-shallow-repository` names the 17 letters
    /// left after the first piece; with 900 it prints `true`. A NUL ends
    /// what git shows of a piece.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn the_shallow_file_is_read_in_pieces() {
        let (dir, root) = hand_made("");
        let shallow = dir.path().join(".git/shallow");
        let id = "0".repeat(40);
        let check = |content: &[u8]| {
            fs::write(&shallow, content).unwrap();
            discover(&options(&root)).unwrap().is_shallow()
        };
        let line = |extra: usize| format!("{id}{}\n", "z".repeat(extra)).into_bytes();
        assert!(check(&line(900)).unwrap());
        // git 2.56.1: an ID and 982 letters is one piece, newline and
        // all; with 983 the newline is a piece of its own, and refused.
        assert!(check(&line(982)).unwrap());
        assert_eq!(check(&line(983)).unwrap_err(), ShallowError(b"\n".to_vec()));
        assert_eq!(
            check(&line(984)).unwrap_err(),
            ShallowError(b"z\n".to_vec())
        );
        assert_eq!(
            check(&line(1000)).unwrap_err(),
            ShallowError(format!("{}\n", "z".repeat(17)).into_bytes())
        );
        assert_eq!(
            check(format!("{id}\nxyz\0abc\n").as_bytes()).unwrap_err(),
            ShallowError(b"xyz".to_vec())
        );
        fs::remove_file(&shallow).unwrap();
        fs::create_dir(&shallow).unwrap();
        assert!(!discover(&options(&root)).unwrap().is_shallow().unwrap());
    }

    /// `git init -q r && rm r/.git/config && ln -s /dev/zero r/.git/config
    /// && git -C r rev-parse --git-dir` fails at once with this; grft
    /// reads no more than its limit.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_config_that_never_ends_is_a_bad_line() {
        let (dir, root) = hand_made("");
        let config = dir.path().join(".git/config");
        fs::remove_file(&config).unwrap();
        std::os::unix::fs::symlink("/dev/zero", &config).unwrap();
        assert_eq!(
            discover(&options(&root)).unwrap_err().to_string(),
            "bad config line 1 in file .git/config"
        );
    }

    /// `chmod 601 .git/objects`: the execute bit is someone else's, so git
    /// 2.56.1 finds no repository. (Root may enter any directory, so
    /// there the check cannot be shown.)
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_directory_only_others_can_enter_is_not_enterable() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, root) = hand_made("");
        let objects = dir.path().join(".git/objects");
        fs::set_permissions(&objects, fs::Permissions::from_mode(0o601)).unwrap();
        let root_user = fs::metadata(objects.join(".")).is_ok();
        let found = layout::is_git_directory(&root, DOT_GIT, &Overrides::default()).unwrap();
        fs::set_permissions(&objects, fs::Permissions::from_mode(0o755)).unwrap();
        if root_user {
            eprintln!("running as root: the search permission cannot be withheld");
            return;
        }
        assert!(!found);
        assert!(layout::is_git_directory(&root, DOT_GIT, &Overrides::default()).unwrap());
    }

    /// An absolute `GIT_DIR` through a link: `GIT_DIR=/link/.git
    /// GIT_WORK_TREE=/link git -C /link/a rev-parse --git-dir` prints the
    /// real path once git has moved to the top of the work tree, and the
    /// path as given from the top itself (macOS's `/var` is such a link).
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn an_absolute_git_dir_through_a_link_is_real_once_git_moves() {
        let (dir, root) = hand_made("");
        fs::create_dir(dir.path().join("a")).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(path::to_os(&root).unwrap(), &link).unwrap();
        let link = path::from_os(&link);
        let at = |cwd: &[u8]| Options {
            git_dir: Some([&link[..], b"/.git"].concat()),
            work_tree: Some(link.clone()),
            ..options(cwd)
        };
        let moved = discover(&at(&[&link[..], b"/a"].concat())).unwrap();
        assert_eq!(moved.git_dir(), [&root[..], b"/.git"].concat());
        assert_eq!(
            moved.reported_git_dir().unwrap(),
            [&root[..], b"/.git"].concat()
        );
        let top = discover(&at(&link)).unwrap();
        assert_eq!(top.git_dir(), [&link[..], b"/.git"].concat());
    }

    /// `GIT_DIR=$(printf '%04057d' 0) git rev-parse` dies with `'$GIT_DIR'
    /// too big`; with 4056 bytes git looks for it and finds nothing.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_git_dir_too_long_is_refused() {
        let (_d, root) = hand_made("");
        let named = |len: usize| {
            let opts = Options {
                git_dir: Some(vec![b'a'; len]),
                ..options(&root)
            };
            discover(&opts).unwrap_err().to_string()
        };
        assert_eq!(named(4057), "'$GIT_DIR' too big");
        assert!(named(4056).starts_with("not a git repository: 'aaa"));
    }
}
