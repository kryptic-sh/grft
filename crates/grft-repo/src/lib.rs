//! Finding and opening a git repository, as git 2.56.1 does before a
//! command runs: [`discover`] searches from a working directory (or takes
//! `GIT_DIR` and `GIT_WORK_TREE`), reads the repository format from its
//! config, and gives the [`Repository`]: its git dir, common dir, work
//! tree, the prefix of the working directory within it, whether it is
//! bare, its object format and its ref storage.
//!
//! Only the repository's own config is read: the global and system
//! config, `include` and the `safe.directory` ownership check come later
//! (`docs/plan/04-read-path.md`). Paths are bytes in git's form
//! ([`path`]): [`path::to_os`] gives the OS's path for one (on Unix, the
//! same bytes; on Windows, the UTF-8 they are, `/` and all, which Windows
//! takes), and [`path::from_os`] the other way.

mod discover;
pub mod environment;
pub mod format;
pub mod gitfile;
pub mod layout;
pub mod path;
mod search;
pub mod settings;

pub use discover::{
    BadBoolean, DOT_GIT, DiscoverError, Discovery, GIT_DIR_MAX, Options, REPORT_LINE_MAX,
    Repository, SHALLOW_PIECE_MAX, ShallowError, Warning, discover, discover_with_warnings,
    report_line, vars,
};
pub use environment::Environment;
pub use format::{EntryProblem, Format, FormatError, RefStorage};
pub use search::{ceilings, longest_ceiling};
pub use settings::{SettingError, SettingProblem};
