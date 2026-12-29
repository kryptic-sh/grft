//! The git library behind grft. Almost nothing is implemented yet: this crate
//! is the workspace's home for the object store, refs, index and the commands
//! built on them. See `docs/plan/` for what goes here and in what order.

/// The variables and working directory a command runs in.
pub use grft_repo::environment;
pub mod exec_path;
pub mod install;

/// Config file syntax, lookups and value types: the [`grft_config`] crate.
pub use grft_config as config;
/// Object IDs and hashing: the [`grft_hash`] crate.
pub use grft_hash as hash;
/// Parsing and formatting git objects: the [`grft_object`] crate.
pub use grft_object as object;
/// Reading git objects from the object database: the [`grft_odb`] crate.
pub use grft_odb as odb;
/// Reading git references and reflogs: the [`grft_refs`] crate.
pub use grft_refs as refs;
/// Finding and opening a repository: the [`grft_repo`] crate.
pub use grft_repo as repo;
/// Git revision syntax (`gitrevisions`) and range resolution: the
/// [`grft_revision`] crate.
pub use grft_revision as revision;

/// The git release grft is compatible with, and is tested against.
pub const GIT_VERSION: &str = "2.56.1";

/// What `git version` prints: git's line, so tools reading git's version
/// number get the release grft matches, with grft's own version after it.
pub fn version_line() -> String {
    format!(
        "git version {GIT_VERSION} (grft {})",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_version_line_leads_with_git_s() {
        assert_eq!(
            super::version_line(),
            format!("git version 2.56.1 (grft {})", env!("CARGO_PKG_VERSION"))
        );
    }
}
