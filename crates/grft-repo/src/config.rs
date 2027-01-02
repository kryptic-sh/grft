//! The config files git reads besides the repository's own, and when it
//! reads them, as git 2.56.1 does:
//!
//! - the **system** file: `GIT_CONFIG_SYSTEM`, else the installed git's
//!   (which the caller gives, [`Locations::from_env`]), none at all with
//!   `GIT_CONFIG_NOSYSTEM` true or an empty `GIT_CONFIG_SYSTEM`;
//! - the **global** files: `GIT_CONFIG_GLOBAL` (none when empty), else
//!   `$XDG_CONFIG_HOME/git/config` (`$HOME/.config/git/config` when
//!   `XDG_CONFIG_HOME` is unset or empty) and then `$HOME/.gitconfig`;
//! - the **command line**: `GIT_CONFIG_COUNT` and `GIT_CONFIG_PARAMETERS`
//!   ([`grft_config::command_line()`]), which `-c` adds to.
//!
//! Together these are git's *protected* configuration, the only config
//! `safe.directory` and `safe.bareRepository` are read from. git reads
//! the system and global files at three points, and grft at the same
//! ones, each time anew, so a relative path is taken from the directory
//! git is in then and a file that cannot be read is warned about each
//! time:
//!
//! 1. before anything else, even `git --version` ([`read_early`]), from the
//!    directory the command was started in;
//! 2. when discovery needs `safe.*` (a bare repository was found, or one
//!    not owned by the current user), from the directory after `-C`;
//! 3. after setup, with the repository's own files and the command line,
//!    from where git then runs ([`crate::settings`]).
//!
//! Every reading follows `include` and `includeIf` ([`crate::include`]).

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;

use grft_config::{
    CommandLineError,
    Entry,
    command_line::GIT_CONFIG_COUNT,
};

use crate::discover::{
    DiscoverError,
    Repository,
    Warning,
};
use crate::environment::Environment;
use crate::include::{
    self,
    IncludeContext,
    Source,
};
use crate::path;
use crate::safe::Interpolation;
use crate::settings::ConfigFile;

/// Where a config source sits in git's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    System,
    Global,
    /// The repository's `config`.
    Local,
    /// The repository's `config.worktree`.
    Worktree,
    /// `-c`, `GIT_CONFIG_PARAMETERS` and `GIT_CONFIG_COUNT`.
    Command,
}

impl Scope {
    /// git's `--show-scope` label for this scope.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Global => "global",
            Self::Local => "local",
            Self::Worktree => "worktree",
            Self::Command => "command",
        }
    }
}

/// The variables that place the files.
pub mod vars {
    pub const GIT_CONFIG_SYSTEM: &str = "GIT_CONFIG_SYSTEM";
    pub const GIT_CONFIG_NOSYSTEM: &str = "GIT_CONFIG_NOSYSTEM";
    pub const GIT_CONFIG_GLOBAL: &str = "GIT_CONFIG_GLOBAL";
    pub const XDG_CONFIG_HOME: &str = "XDG_CONFIG_HOME";
    pub const HOME: &str = "HOME";
}

/// The system config file of a git installed under `/usr`, as Unix
/// distributions install it: what grft reads when nothing names another
/// and the installed git is not asked (`grft_core::install` asks it). On
/// Windows Git for Windows' file is relative to where it is installed,
/// which only that git can say, so there is none here.
pub const PLATFORM_SYSTEM_CONFIG: Option<&[u8]> = if cfg!(unix) {
    Some(b"/etc/gitconfig")
} else {
    None
};

/// The system and global files, as the environment names them: absolute,
/// or relative to wherever git is when it reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Locations {
    pub system: Option<Vec<u8>>,
    /// In the order git reads them.
    pub global: Vec<Vec<u8>>,
}

