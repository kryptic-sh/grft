//! The environment a command runs in, held as a value so a caller (a test,
//! a program embedding grft) can give one other than the process's own.

use std::ffi::{
    OsStr,
    OsString,
};
use std::io;
use std::path::{
    Path,
    PathBuf,
};
use std::sync::Arc;

/// The environment a command runs in: its variables and working directory,
/// given by the caller rather than read from the process.
#[derive(Debug, Clone)]
pub struct Environment {
    vars: Vec<(OsString, OsString)>,
    cwd: Result<PathBuf, Arc<io::Error>>,
}

impl Environment {
    /// An environment with these variables and working directory. The
    /// directory is the result of reading it, since git reports a failure
    /// to read it only when a command needs it; it must be absolute, and a
    /// relative one is kept as that failure, so nothing is ever resolved
    /// against the process's own directory. Of two variables with the same
    /// name, the later one counts.
    pub fn new(
        vars: impl IntoIterator<Item = (OsString, OsString)>,
        cwd: io::Result<PathBuf>,
    ) -> Self {
        Self {
            vars: vars.into_iter().collect(),
            cwd: cwd.and_then(absolute).map_err(Arc::new),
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

    /// Every variable, in the order given; a name may repeat, the later
    /// one counting.
    pub fn vars(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> {
        self.vars
            .iter()
            .map(|(k, v)| (k.as_os_str(), v.as_os_str()))
    }

    /// The working directory, or why it could not be read.
    pub fn cwd(&self) -> Result<&Path, &io::Error> {
        self.cwd.as_deref().map_err(|e| &**e)
    }

    /// Set the variable `name` to `value`, over any value it had.
    pub fn set_var(&mut self, name: impl Into<OsString>, value: impl Into<OsString>) {
        self.vars.push((name.into(), value.into()));
    }

    /// Move to the directory `cwd`, which must be absolute (a relative one
    /// leaves the working directory unreadable, as in [`new`](Self::new)).
    pub fn set_cwd(&mut self, cwd: PathBuf) {
        self.cwd = absolute(cwd).map_err(Arc::new);
    }
}

/// `cwd`, refused unless it is absolute.
fn absolute(cwd: PathBuf) -> io::Result<PathBuf> {
    if cwd.is_absolute() {
        Ok(cwd)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the working directory '{}' is not absolute", cwd.display()),
        ))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn a_relative_working_directory_is_refused() {
        let env = Environment::new([], Ok(PathBuf::from("rel")));
        let err = env.cwd().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let mut env = Environment::new([], std::env::current_dir());
        env.set_cwd(PathBuf::from("rel"));
        assert!(env.cwd().is_err());
    }
}
