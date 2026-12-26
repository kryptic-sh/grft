//! What grft takes from the installed git because it has no install of
//! its own: the default system config file, and git's runtime prefix for
//! `%(prefix)/` in a path value. The git asked is the one `GRFT_GIT` names
//! by its absolute path, as for `--exec-path` ([`crate::exec_path`]),
//! never one found on `PATH`.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use crate::environment::Environment;
use crate::exec_path::{
    self,
    ExecPathError,
    GRFT_FINDING_EXEC_PATH,
    GRFT_GIT,
};

/// The installed git's own system config file (`git var
/// GIT_CONFIG_SYSTEM`, `/etc/gitconfig` for a git installed under `/usr`),
/// or `None` when `GRFT_GIT` is not set (or this grft was started to find
/// the exec path): the caller then falls back to
/// [`PLATFORM_SYSTEM_CONFIG`](grft_repo::config::PLATFORM_SYSTEM_CONFIG),
/// and `GIT_CONFIG_SYSTEM` or `GIT_CONFIG_NOSYSTEM` still decide first.
/// git is asked with no `GIT_*`
/// variable, so that only its built-in answer comes back, and with no
/// global file; it still reads the system file, and dies on a bad one.
pub fn system_config(
    env: &Environment,
    stderr: &mut dyn Write,
) -> Result<Option<Vec<u8>>, ExecPathError> {
    // Set, the guard says this grft was run by another asking a git that
    // turned out to be grft: asking again would never end. A grft asked
    // for `var` does not answer it, so the grft that asked fails there.
    // (A guard left in a user's environment only stops grft from asking;
    // whoever sets variables can set GIT_CONFIG_NOSYSTEM as well.)
    if env.var(GRFT_GIT).is_none() || env.var(GRFT_FINDING_EXEC_PATH).is_some() {
        return Ok(None);
    }
    let git = exec_path::installed_git(env, std::env::current_exe)?;
    let answer = ask(
        &git,
        &["var", "GIT_CONFIG_SYSTEM"],
        env,
        &[("GIT_CONFIG_GLOBAL", "")],
        stderr,
    );
    match answer {
        // git's own `die()` exits 128: it has said why (a bad system
        // file), and that is all git says. Anything else, usage error 129
        // of a git with no such variable above all, is grft's to explain.
        Err(ExecPathError::Failed { path, status, .. }) if status.code() == Some(128) => {
            Err(ExecPathError::SystemConfigDied { path, status })
        }
        Err(ExecPathError::Failed { path, status, .. }) => {
            Err(ExecPathError::SystemConfigQuery { path, status })
        }
        other => other.map(Some),
    }
}

/// git's runtime prefix, as `%(prefix)/` expands in a path value (`/usr/`
/// for a git installed under `/usr`), from the git `GRFT_GIT` names. git
/// is asked with no `GIT_*` variable but two that keep it from reading
/// any config file, which could only get in the way.
pub fn runtime_prefix(env: &Environment, stderr: &mut dyn Write) -> Result<Vec<u8>, ExecPathError> {
    let git = exec_path::installed_git(env, std::env::current_exe)?;
    ask(
        &git,
        &[
            "-c",
            "grft.prefix=%(prefix)/",
            "config",
            "--type=path",
            "--get",
            "grft.prefix",
        ],
        env,
        &exec_path::NO_CONFIG_FILES,
        stderr,
    )
}

/// `git <args>`'s line, run with `env`'s variables less every `GIT_*` one,
/// plus `extra`, in the directory git is installed in. `GIT_DIR` names a
/// path below the git program itself, which cannot exist, so git finds no
/// repository at all: the queries asked set up a repository only if there
/// is one (`git var`, `git config --get`), and take none for a `GIT_DIR`
/// that is not one, where a search from git's directory would read the
/// config of a work tree git was built in.
/// What git writes to stderr goes to `stderr` only when it fails: grft
/// reads the same files itself and warns about them then.
fn ask(
    git: &std::path::Path,
    args: &[&str],
    env: &Environment,
    extra: &[(&str, &str)],
    stderr: &mut dyn Write,
) -> Result<Vec<u8>, ExecPathError> {
    let dir = git.parent().map_or_else(|| git.to_owned(), PathBuf::from);
    let mut vars: Vec<(OsString, OsString)> = env
        .vars()
        .filter(|(k, _)| !is_git_var(k))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    vars.extend(extra.iter().map(|(k, v)| ((*k).into(), (*v).into())));
    vars.push(("GIT_DIR".into(), git.join(NO_REPOSITORY).into_os_string()));
    let mut in_dir = env.clone();
    in_dir.set_cwd(dir);
    let mut said = Vec::new();
    let answer = exec_path::run_git(git, args, vars, &in_dir, &mut said);
    if answer.is_err() {
        let _ = stderr.write_all(&said);
    }
    answer
}

