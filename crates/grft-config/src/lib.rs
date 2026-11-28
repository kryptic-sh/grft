//! git's config file syntax: one source's bytes read into its entries, as
//! `git-config(1)` "CONFIGURATION FILE" describes and git 2.56.1 reads
//! them, with git's lookups and its boolean and integer values.
//!
//! [`Parser`] yields the entries one at a time, as git hands them to its
//! readers, so a caller can stop at a value it refuses before a bad line
//! further on is reached; [`ConfigFile`] holds a whole file for lookups.
//! Errors name their [`Origin`] as git's messages do.
//!
//! Scopes, `include` and `includeIf`, and writing are not here yet; see
//! `docs/plan/04-read-path.md`.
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

mod file;
mod origin;
mod parse;
mod value;

pub use file::{ConfigFile, Entry};
pub use origin::Origin;
pub use parse::{ParseError, Parser};
pub use value::{NumberReason, ValueError};
