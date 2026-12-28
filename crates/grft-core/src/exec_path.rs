//! `git --exec-path`: the directory git's helper programs live in.
//!
//! grft has no helpers of its own yet, so it reports an installed git's
//! exec path, and git's `t/` suite and other callers find `git-sh-setup`,
//! the merge strategies and the transport helpers there. That git is named
//! by its absolute path in [`GRFT_GIT`], never looked up on `PATH`: grft is
//! often on `PATH` as `git` itself.

use std::ffi::OsString;
use std::io::{
    self,
    Write,
};
use std::path::{
    Path,
    PathBuf,
};
use std::process::{
    Command,
    ExitStatus,
    Stdio,
};

use crate::environment::Environment;

/// Overrides the exec path, as it does for git.
pub const GIT_EXEC_PATH: &str = "GIT_EXEC_PATH";

/// The absolute path of the git whose exec path grft reports.
pub const GRFT_GIT: &str = "GRFT_GIT";

/// Set on the git grft runs to ask for its exec path. A grft that sees it
/// set, to any value, fails instead of running git again: it was either run
/// by another grft through a [`GRFT_GIT`] naming a copy of grft, or the
/// variable was left in the environment.
pub const GRFT_FINDING_EXEC_PATH: &str = "GRFT_FINDING_EXEC_PATH";

/// What keeps the git grft asks from reading any config file: none is
/// needed for its answers.
pub(crate) const NO_CONFIG_FILES: [(&str, &str); 2] =
    [("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "")];

/// Why the exec path could not be found.
#[derive(Debug, thiserror::Error)]
pub enum ExecPathError {
    #[error(
        "{GRFT_GIT} is not set: set it to git's absolute path for grft to report its exec path"
    )]
    GitNotSet,
    #[error("{GRFT_GIT} must name git by its absolute path, not '{}'", .0.display())]
    GitNotAbsolute(PathBuf),
    #[error("{GRFT_GIT} names grft itself ('{}'), not git", .0.display())]
    GitIsGrft(PathBuf),
    #[error(
        "{GRFT_FINDING_EXEC_PATH} is set, so grft will not run git again: either {GRFT_GIT} names a copy of grft, or the variable was left set"
    )]
    Recursion,
    #[error("cannot run '{}': {source}", .path.display())]
    Run {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// `git var GIT_CONFIG_SYSTEM`, which grft asks for the installed
    /// git's system config file, failed: a bad system file, or a git older
    /// than 2.42, which has no such variable.
    #[error(
        "'{} var GIT_CONFIG_SYSTEM' failed ({status}): grft asks git for its system config file this way, which needs git 2.42 or later",
        .path.display()
    )]
    SystemConfigQuery { path: PathBuf, status: ExitStatus },
    /// `git var GIT_CONFIG_SYSTEM` died with a message of its own (exit
    /// status 128, as git dies over a bad system config file), which has
    /// been written to the caller's stderr already: git prints nothing
    /// more, so the caller prints nothing more either
    /// ([`already_reported`](Self::already_reported)).
    #[error("'{} var GIT_CONFIG_SYSTEM' died ({status})", .path.display())]
    SystemConfigDied { path: PathBuf, status: ExitStatus },
    #[error("'{} {args}' failed ({status})", .path.display())]
    Failed {
        path: PathBuf,
        args: String,
        status: ExitStatus,
    },
}

impl ExecPathError {
    /// Whether git has said all there is to say already, on the stderr it
    /// was given, so that printing this error as well would print a line
    /// git does not.
    pub const fn already_reported(&self) -> bool {
        matches!(self, Self::SystemConfigDied { .. })
    }
}

/// What `git --exec-path` prints, without its newline: `GIT_EXEC_PATH`
/// when it is set and not empty, as git reads it, else what the git named
/// by [`GRFT_GIT`] prints for `--exec-path`. Reads the process
/// environment; what that git writes to stderr goes to grft's.
pub fn exec_path() -> Result<Vec<u8>, ExecPathError> {
    exec_path_in(&Environment::from_process(), &mut io::stderr())
}