impl Locations {
    /// The files `env` names. `default_system` is the installed git's own
    /// system file, for when no variable names one: grft has no install
    /// prefix of its own, so the caller asks git for it
    /// ([`needs_default_system`](Self::needs_default_system) says when),
    /// and `None` reads no system file. `GIT_CONFIG_NOSYSTEM` set to no
    /// boolean is git's error.
    pub fn from_env(
        env: &Environment,
        default_system: Option<&[u8]>,
    ) -> Result<Self, DiscoverError> {
        let var = |name: &str| env.var(name).map(path::from_arg);
        let path_var = |name: &str| env.var(name).map(path::from_path_env);
        let system = if no_system(env)? {
            None
        } else {
            match path_var(vars::GIT_CONFIG_SYSTEM) {
                Some(file) => (!file.is_empty()).then(|| path::collapse_dots(&file)),
                None => default_system.map(<[u8]>::to_vec),
            }
        };
        let global = match var(vars::GIT_CONFIG_GLOBAL) {
            Some(file) if file.is_empty() => Vec::new(),
            Some(file) => vec![file],
            None => {
                let (xdg, dot) = default_global(env);
                xdg.into_iter().chain(dot).collect()
            }
        };
        Ok(Self { system, global })
    }

    /// Whether [`from_env`](Self::from_env) would take the system file
    /// from its `default_system`: no variable says otherwise.
    pub fn needs_default_system(env: &Environment) -> bool {
        // A GIT_CONFIG_NOSYSTEM that is no boolean fails before git looks.
        env.var(vars::GIT_CONFIG_SYSTEM).is_none() && !no_system(env).unwrap_or(true)
    }

    /// The files in order, each with its scope.
    fn files(&self) -> impl Iterator<Item = (Scope, &[u8])> {
        let system = self.system.iter().map(|f| (Scope::System, &f[..]));
        system.chain(self.global.iter().map(|f| (Scope::Global, &f[..])))
    }
}

/// The global files when `GIT_CONFIG_GLOBAL` names none: the XDG one and
/// `~/.gitconfig`, each `None` when nothing says where it is. git puts
/// `HOME` as it is before `.config/git/config`, and converts its
/// backslashes on Windows only where it expands `~`.
fn default_global(env: &Environment) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let var = |name: &str| env.var(name).map(path::from_arg);
    let xdg = match var(vars::XDG_CONFIG_HOME) {
        Some(xdg) if !xdg.is_empty() => Some([&xdg[..], b"/git/config"].concat()),
        _ => var(vars::HOME).map(|home| [&home[..], b"/.config/git/config"].concat()),
    };
    let dot = env
        .var(vars::HOME)
        .map(|home| [&path::from_path_env(home)[..], b"/.gitconfig"].concat());
    (xdg, dot)
}

/// `GIT_CONFIG_NOSYSTEM` as git reads it.
fn no_system(env: &Environment) -> Result<bool, DiscoverError> {
    crate::discover::env_bool(
        &|name| env.var(name).map(OsStr::to_owned),
        vars::GIT_CONFIG_NOSYSTEM,
        false,
    )
    .map_err(|bad| bad.error())
}

/// The command line's config from `env`: what git reads after the files.
pub fn command_line_from_env(env: &Environment) -> Result<Vec<Entry>, CommandLineError> {
    let var = |name: &str| env.var(name).map(path::from_arg);
    grft_config::command_line(
        var(GIT_CONFIG_COUNT).as_deref(),
        var,
        var(grft_config::command_line::GIT_CONFIG_PARAMETERS).as_deref(),
    )
}

/// What git does first, before it reads its options: read the system and
/// global files from `cwd` (the directory the command started in, `None`
/// when it cannot be read) with their includes, dying on a line it cannot
/// parse or a file it cannot open, and warning about a directory.
/// `GIT_CONFIG_NOSYSTEM` set to no boolean fails here too, as in git, so
/// every command, `--version` included, fails for it.
pub fn read_early(
    env: &Environment,
    locations: &Locations,
    runtime_prefix: Option<&[u8]>,
) -> (Vec<Warning>, Result<(), DiscoverError>) {
    let mut warnings = Vec::new();
    let result = no_system(env).and_then(|_| {
        let cwd = env.cwd().ok().map(path::from_os);
        let cx = IncludeContext {
            follow: true,
            cwd: cwd.clone().unwrap_or_default(),
            interpolation: Interpolation {
                home: env.var(vars::HOME).map(path::from_path_env),
                runtime_prefix: runtime_prefix.map(<[u8]>::to_vec),
            },
            repo: None,
        };
        let sources = file_sources(cwd.as_deref(), locations)?;
        include::read(&sources, &cx, &mut warnings).map(drop)
    });
    (warnings, result)
}

