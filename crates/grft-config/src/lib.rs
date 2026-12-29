//! git's config file syntax: one source's bytes read into its entries, as
//! `git-config(1)` "CONFIGURATION FILE" describes and git 2.56.1 reads
//! them, with git's lookups and its boolean and integer values.
//!
//! [`Parser`] yields the entries one at a time, as git hands them to its
//! readers, so a caller can stop at a value it refuses before a bad line
//! further on is reached; [`ConfigFile`] holds a whole file for lookups.
//! Errors name their [`Origin`] as git's messages do.
//!
//! [`command_line()`] reads the config given on the command line (`-c`,
//! `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_COUNT`) into entries, and
//! [`parse_key`] checks a key as git does. Where config files are and in
//! which order git reads them is `grft-repo`'s, which has the environment
//! and the filesystem, and so are `include` and `includeIf` (its `include`
//! module, matching conditions with this crate's [`wildmatch`]). Writing is
//! not here yet (`docs/plan/write-path.md`).
//!
//! ```
//! use std::path::Path;
//!
//! let file = grft_config::ConfigFile::parse(
//!     b"[core]\n\trepositoryformatversion = 0\n\tbare\n",
//!     Path::new(".git/config"),
//! )?;
//! assert_eq!(file.get_int(b"core.repositoryFormatVersion")?, Some(0));
//! assert_eq!(file.get_bool(b"core.bare")?, Some(true));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod color;
pub mod command_line;
mod file;
mod key;
mod origin;
mod parse;
mod value;
pub mod wildmatch;

pub use color::{
    ColorError,
    parse_color,
};
pub use command_line::{
    CommandLineError,
    command_line,
};
pub use file::{
    ConfigFile,
    Entry,
};
pub use key::{
    KeyError,
    parse_key,
};
pub use origin::Origin;
pub use parse::{
    ParseError,
    Parser,
};
pub use value::{
    BoolOrInt,
    NumberReason,
    ValueError,
    parse_bool,
    parse_bool_or_int,
    parse_int,
    parse_uint,
};

/// Bytes in a message, as UTF-8 where they are.
struct Lossy<'a>(&'a [u8]);

impl std::fmt::Display for Lossy<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.0))
    }
}
