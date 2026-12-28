//! The directory a case runs in, and the environment it runs with.
//!
//! Each side runs at the same absolute path, so output that names a path
//! (`rev-parse --show-toplevel`, an error about a file) is the same on both.
//! The fixture is built there, moved aside as the base, and copied back
//! fresh for each side.

use std::collections::BTreeMap;
use std::fs;
use std::path::{
    Path,
    PathBuf,
};
use std::process::Command;

use tempfile::TempDir;

use crate::ObjectFormat;

/// The identity and time every commit, tag and reflog entry is made with,
/// so both sides compute the same object IDs.
const AUTHOR_NAME: &str = "A U Thor";
const AUTHOR_EMAIL: &str = "author@example.com";
const COMMITTER_NAME: &str = "C O Mitter";
const COMMITTER_EMAIL: &str = "committer@example.com";
const DATE: &str = "1700000000 +0000";

pub struct Sandbox {
    dir: TempDir,
    format: ObjectFormat,
    case_env: BTreeMap<String, String>,
    /// The git under comparison, named to grft as `GRFT_GIT`.
    git: Option<PathBuf>,
}

impl Sandbox {
    /// An empty sandbox: a home directory and an empty work directory, where
    /// a case's setup builds its fixture. `git`, when given, is the git under
    /// comparison, which grft is told to take its exec path from.
    pub fn new(
        format: ObjectFormat,
        case_env: &BTreeMap<String, String>,
        git: Option<&Path>,
    ) -> Result<Self, String> {
        let dir = tempfile::Builder::new()
            .prefix("grft-oracle-")
            .tempdir()
            .map_err(|e| format!("creating a temporary directory: {e}"))?;
        let sandbox = Self {
            dir,
            format,
            case_env: case_env.clone(),
            git: git.map(Path::to_owned),
        };
        for path in [sandbox.home(), sandbox.work()] {
            fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(sandbox)
    }

    /// Where every command runs: `live/`, holding `home/` and `work/`.
    fn live(&self) -> PathBuf {
        self.dir.path().join("live")
    }

    /// The fixture, as setup left it.
    fn base(&self) -> PathBuf {
        self.dir.path().join("base")
    }

    fn home(&self) -> PathBuf {
        self.live().join("home")
    }

    /// The directory each command runs in.
    pub fn work(&self) -> PathBuf {
        self.live().join("work")
    }

    /// The directories the snapshot walks: everything a command could change
    /// outside the system.
    pub fn roots(&self) -> [(&'static str, PathBuf); 2] {
        [("home", self.home()), ("work", self.work())]
    }

    /// Keep what setup built as the base every side starts from.
    pub fn seal(&self) -> Result<(), String> {
        fs::rename(self.live(), self.base()).map_err(|e| format!("sealing the fixture: {e}"))
    }

    /// Put a fresh copy of the base where commands run.
    pub fn reset(&self) -> Result<(), String> {
        let live = self.live();
        if live.exists() {
            fs::remove_dir_all(&live).map_err(|e| format!("{}: {e}", live.display()))?;
        }
        copy_tree(&self.base(), &live)
    }

    /// `program` with `args`, set to run in the work directory with the
    /// oracle's environment and the case's own variables on top.
    pub fn command(&self, program: &Path, args: &[String]) -> Command {
        let mut command = Command::new(program);
        command.args(args).current_dir(self.work());
        for (key, _) in std::env::vars_os() {
            let bytes = key.as_encoded_bytes();
            if has_env_prefix(bytes, b"GIT_") || has_env_prefix(bytes, b"GRFT_") {
                command.env_remove(key);
            }
        }
        let home = self.home();
        command
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            // Discovery never leaves the sandbox for a repository above it.
            .env("GIT_CEILING_DIRECTORIES", self.live())
            .env("GIT_DEFAULT_HASH", self.format.name())
            .env("GIT_AUTHOR_NAME", AUTHOR_NAME)
            .env("GIT_AUTHOR_EMAIL", AUTHOR_EMAIL)
            .env("GIT_AUTHOR_DATE", DATE)
            .env("GIT_COMMITTER_NAME", COMMITTER_NAME)
            .env("GIT_COMMITTER_EMAIL", COMMITTER_EMAIL)
            .env("GIT_COMMITTER_DATE", DATE)
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat")
            .env("GIT_EDITOR", ":")
            .env("GIT_TERMINAL_PROMPT", "0");
        // grft finds real git by its absolute path, never on PATH, so each
        // side reaches the git under comparison and nothing else. git
        // ignores the variable.
        if let Some(git) = &self.git {
            command.env("GRFT_GIT", git);
        }
        command.envs(self.case_env.iter().map(|(k, v)| (k, self.expand(v))));
        command
    }

    /// A case's variable value, `{work}` in it standing for the work
    /// directory's absolute path.
    pub fn expand(&self, value: &str) -> String {
        value.replace("{work}", &self.work().display().to_string())
    }
}

/// Whether `name` begins with `prefix`, matching ASCII case-insensitively on
/// Windows and byte-for-byte elsewhere.
fn has_env_prefix(name: &[u8], prefix: &[u8]) -> bool {
    name.len() >= prefix.len()
        && if cfg!(windows) {
            name[..prefix.len()].eq_ignore_ascii_case(prefix)
        } else {
            &name[..prefix.len()] == prefix
        }
}

/// Copy the tree at `from` to `to`, which must not exist: directories,
/// files with their permissions, and symbolic links as links.
fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let err = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    fs::create_dir(to).map_err(|e| err(to, e))?;
    for entry in fs::read_dir(from).map_err(|e| err(from, e))? {
        let entry = entry.map_err(|e| err(from, e))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| err(&source, e))?;
        if kind.is_dir() {
            copy_tree(&source, &target)?;
        } else if kind.is_symlink() {
            let link = fs::read_link(&source).map_err(|e| err(&source, e))?;
            symlink(&link, &source, &target).map_err(|e| err(&target, e))?;
        } else {
            fs::copy(&source, &target).map_err(|e| err(&source, e))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn symlink(link: &Path, _source: &Path, target: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(link, target)
}

/// Windows has separate file and directory links; make the kind the
/// original is.
#[cfg(windows)]
fn symlink(link: &Path, source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::{
        FileTypeExt,
        symlink_dir,
        symlink_file,
    };
    if fs::symlink_metadata(source)?.file_type().is_symlink_dir() {
        symlink_dir(link, target)
    } else {
        symlink_file(link, target)
    }
}