/// The system and global files, read from `cwd`, as sources. A relative
/// name with no directory to be relative to names nothing, as for git in
/// a directory that is gone.
pub(crate) fn file_sources(
    cwd: Option<&[u8]>,
    locations: &Locations,
) -> Result<Vec<Source>, DiscoverError> {
    let mut sources = Vec::new();
    for (scope, name) in locations.files() {
        let file = match cwd {
            Some(cwd) => read(cwd, name)?,
            None if !path::is_absolute(name) => ConfigFile::Missing,
            None => read(b"", name)?,
        };
        sources.push(Source::File {
            scope,
            name: name.to_vec(),
            file,
        });
    }
    Ok(sources)
}

/// One entry as loaded, with its scope and the name its file has in
/// messages (`None` for the command line, stdin, or a blob).
#[derive(Debug, Clone)]
pub struct Loaded {
    pub entry: Entry,
    pub scope: Scope,
    pub(crate) file: Option<Vec<u8>>,
}

/// Which config source(s) [`read_config`] reads.
#[derive(Debug, Clone, Copy)]
pub enum ConfigSource<'a> {
    /// All applicable scopes in order: system, global, optional repo (`local`
    /// and `worktree`), and command line.
    Default,
    /// Only the system config file.
    System,
    /// Only the global config file.
    Global,
    /// Only the repository's `config`.
    Local,
    /// Only the repository's `config.worktree` (or `config` if
    /// `extensions.worktreeConfig` is not set).
    Worktree,
    /// A specific file path (relative to `cwd`).
    File(&'a [u8]),
    /// Standard input (`--file -`).
    Stdin(&'a [u8]),
    /// A git blob object (`--blob <rev>`).
    Blob { name: &'a [u8], data: &'a [u8] },
}

/// Inputs for [`read_config`].
#[derive(Debug, Clone, Copy)]
pub struct ReadConfig<'a> {
    pub env: &'a Environment,
    pub repo: Option<&'a Repository>,
    pub start_cwd: &'a [u8],
    pub system_config: Option<&'a [u8]>,
    pub source: ConfigSource<'a>,
    pub includes: bool,
    pub require_file: bool,
    pub interpolation: &'a Interpolation,
}

