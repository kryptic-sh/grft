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

use grft_config::{
    CommandLineError,
    Entry,
    command_line::GIT_CONFIG_COUNT,
};

use crate::discover::{
    DiscoverError,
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
                Some(file) => (!file.is_empty()).then_some(file),
                None => default_system.map(<[u8]>::to_vec),
            }
        };
        let global = match var(vars::GIT_CONFIG_GLOBAL) {
            Some(file) if file.is_empty() => Vec::new(),
            Some(file) => vec![file],
            None => {
                let home = path_var(vars::HOME);
                let xdg = match var(vars::XDG_CONFIG_HOME) {
                    Some(xdg) if !xdg.is_empty() => Some([&xdg[..], b"/git/config"].concat()),
                    _ => home
                        .as_ref()
                        .map(|home| [&home[..], b"/.config/git/config"].concat()),
                };
                let dot = home.map(|home| [&home[..], b"/.gitconfig"].concat());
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

/// One entry as loaded, with the name its file has in messages (`None`
/// for the command line).
#[derive(Debug, Clone)]
pub(crate) struct Loaded {
    pub(crate) entry: Entry,
    pub(crate) file: Option<Vec<u8>>,
}

/// Tracks config keys already seen in a cached lookup pass so a name cut
/// at a NUL (`section.Sub` from `[section "Sub\0"]`) whose lowercased key
/// is already present attaches to that existing key, as git's configset
/// lookups do.
#[derive(Default)]
pub(crate) struct KeyResolver {
    seen: HashSet<Vec<u8>>,
}

impl KeyResolver {
    /// The key name git's configset resolves `entry` to: its normalized key
    /// if that key already appeared earlier, otherwise its raw name.
    pub(crate) fn resolve(&mut self, entry: &Entry) -> Vec<u8> {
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
}
