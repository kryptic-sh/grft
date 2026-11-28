//! git's commands as a library: [`run`] takes argv, an [`Environment`] and
//! the two output streams, does what git does with them, and returns the exit
//! code. The `grft` binary only collects those from the process and calls it;
//! another program can run a command the same way, without spawning anything.
//!
//! No git command is implemented yet: `--version` prints the version,
//! `--exec-path` the exec path, and everything else exits with an error
//! saying so.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// git's exit code for a fatal error.
const FATAL: u8 = 128;

/// The environment a command runs in: its variables and working directory,
/// given by the caller rather than read from the process.
#[derive(Debug)]
pub struct Environment {
    vars: Vec<(OsString, OsString)>,
    cwd: io::Result<PathBuf>,
}

impl Environment {
    /// An environment with these variables and working directory. The
    /// directory is the result of reading it, since git reports a failure
    /// to read it only when a command needs it. Of two variables with the
    /// same name, the later one counts.
    pub fn new(
        vars: impl IntoIterator<Item = (OsString, OsString)>,
        cwd: io::Result<PathBuf>,
    ) -> Self {
        Self {
            vars: vars.into_iter().collect(),
            cwd,
        }
    }

    /// The process's own variables and working directory.
    pub fn from_process() -> Self {
        Self::new(std::env::vars_os(), std::env::current_dir())
    }

    /// The variable `name`, if it is set.
    pub fn var(&self, name: &str) -> Option<&OsStr> {
        self.vars
            .iter()
            .rev()
            .find(|(key, _)| same_name(key, name))
            .map(|(_, value)| value.as_os_str())
    }

    /// The working directory, or why it could not be read.
    pub fn cwd(&self) -> Result<&Path, &io::Error> {
        self.cwd.as_deref()
    }
}

/// Whether `key` names the variable `name`: Windows matches variable names
/// without regard to ASCII case, as its own lookups do; Unix matches bytes.
fn same_name(key: &OsStr, name: &str) -> bool {
    if cfg!(windows) {
        key.eq_ignore_ascii_case(name)
    } else {
        key == name
    }
}

/// Run the command `args` names, as git would, and return its exit code.
///
/// `args` is the whole argv, the program name first. Output goes to
/// `stdout` and `stderr`; as in git, a write that fails changes neither the
/// output that follows nor the exit code.
pub fn run(
    args: impl IntoIterator<Item = OsString>,
    env: &Environment,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let mut args = args.into_iter();
    // The program name chooses nothing yet: run as `grft` or as `git`, it
    // behaves the same.
    let _program = args.next();
    let first = args.next();
    let first = first.as_deref().map(OsStr::as_encoded_bytes);
    match first {
        Some(b"--version" | b"-v" | b"version") => {
            // git exits 0 without a word when stdout cannot take the line
            // (a full disk, a closed pipe), so the write's result decides
            // nothing.
            let _ = writeln!(stdout, "{}", grft_core::version_line());
            0
        }
        // git reads any `--exec-path` not followed by `=` as the query, so
        // `--exec-pathfoo` prints the exec path too. `--exec-path=<dir>` sets
        // it for a command, which grft does not run yet.
        Some(arg)
            if arg
                .strip_prefix(b"--exec-path")
                .is_some_and(|rest| !rest.starts_with(b"=")) =>
        {
            match grft_core::exec_path::exec_path_in(&|name| env.var(name).map(OsStr::to_owned)) {
                Ok(mut dir) => {
                    dir.push(b'\n');
                    // As for `--version`, a line stdout cannot take is no
                    // error.
                    let _ = stdout.write_all(&dir);
                    0
                }
                Err(e) => {
                    let _ = writeln!(stderr, "fatal: {e}");
                    FATAL
                }
            }
        }
        _ => {
            let _ = writeln!(stderr, "grft: no git commands are implemented yet");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> Environment {
        Environment::new(
            vars.iter().map(|(k, v)| ((*k).into(), (*v).into())),
            Ok(PathBuf::from("/")),
        )
    }

    /// Run `args` after a program name; the exit code, stdout and stderr.
    fn run_with(args: &[&str], env: &Environment) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv = std::iter::once("grft").chain(args.iter().copied());
        let code = run(argv.map(OsString::from), env, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    /// A writer whose every write fails, as a full disk does.
    struct Full;

    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("no space left on device"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("no space left on device"))
        }
    }

    #[test]
    fn version_prints_the_version_line() {
        for flag in ["--version", "-v", "version"] {
            let got = run_with(&[flag], &env(&[]));
            assert_eq!(
                got,
                (0, format!("{}\n", grft_core::version_line()), String::new())
            );
        }
    }

    #[test]
    fn version_to_a_full_stdout_still_succeeds() {
        let mut err = Vec::new();
        let argv = ["grft", "--version"].map(OsString::from);
        assert_eq!(run(argv, &env(&[]), &mut Full, &mut err), 0);
        assert!(err.is_empty());
    }

    #[test]
    fn exec_path_reads_the_given_environment() {
        let got = run_with(&["--exec-path"], &env(&[("GIT_EXEC_PATH", "/x")]));
        assert_eq!(got, (0, "/x\n".into(), String::new()));
    }

    #[test]
    fn exec_path_to_a_full_stdout_still_succeeds() {
        let mut err = Vec::new();
        let argv = ["grft", "--exec-path"].map(OsString::from);
        let code = run(argv, &env(&[("GIT_EXEC_PATH", "/x")]), &mut Full, &mut err);
        assert_eq!(code, 0);
        assert!(err.is_empty());
    }

    #[test]
    fn exec_path_errors_are_fatal() {
        let got = run_with(&["--exec-path"], &env(&[("GRFT_GIT", "git")]));
        assert_eq!(
            got,
            (
                128,
                String::new(),
                "fatal: GRFT_GIT must name git by its absolute path, not 'git'\n".into()
            )
        );
    }

    #[test]
    fn the_later_of_two_variables_counts() {
        let got = run_with(
            &["--exec-path"],
            &env(&[("GIT_EXEC_PATH", "/x"), ("GIT_EXEC_PATH", "/y")]),
        );
        assert_eq!(got.1, "/y\n");
    }

    #[test]
    fn anything_else_is_not_implemented() {
        for args in [&[][..], &["status"], &["--exec-path=/y"]] {
            let got = run_with(args, &env(&[("GIT_EXEC_PATH", "/x")]));
            assert_eq!(
                got,
                (
                    1,
                    String::new(),
                    "grft: no git commands are implemented yet\n".into()
                )
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_argument_that_is_not_unicode_is_no_panic() {
        use std::os::unix::ffi::OsStringExt;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv = [OsString::from("grft"), OsString::from_vec(vec![0xff, b'x'])];
        assert_eq!(run(argv, &env(&[]), &mut out, &mut err), 1);
        assert_eq!(err, b"grft: no git commands are implemented yet\n");
    }

    #[cfg(windows)]
    #[test]
    fn windows_variable_names_ignore_case() {
        let got = run_with(&["--exec-path"], &env(&[("git_exec_path", "/x")]));
        assert_eq!(got.1, "/x\n");
    }

    #[cfg(unix)]
    #[test]
    fn unix_variable_names_are_exact() {
        let got = run_with(&["--exec-path"], &env(&[("git_exec_path", "/x")]));
        assert_eq!(got.0, 128);
    }
}