/// The name below the git program given as `GIT_DIR`: nothing can be
/// there, a program being a file.
const NO_REPOSITORY: &str = "grft-no-repository";

/// Whether `name` is one of git's variables, in the case the platform
/// matches names in.
fn is_git_var(name: &std::ffi::OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    let prefix = b"GIT_";
    bytes.len() >= prefix.len()
        && if cfg!(windows) {
            bytes[..prefix.len()].eq_ignore_ascii_case(prefix)
        } else {
            &bytes[..prefix.len()] == prefix
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn without_grft_git_there_is_no_system_file() {
        let env = Environment::new([], std::env::current_dir());
        assert_eq!(system_config(&env, &mut io::sink()).unwrap(), None);
    }

    /// A git with no `var GIT_CONFIG_SYSTEM` (before 2.42) fails with the
    /// requirement named; the query runs with no repository to find, and
    /// a grft run by a grft asking does not ask again.
    #[cfg(unix)]
    #[test]
    fn the_system_file_query_and_its_failures() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        let script = |body: &str| {
            std::fs::write(&git, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let env = |extra: &[(&str, &str)]| {
            let vars = [(GRFT_GIT, git.as_os_str().to_owned())]
                .into_iter()
                .map(|(k, v)| (k.into(), v))
                .chain(extra.iter().map(|(k, v)| ((*k).into(), (*v).into())));
            Environment::new(vars, Ok(dir.path().to_owned()))
        };
        script("echo usage >&2; exit 129");
        let err = system_config(&env(&[]), &mut io::sink()).unwrap_err();
        assert!(
            err.to_string().ends_with("(exit status: 129): grft asks git for its system config file this way, which needs git 2.42 or later"),
            "{err}"
        );
        // A git that dies with its own message (a bad system file) is
        // heard once: its words reach stderr and the error says nothing
        // more.
        script("echo 'fatal: bad config line 1 in file /etc/gitconfig' >&2; exit 128");
        let mut said = Vec::new();
        let err = system_config(&env(&[]), &mut said).unwrap_err();
        assert!(err.already_reported(), "{err}");
        assert_eq!(said, b"fatal: bad config line 1 in file /etc/gitconfig\n");
        script("exit 129");
        assert!(
            !system_config(&env(&[]), &mut io::sink())
                .unwrap_err()
                .already_reported()
        );
        // GIT_DIR names a path below the program, which cannot exist.
        script(r#"echo "$GIT_DIR""#);
        let got = system_config(&env(&[("GIT_DIR", "/elsewhere")]), &mut io::sink()).unwrap();
        assert_eq!(got.unwrap(), path_bytes(&git.join(NO_REPOSITORY)));
        let guarded = env(&[(GRFT_FINDING_EXEC_PATH, "1")]);
        assert_eq!(system_config(&guarded, &mut io::sink()).unwrap(), None);
    }

    #[cfg(unix)]
    fn path_bytes(p: &std::path::Path) -> Vec<u8> {
        p.as_os_str().as_encoded_bytes().to_vec()
    }

    #[test]
    fn git_variables_are_named_as_the_platform_matches_them() {
        assert!(is_git_var("GIT_DIR".as_ref()));
        assert!(!is_git_var("GRFT_GIT".as_ref()));
        assert!(!is_git_var("GIT".as_ref()));
        assert_eq!(is_git_var("git_dir".as_ref()), cfg!(windows));
    }

    /// The real git, when the tests are given one (`GIT_BIN`, absolute):
    /// for `/usr/bin/git` 2.56.1, `/etc/gitconfig` and `/usr/`.
    #[test]
    fn the_installed_git_answers() {
        let Some(git) = std::env::var_os("GIT_BIN").filter(|g| PathBuf::from(g).is_absolute())
        else {
            eprintln!("GIT_BIN not set: no git to ask");
            return;
        };
        let env = Environment::new(
            std::env::vars_os().chain([(GRFT_GIT.into(), git)]),
            std::env::current_dir(),
        );
        let system = system_config(&env, &mut io::sink()).unwrap().unwrap();
        let prefix = runtime_prefix(&env, &mut io::sink()).unwrap();
        assert!(prefix.ends_with(b"/"), "{prefix:?}");
        assert!(!system.is_empty());
    }
}