/// [`exec_path`] in `env` rather than the process environment: the
/// variables are read from it, the git it runs gets exactly its variables
/// and nothing else but [`GRFT_FINDING_EXEC_PATH`] and the two that keep
/// it from reading config files (grft has read them already, as git
/// does), and what that git writes to stderr goes to `stderr`.
/// That git runs in `env`'s working directory, or, when that cannot be
/// read, in the directory it is installed in.
///
/// On Windows a process needs some variables to start at all (`SystemRoot`
/// above all; `PATH` and `TEMP` for much of what it does), and the git run
/// gets only what `env` holds: a caller building a small environment by
/// hand must put those in. [`Environment::from_process`] has them.
pub fn exec_path_in(env: &Environment, stderr: &mut dyn Write) -> Result<Vec<u8>, ExecPathError> {
    resolve(env, std::env::current_exe, stderr)
}

/// [`exec_path_in`] with grft's own path from `own_path`, so tests can
/// name one.
fn resolve(
    env: &Environment,
    own_path: impl FnOnce() -> io::Result<PathBuf>,
    stderr: &mut dyn Write,
) -> Result<Vec<u8>, ExecPathError> {
    // git treats an empty GIT_EXEC_PATH as unset.
    if let Some(dir) = env.var(GIT_EXEC_PATH).filter(|dir| !dir.is_empty()) {
        return Ok(dir.as_encoded_bytes().to_vec());
    }
    let git = installed_git(env, own_path)?;
    // grft has read the config files itself before it got here, as git
    // does, so the git it asks is kept from reading them again: what it
    // would warn about would come twice.
    let vars = env
        .vars()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .chain(NO_CONFIG_FILES.map(|(k, v)| (k.into(), v.into())));
    run_git(&git, &["--exec-path"], vars, env, stderr)
}

/// The git `GRFT_GIT` names, refused when it is relative, is grft itself,
/// or this grft was run by another looking for git.
pub(crate) fn installed_git(
    env: &Environment,
    own_path: impl FnOnce() -> io::Result<PathBuf>,
) -> Result<PathBuf, ExecPathError> {
    if env.var(GRFT_FINDING_EXEC_PATH).is_some() {
        return Err(ExecPathError::Recursion);
    }
    let git = PathBuf::from(env.var(GRFT_GIT).ok_or(ExecPathError::GitNotSet)?);
    if !git.is_absolute() {
        return Err(ExecPathError::GitNotAbsolute(git));
    }
    // Comparing paths catches grft itself and links to it before running
    // anything. When either path cannot be resolved, the guard set on the
    // child still stops a copy of grft, and running a missing git reports it.
    let own = own_path().and_then(|own| own.canonicalize());
    if let (Ok(own), Ok(target)) = (own, git.canonicalize())
        && own == target
    {
        return Err(ExecPathError::GitIsGrft(git));
    }
    Ok(git)
}

