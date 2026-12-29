//! Where config came from, as git's messages name it.

use std::fmt;
use std::path::PathBuf;

/// The source of a config file's bytes, which git's error messages name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Origin {
    /// A file, by its path as git opened it: `in file <path>`.
    File(PathBuf),
    /// A blob, as `git config --blob` reads one: `in blob <name>`.
    Blob(Vec<u8>),
    /// Standard input, as `git config --file -` reads it:
    /// `in standard input`.
    Stdin,
    /// A submodule's `.gitmodules` read from a commit:
    /// `in submodule-blob <name>`.
    SubmoduleBlob(Vec<u8>),
    /// The command line: `in command line <name>`. `-c` and
    /// `GIT_CONFIG_PARAMETERS` give no name, and git's messages then name
    /// no origin at all.
    CommandLine(Option<Vec<u8>>),
    /// A source of none of these kinds: `in <name>`.
    Other(Vec<u8>),
}

impl Origin {
    /// What follows a message to say where the config came from: ` in
    /// file .git/config`, or nothing for an origin with no name.
    pub const fn phrase(&self) -> Phrase<'_> {
        Phrase(self)
    }
}

/// Display helper for [`Origin::phrase`].
pub struct Phrase<'a>(&'a Origin);

impl fmt::Display for Phrase<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lossy = String::from_utf8_lossy;
        match self.0 {
            Origin::File(path) => write!(f, " in file {}", path.display()),
            Origin::Blob(name) => write!(f, " in blob {}", lossy(name)),
            Origin::Stdin => f.write_str(" in standard input"),
            Origin::SubmoduleBlob(name) => write!(f, " in submodule-blob {}", lossy(name)),
            Origin::CommandLine(Some(name)) => write!(f, " in command line {}", lossy(name)),
            Origin::CommandLine(None) => Ok(()),
            Origin::Other(name) => write!(f, " in {}", lossy(name)),
        }
    }
}