/// Read config entries for `git config` from `opts.source`, following includes
/// when `opts.includes` is true.
///
/// When `opts.require_file` is true (`--list`), a missing explicit file is
/// reported as `unable to read config file '<path>': No such file or directory`;
/// when false (`--get` / `--get-all`), a missing explicit file yields an empty
/// list.
///
/// # Errors
///
/// Returns [`DiscoverError`] if a required file cannot be read, `$HOME` is
/// unset for `--global`, a config line or include fails, or `%(prefix)/` needs
/// a runtime prefix not yet supplied in `opts.interpolation`.
pub fn read_config(
    opts: &ReadConfig<'_>,
    warnings: &mut Vec<Warning>,
) -> Result<Vec<Loaded>, DiscoverError> {
    let env = opts.env;
    let repo = opts.repo;
    let start_cwd = opts.start_cwd;
    let system_config = opts.system_config;
    let source = opts.source;
    let includes = opts.includes;
    let require_file = opts.require_file;
    let interpolation = opts.interpolation;
    let cwd = repo.map_or(start_cwd, Repository::cwd);
    let mut sources = Vec::new();
    match source {
        ConfigSource::Default => {
            let locations = Locations::from_env(env, system_config)?;
            sources.extend(file_sources(Some(cwd), &locations)?);
            if let Some(repo) = repo {
                let local_name = repo_file_name(repo.common_dir(), b"config");
                sources.push(Source::File {
                    scope: Scope::Local,
                    file: read(cwd, &local_name)?,
                    name: local_name,
                });
                if repo.format().worktree_config {
                    let wt_name = repo_file_name(repo.git_dir(), b"config.worktree");
                    sources.push(Source::File {
                        scope: Scope::Worktree,
                        file: read(cwd, &wt_name)?,
                        name: wt_name,
                    });
                }
            }
            sources.push(Source::CommandLine(command_line_from_env(env)));
        }
        ConfigSource::System => {
            let named = env
                .var(vars::GIT_CONFIG_SYSTEM)
                .map(|v| path::collapse_dots(&path::from_path_env(v)))
                .or_else(|| system_config.map(<[u8]>::to_vec));
            if let Some(path) = named {
                push_explicit_file(
                    &mut sources,
                    cwd,
                    &path,
                    Scope::System,
                    require_file,
                    warnings,
                )?;
            } else if require_file {
                // No system file is known at all, which is not the same as
                // one named by an empty string.
                return Err(DiscoverError::ConfigFileUnreadable {
                    path: Vec::new(),
                    source: io::Error::from(io::ErrorKind::NotFound),
                });
            }
        }
        ConfigSource::Global => {
            let path = resolve_explicit_global(env, cwd)?;
            push_explicit_file(
                &mut sources,
                cwd,
                &path,
                Scope::Global,
                require_file,
                warnings,
            )?;
        }
        ConfigSource::Local => {
            let repo = repo.ok_or(DiscoverError::NotARepository)?;
            let name = repo_file_name(repo.common_dir(), b"config");
            push_explicit_file(
                &mut sources,
                cwd,
                &name,
                Scope::Local,
                require_file,
                warnings,
            )?;
        }
        ConfigSource::Worktree => {
            let repo = repo.ok_or(DiscoverError::NotARepository)?;
            let name = if repo.format().worktree_config {
                repo_file_name(repo.git_dir(), b"config.worktree")
            } else {
                repo_file_name(repo.common_dir(), b"config")
            };
            // `git config --worktree --show-scope` reports `local`, even
            // though default multi-scope reports `worktree`.
            push_explicit_file(
                &mut sources,
                cwd,
                &name,
                Scope::Local,
                require_file,
                warnings,
            )?;
        }
        ConfigSource::File(raw_path) => {
            let name = if let Some(repo) = repo
                && !path::is_absolute(raw_path)
                && let Some(prefix) = repo.prefix()
            {
                // Git for Windows turns the backslashes of the part after
                // the prefix into `/`.
                [prefix, &path::forward_slashes(raw_path.to_vec())].concat()
            } else {
                raw_path.to_vec()
            };
            push_explicit_file(
                &mut sources,
                cwd,
                &name,
                Scope::Command,
                require_file,
                warnings,
            )?;
        }
        ConfigSource::Stdin(data) => {
            sources.push(Source::Stdin {
                scope: Scope::Command,
                data: data.to_vec(),
            });
        }
        ConfigSource::Blob { name, data } => {
            sources.push(Source::Blob {
                scope: Scope::Command,
                name: name.to_vec(),
                data: data.to_vec(),
            });
        }
    }

    let cx = IncludeContext {
        follow: includes,
        cwd: cwd.to_vec(),
        interpolation: interpolation.clone(),
        repo: repo.map(Repository::include_context),
    };
    let (loaded, unreadable) = include::read(&sources, &cx, warnings)?;
    if unreadable {
        return Err(crate::SettingError::Unknown.into());
    }
    Ok(loaded)
}

fn repo_file_name(dir: &[u8], file: &[u8]) -> Vec<u8> {
    if dir == b"." {
        file.to_vec()
    } else if dir.last().is_some_and(|&b| path::is_dir_sep(b)) {
        [dir, file].concat()
    } else {
        [dir, b"/", file].concat()
    }
}

fn resolve_explicit_global(env: &Environment, cwd: &[u8]) -> Result<Vec<u8>, DiscoverError> {
    if let Some(file) = env.var(vars::GIT_CONFIG_GLOBAL) {
        return Ok(path::from_arg(file));
    }
    let (xdg, dot) = default_global(env);
    let dot = dot.ok_or(DiscoverError::HomeNotSet)?;
    if !matches!(read(cwd, &dot)?, ConfigFile::Missing) {
        return Ok(dot);
    }
    if let Some(xdg) = xdg
        && !matches!(read(cwd, &xdg)?, ConfigFile::Missing)
    {
        return Ok(xdg);
    }
    Ok(dot)
}