/// Run `git <args>` with exactly the variables `vars` (and the guard), in
/// `env`'s working directory (or, when that cannot be read, the directory
/// `git` is installed in), and return its line.
pub(crate) fn run_git(
    git: &Path,
    args: &[&str],
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    env: &Environment,
    stderr: &mut dyn Write,
) -> Result<Vec<u8>, ExecPathError> {
    let mut command = Command::new(git);
    command
        .args(args)
        .env_clear()
        .envs(vars)
        .env(GRFT_FINDING_EXEC_PATH, "1")
        .stdin(Stdio::null());
    // The query reads no directory, but a child runs somewhere, and never
    // in grft's own process directory by default: in `env`'s, else (when
    // it cannot be read) in the one git is installed in.
    match env.cwd() {
        Ok(cwd) => command.current_dir(cwd),
        Err(_) => command.current_dir(git.parent().unwrap_or(git)),
    };
    let output = command.output().map_err(|source| ExecPathError::Run {
        path: git.to_owned(),
        source,
    })?;
    // git's own complaint comes before grft's; a stderr that cannot take
    // it changes nothing, as for any of git's messages.
    let _ = stderr.write_all(&output.stderr);
    if !output.status.success() {
        return Err(ExecPathError::Failed {
            path: git.to_owned(),
            args: args.join(" "),
            status: output.status,
        });
    }
    // git ends the line with one newline; everything before it is the path.
    let mut line = output.stdout;
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn env_of(vars: &[(&str, &OsString)]) -> Environment {
        let vars = vars.iter().map(|(k, v)| ((*k).into(), (*v).clone()));
        Environment::new(vars, std::env::current_dir())
    }

    fn resolve_with(vars: &[(&str, &OsString)], own: &Path) -> Result<Vec<u8>, ExecPathError> {
        resolve(&env_of(vars), || Ok(own.to_owned()), &mut io::sink())
    }

    /// A file standing in for the grft binary.
    fn fake_grft(dir: &Path) -> PathBuf {
        let path = dir.join("grft");
        fs::write(&path, "").unwrap();
        path
    }

    #[test]
    fn git_exec_path_is_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let got = resolve_with(&[(GIT_EXEC_PATH, &"/x".into())], &grft).unwrap();
        assert_eq!(got, b"/x");
    }

    #[test]
    fn an_empty_git_exec_path_is_unset() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let got = resolve_with(&[(GIT_EXEC_PATH, &"".into())], &grft);
        assert!(matches!(got, Err(ExecPathError::GitNotSet)), "{got:?}");
    }

    #[test]
    fn without_grft_git_there_is_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        let got = resolve_with(&[], &fake_grft(dir.path()));
        assert!(matches!(got, Err(ExecPathError::GitNotSet)), "{got:?}");
    }

    #[test]
    fn a_relative_grft_git_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let got = resolve_with(&[(GRFT_GIT, &"bin/git".into())], &fake_grft(dir.path()));
        assert!(
            matches!(&got, Err(ExecPathError::GitNotAbsolute(p)) if p == Path::new("bin/git")),
            "{got:?}"
        );
    }

    #[test]
    fn grft_git_naming_grft_itself_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let got = resolve_with(&[(GRFT_GIT, &grft.clone().into())], &grft);
        assert!(matches!(got, Err(ExecPathError::GitIsGrft(_))), "{got:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_grft_is_grft_itself() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let link = dir.path().join("git");
        std::os::unix::fs::symlink(&grft, &link).unwrap();
        let got = resolve_with(&[(GRFT_GIT, &link.into())], &grft);
        assert!(matches!(got, Err(ExecPathError::GitIsGrft(_))), "{got:?}");
    }

    #[test]
    fn run_by_grft_looking_for_git_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let got = resolve_with(
            &[
                (GRFT_GIT, &dir.path().join("git").into()),
                (GRFT_FINDING_EXEC_PATH, &"1".into()),
            ],
            &grft,
        );
        assert!(matches!(got, Err(ExecPathError::Recursion)), "{got:?}");
    }

    #[test]
    fn an_empty_guard_still_stops_it() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let got = resolve_with(
            &[
                (GRFT_GIT, &dir.path().join("git").into()),
                (GRFT_FINDING_EXEC_PATH, &"".into()),
            ],
            &grft,
        );
        assert!(matches!(got, Err(ExecPathError::Recursion)), "{got:?}");
    }

    #[test]
    fn a_missing_git_cannot_run() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let got = resolve_with(&[(GRFT_GIT, &dir.path().join("git").into())], &grft);
        assert!(matches!(got, Err(ExecPathError::Run { .. })), "{got:?}");
    }

    /// An executable script at `dir/git` with `body`.
    #[cfg(unix)]
    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("git");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn git_s_line_is_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        // The script sees the guard, as a copy of grft would.
        let git = script(
            dir.path(),
            r#"test "$1" = --exec-path && test -n "$GRFT_FINDING_EXEC_PATH" && echo /usr/libexec/git-core"#,
        );
        let got = resolve_with(&[(GRFT_GIT, &git.into())], &grft).unwrap();
        assert_eq!(got, b"/usr/libexec/git-core");
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_git_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let git = script(dir.path(), "echo /somewhere; exit 3");
        let got = resolve_with(&[(GRFT_GIT, &git.into())], &grft);
        assert!(
            matches!(&got, Err(ExecPathError::Failed { status, .. }) if status.code() == Some(3)),
            "{got:?}"
        );
    }

    /// Without grft's own path the comparison is skipped and git still runs.
    #[cfg(unix)]
    #[test]
    fn an_unknown_own_path_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let git = script(dir.path(), "echo /usr/libexec/git-core");
        let got = resolve(
            &env_of(&[(GRFT_GIT, &git.into())]),
            || Err(io::Error::other("no own path")),
            &mut io::sink(),
        )
        .unwrap();
        assert_eq!(got, b"/usr/libexec/git-core");
    }

    /// Only the final newline is git's line ending; a `\r` before it is part
    /// of the path git printed.
    #[cfg(unix)]
    #[test]
    fn only_the_newline_is_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let git = script(dir.path(), r"printf '/a\r\n'");
        let got = resolve_with(&[(GRFT_GIT, &git.into())], &grft).unwrap();
        assert_eq!(got, b"/a\r");
    }

    /// The git run sees the caller's variables, not the process's, and
    /// its stderr reaches the caller's writer.
    #[cfg(unix)]
    #[test]
    fn git_runs_in_the_given_environment() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let git = script(
            dir.path(),
            r#"echo "said $GRFT_TEST_ONLY_IN_ENV" >&2; echo "/in/$GRFT_TEST_ONLY_IN_ENV""#,
        );
        let only = OsString::from("given");
        let mut err = Vec::new();
        let env = env_of(&[(GRFT_GIT, &git.into()), ("GRFT_TEST_ONLY_IN_ENV", &only)]);
        let got = resolve(&env, || Ok(grft), &mut err).unwrap();
        assert_eq!(got, b"/in/given");
        assert_eq!(err, b"said given\n");
    }

    /// Nothing but the given variables reaches git: not even `HOME`.
    #[cfg(unix)]
    #[test]
    fn git_gets_no_variable_the_caller_did_not_give() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let git = script(dir.path(), r#"echo "/home=${HOME-unset}""#);
        let env = env_of(&[(GRFT_GIT, &git.into())]);
        let got = resolve(&env, || Ok(grft), &mut io::sink()).unwrap();
        assert_eq!(got, b"/home=unset");
    }

    /// Caller-supplied `GIT_CONFIG_NOSYSTEM` and `GIT_CONFIG_GLOBAL` are
    /// overridden by `NO_CONFIG_FILES`.
    #[cfg(unix)]
    #[test]
    fn resolve_overrides_caller_config_vars() {
        let dir = tempfile::tempdir().unwrap();
        let grft = fake_grft(dir.path());
        let git = script(
            dir.path(),
            r#"printf '%s|%s\n' "${GIT_CONFIG_NOSYSTEM-unset}" "${GIT_CONFIG_GLOBAL-unset}""#,
        );
        let got = resolve_with(
            &[
                (GRFT_GIT, &git.into()),
                ("GIT_CONFIG_NOSYSTEM", &"0".into()),
                ("GIT_CONFIG_GLOBAL", &"/etc/gitconfig".into()),
            ],
            &grft,
        )
        .unwrap();
        assert_eq!(got, b"1|");
    }

    /// When `env.cwd()` cannot be read, `run_git` runs git in `git.parent()`.
    #[cfg(unix)]
    #[test]
    fn run_git_falls_back_to_git_parent_when_cwd_is_err() {
        let dir = tempfile::tempdir().unwrap();
        let bindir = dir.path().join("bin");
        fs::create_dir(&bindir).unwrap();
        let git = script(&bindir, "pwd");
        let env = Environment::new([], Err(io::Error::other("unreadable cwd")));
        let got = run_git(&git, &[], [], &env, &mut io::sink()).unwrap();
        assert_eq!(
            fs::canonicalize(Path::new(std::str::from_utf8(&got).unwrap())).unwrap(),
            fs::canonicalize(&bindir).unwrap()
        );
    }

    #[test]
    fn the_messages_say_what_to_do() {
        assert_eq!(
            ExecPathError::GitNotSet.to_string(),
            "GRFT_GIT is not set: set it to git's absolute path for grft to report its exec path"
        );
        assert_eq!(
            ExecPathError::GitNotAbsolute("git".into()).to_string(),
            "GRFT_GIT must name git by its absolute path, not 'git'"
        );
        assert_eq!(
            ExecPathError::Recursion.to_string(),
            "GRFT_FINDING_EXEC_PATH is set, so grft will not run git again: either GRFT_GIT names a copy of grft, or the variable was left set"
        );
    }
}
