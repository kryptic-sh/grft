//! Finding and opening a git repository, as git 2.56.1 does before a
//! command runs: [`discover`] searches from a working directory (or takes
//! `GIT_DIR` and `GIT_WORK_TREE`), reads the repository format from its
//! config, and gives the [`Repository`]: its git dir, common dir, work
//! tree, the prefix of the working directory within it, whether it is
//! bare, its object format and its ref storage.
//!
//! Before it reads a repository the search found, it checks, as git does,
//! that the user owns it ([`user`]) or `safe.directory` takes it, and that
//! `safe.bareRepository` allows a bare one ([`safe`]), from the protected
//! configuration: the system and global files and the command line
//! ([`config`]). After setup it reads every scope, following `include` and
//! `includeIf` ([`mod@include`]). Paths are bytes in git's form
//! ([`path`]): [`path::to_os`] gives the OS's path for one (on Unix, the
//! same bytes; on Windows, the UTF-8 they are, `/` and all, which Windows
//! takes), and [`path::from_os`] the other way.

pub mod config;
mod discover;
pub mod environment;
pub mod format;
pub mod gitfile;
pub mod include;
pub mod layout;
pub mod path;
pub mod safe;
mod search;
pub mod settings;
pub mod user;

pub use discover::{
    BadBoolean,
    DOT_GIT,
    DiscoverError,
    Discovery,
    GIT_DIR_MAX,
    Options,
    REPORT_LINE_MAX,
    Repository,
    Warning,
    discover,
    discover_with_warnings,
    report,
    report_line,
    vars,
};
pub use environment::Environment;
pub use format::{
    EntryProblem,
    Format,
    FormatError,
    RefStorage,
};
/// The shallow file, which [`Repository::is_shallow`] reads.
pub use grft_hash::{
    SHALLOW_PIECE_MAX,
    ShallowError,
};
pub use search::{
    ceilings,
    longest_ceiling,
};
pub use settings::{
    SettingError,
    SettingProblem,
    VariableSource,
    check_outside_repository,
};