fn push_explicit_file(
    sources: &mut Vec<Source>,
    cwd: &[u8],
    path_bytes: &[u8],
    scope: Scope,
    require_file: bool,
    warnings: &mut Vec<Warning>,
) -> Result<(), DiscoverError> {
    let file = if !path_bytes.is_empty() {
        read(cwd, path_bytes)?
    } else if cfg!(windows) {
        // The C library there refuses to open an empty name as invalid,
        // where elsewhere there is just no such file.
        ConfigFile::Unreadable(io::Error::from(io::ErrorKind::InvalidInput))
    } else {
        ConfigFile::Missing
    };
    match file {
        ConfigFile::Missing => {
            if require_file {
                return Err(DiscoverError::ConfigFileUnreadable {
                    path: path_bytes.to_vec(),
                    source: io::Error::from(io::ErrorKind::NotFound),
                });
            }
            return Ok(());
        }
        ConfigFile::Unreadable(source) => {
            let reason = path::os_error_message(&source);
            warnings.push(Warning::Unreadable {
                path: path_bytes.to_vec(),
                reason,
            });
            if require_file {
                return Err(DiscoverError::ConfigFileUnreadable {
                    path: path_bytes.to_vec(),
                    source,
                });
            }
            return Ok(());
        }
        ConfigFile::Directory => {
            warnings.extend(ConfigFile::Directory.warning(path_bytes));
            if require_file {
                return Err(DiscoverError::ConfigFileUnreadable {
                    path: path_bytes.to_vec(),
                    source: io::Error::from(if cfg!(windows) {
                        io::ErrorKind::PermissionDenied
                    } else {
                        io::ErrorKind::IsADirectory
                    }),
                });
            }
            return Ok(());
        }
        ConfigFile::Data(_) => {}
    }
    sources.push(Source::File {
        scope,
        name: path_bytes.to_vec(),
        file,
    });
    Ok(())
}

/// Tracks config keys already seen in a cached lookup pass so a name cut
/// at a NUL (`section.Sub` from `[section "Sub\0"]`) whose lowercased key
/// is already present attaches to that existing key, as git's configset
/// lookups do.
#[derive(Default)]
pub struct KeyResolver {
    seen: HashSet<Vec<u8>>,
}

impl KeyResolver {
    /// The key name git's configset resolves `entry` to: its normalized key
    /// if that key already appeared earlier, otherwise its raw name.
    pub fn resolve(&mut self, entry: &Entry) -> Vec<u8> {
        let raw = entry.name();
        if let Ok(normalized) = grft_config::parse_key(&raw)
            && normalized != raw
            && self.seen.contains(&normalized)
        {
            return normalized;
        }
        self.seen.insert(raw.clone());
        raw
    }
}

/// The file `name` (relative to `cwd`).
pub(crate) fn read(cwd: &[u8], name: &[u8]) -> Result<ConfigFile, DiscoverError> {
    let joined = path::join(cwd, name);
    let os = path::to_os(&joined).map_err(|source| DiscoverError::InvalidPath {
        path: name.to_vec(),
        source,
    })?;
    Ok(ConfigFile::read(&os))
}

/// The protected configuration, as discovery reads it for `safe.*`: the
/// system and global files from `cwd`, then the command line, with their
/// includes (with no repository, so only `hasconfig` conditions can
/// hold). A directory among the files is only warned about here.
pub(crate) fn load_protected(
    cwd: &[u8],
    locations: &Locations,
    command_line: &Result<Vec<Entry>, CommandLineError>,
    interpolation: &Interpolation,
    warnings: &mut Vec<Warning>,
) -> Result<Vec<Loaded>, DiscoverError> {
    let mut sources = file_sources(Some(cwd), locations)?;
    sources.push(Source::CommandLine(command_line.clone()));
    let cx = IncludeContext {
        follow: true,
        cwd: cwd.to_vec(),
        interpolation: interpolation.clone(),
        repo: None,
    };
    let (loaded, _) = include::read(&sources, &cx, warnings)?;
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn env(vars: &[(&str, &str)]) -> Environment {
        Environment::new(
            vars.iter()
                .map(|(k, v)| (OsString::from(k), OsString::from(v))),
            Ok(PathBuf::from("/")),
        )
    }

    fn located(vars: &[(&str, &str)]) -> Locations {
        Locations::from_env(&env(vars), Some(b"/etc/gitconfig")).unwrap()
    }

    fn files(list: &[&str]) -> Vec<Vec<u8>> {
        list.iter().map(|f| f.as_bytes().to_vec()).collect()
    }

    /// What `git config --show-origin --list` read with git 2.56.1 under
    /// each setting, and `git var GIT_CONFIG_GLOBAL`.
    #[test]
    fn the_files_the_variables_name() {
        let home = ("HOME", "/h");
        let l = located(&[home]);
        assert_eq!(l.system.as_deref(), Some(&b"/etc/gitconfig"[..]));
        assert_eq!(l.global, files(&["/h/.config/git/config", "/h/.gitconfig"]));
        let l = located(&[home, ("XDG_CONFIG_HOME", "/x")]);
        assert_eq!(l.global, files(&["/x/git/config", "/h/.gitconfig"]));
        let l = located(&[home, ("XDG_CONFIG_HOME", "")]);
        assert_eq!(l.global, files(&["/h/.config/git/config", "/h/.gitconfig"]));
        let l = located(&[home, ("XDG_CONFIG_HOME", "rel")]);
        assert_eq!(l.global, files(&["rel/git/config", "/h/.gitconfig"]));
        // With HOME empty git reads `/.gitconfig` (as `~/x` is `/x`), and
        // with it unset only an XDG_CONFIG_HOME file.
        let l = located(&[("HOME", "")]);
        assert_eq!(l.global, files(&["/.config/git/config", "/.gitconfig"]));
        let l = located(&[("XDG_CONFIG_HOME", "/x")]);
        assert_eq!(l.global, files(&["/x/git/config"]));
        assert!(located(&[]).global.is_empty());
        let l = located(&[home, ("GIT_CONFIG_GLOBAL", "g")]);
        assert_eq!(l.global, files(&["g"]));
        assert!(
            located(&[home, ("GIT_CONFIG_GLOBAL", "")])
                .global
                .is_empty()
        );
        let l = located(&[("GIT_CONFIG_SYSTEM", "s")]);
        assert_eq!(l.system.as_deref(), Some(&b"s"[..]));
        assert_eq!(located(&[("GIT_CONFIG_SYSTEM", "")]).system, None);
        let l = located(&[("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_SYSTEM", "s")]);
        assert_eq!(l.system, None);
        let l = located(&[("GIT_CONFIG_NOSYSTEM", "0")]);
        assert_eq!(l.system.as_deref(), Some(&b"/etc/gitconfig"[..]));
        let err = Locations::from_env(&env(&[("GIT_CONFIG_NOSYSTEM", "maybe")]), None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "bad boolean environment value 'maybe' for 'GIT_CONFIG_NOSYSTEM'"
        );
    }

    /// On Windows the two names built from one `HOME` differ: only
    /// `~/.gitconfig` has its backslashes turned.
    #[test]
    fn only_the_tilde_file_converts_home_s_backslashes() {
        let l = located(&[("HOME", r"C:\h")]);
        let dot = if cfg!(windows) {
            "C:/h/.gitconfig"
        } else {
            r"C:\h/.gitconfig"
        };
        assert_eq!(l.global, files(&[r"C:\h/.config/git/config", dot]));
    }

    #[test]
    fn the_default_system_file_is_asked_for_only_when_used() {
        assert!(Locations::needs_default_system(&env(&[])));
        assert!(Locations::needs_default_system(&env(&[(
            "GIT_CONFIG_NOSYSTEM",
            "no"
        )])));
        assert!(!Locations::needs_default_system(&env(&[(
            "GIT_CONFIG_NOSYSTEM",
            "1"
        )])));
        assert!(!Locations::needs_default_system(&env(&[(
            "GIT_CONFIG_SYSTEM",
            ""
        )])));
        assert!(!Locations::needs_default_system(&env(&[(
            "GIT_CONFIG_NOSYSTEM",
            "maybe"
        )])));
    }

    /// git 2.56.1: a global file the user may not read is skipped (`chmod
    /// 000 ~/.gitconfig && git --version`); a system one is `fatal: unable
    /// to access '<file>': Permission denied`; a directory is a warning.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn unreadable_files_as_git_takes_them() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "[t]\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let name = path::from_os(&file);
        let root_user = std::fs::File::open(&file).is_ok();
        let early = |locations: Locations| {
            let mut warnings = Vec::new();
            let cx = IncludeContext::default();
            let got = file_sources(Some(b"/"), &locations)
                .and_then(|sources| include::read(&sources, &cx, &mut warnings));
            (warnings, got.map(|(_, dir)| dir))
        };
        if !root_user {
            let (w, got) = early(Locations {
                system: None,
                global: vec![name.clone()],
            });
            assert!(w.is_empty());
            assert!(!got.unwrap());
            let (_, got) = early(Locations {
                system: Some(name.clone()),
                global: Vec::new(),
            });
            assert_eq!(
                got.unwrap_err().to_string(),
                format!("unable to access '{}': Permission denied", file.display())
            );
        }
        let (w, got) = early(Locations {
            system: Some(path::from_os(dir.path())),
            global: Vec::new(),
        });
        assert!(got.unwrap());
        assert_eq!(
            w.iter().map(ToString::to_string).collect::<Vec<_>>(),
            [format!(
                "unable to access '{}': Is a directory",
                dir.path().display()
            )]
        );
    }

    /// An empty name given by `-f` or a variable: no such file on Unix, and
    /// on Windows a name that cannot be opened, which is warned about. No
    /// file is reached for either.
    #[test]
    fn an_explicit_empty_name_is_refused_as_the_platform_opens_it() {
        let env = env(&[("GIT_CONFIG_GLOBAL", ""), ("GIT_CONFIG_SYSTEM", "")]);
        let interp = Interpolation::default();
        let reason = if cfg!(windows) {
            "Invalid argument"
        } else {
            "No such file or directory"
        };
        let warned: &[String] = if cfg!(windows) {
            &[format!("unable to access '': {reason}")]
        } else {
            &[]
        };
        for source in [
            ConfigSource::File(b""),
            ConfigSource::Global,
            ConfigSource::System,
        ] {
            for require_file in [false, true] {
                let mut warnings = Vec::new();
                let res = read_config(
                    &ReadConfig {
                        env: &env,
                        repo: None,
                        start_cwd: b"/",
                        system_config: None,
                        source,
                        includes: false,
                        require_file,
                        interpolation: &interp,
                    },
                    &mut warnings,
                );
                let warnings: Vec<String> = warnings.iter().map(ToString::to_string).collect();
                assert_eq!(warnings, warned, "{source:?}");
                if require_file {
                    assert_eq!(
                        res.unwrap_err().to_string(),
                        format!("unable to read config file '': {reason}")
                    );
                } else {
                    assert!(res.unwrap().is_empty());
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn directory_and_unreadable_files_match_git() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "[t]\n\ta = 1\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let env = env(&[]);
        let interp = Interpolation::default();
        let cwd = path::from_os(dir.path());
        let call = |src: ConfigSource<'_>, require_file: bool| {
            let mut warnings = Vec::new();
            let res = read_config(
                &ReadConfig {
                    env: &env,
                    repo: None,
                    start_cwd: &cwd,
                    system_config: None,
                    source: src,
                    includes: false,
                    require_file,
                    interpolation: &interp,
                },
                &mut warnings,
            );
            (warnings, res)
        };

        // Directory warns in both modes; fails only when `require_file` is true.
        let (w, res) = call(ConfigSource::File(&cwd), false);
        assert_eq!(w.len(), 1);
        assert!(res.unwrap().is_empty());
        let (w, res) = call(ConfigSource::File(&cwd), true);
        assert_eq!(w.len(), 1);
        assert!(
            res.unwrap_err()
                .to_string()
                .starts_with("unable to read config file")
        );

        // Unreadable file warns in both modes; fails only when `require_file` is true.
        let file_bytes = path::from_os(&file);
        if std::fs::File::open(&file).is_err() {
            let (w, res) = call(ConfigSource::File(&file_bytes), false);
            assert_eq!(w.len(), 1);
            assert!(res.unwrap().is_empty());
            let (w, res) = call(ConfigSource::File(&file_bytes), true);
            assert_eq!(w.len(), 1);
            assert!(res.unwrap_err().to_string().contains("Permission denied"));
        }
    }
}
