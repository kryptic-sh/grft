//! Git reference storage reading (`files` and `reftable` backends) for `grft`.
//!
//! Supports reference name validation, loose refs, `packed-refs`, reftable
//! stacks, symbolic reference dereferencing, per-worktree pseudo-references
//! (`HEAD`, `FETCH_HEAD`, `refs/bisect/*`, etc.), DWIM resolution, and reflog
//! parsing across both SHA-1 and SHA-256 object formats.

pub mod format;
pub mod loose;
pub mod packed;
pub mod reflog;
pub mod reftable;
pub mod store;

use std::fmt;
use std::io;

pub use format::{
    check_ref_format,
    is_per_worktree_ref,
    is_valid_refname,
};
use grft_hash::{
    ObjectId,
    ObjectIdError,
};
use grft_object::IdentError;
pub use loose::parse_loose_ref;
pub use packed::PackedRefs;
pub use reflog::{
    ReflogEntry,
    ReflogIdentity,
    parse_reflog,
};
pub use reftable::{
    Reftable,
    ReftableFooter,
    ReftableHeader,
    ReftableLogRecord,
    ReftableLogValue,
    ReftableRefRecord,
    ReftableRefValue,
    ReftableStack,
    format_tz_offset,
    parse_tables_list,
};
pub use store::{
    DwimMatch,
    RefStore,
};

/// Reference storage backend format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RefBackend {
    /// Loose reference files and `packed-refs` (`files` backend).
    #[default]
    Files,
    /// Binary reftable stack (`reftable` backend).
    Reftable,
}

/// Maximum number of reference reads (up to `MAX_SYMREF_DEPTH - 1` symbolic
/// hops) allowed when resolving a ref, matching git's `SYMREF_MAXDEPTH`.
pub const MAX_SYMREF_DEPTH: usize = 5;

/// The target stored directly inside a reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RefTarget {
    /// A direct object ID target.
    Direct(ObjectId),
    /// A symbolic reference target pointing to another reference name.
    Symbolic(Vec<u8>),
}

/// A reference entry as read from loose or packed storage, before symbolic
/// dereferencing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reference {
    /// Full reference name bytes (for example, `b"refs/heads/main"` or `b"HEAD"`).
    pub name: Vec<u8>,
    /// Direct object ID or symbolic target ref name.
    pub target: RefTarget,
    /// Optional peeled object ID (present for annotated tags in `packed-refs`).
    pub peeled: Option<ObjectId>,
}

/// A fully dereferenced reference pointing to a direct [`ObjectId`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedRef {
    /// Final non-symbolic reference name bytes after dereferencing any symbolic
    /// references.
    pub name: Vec<u8>,
    /// The resolved object ID.
    pub oid: ObjectId,
    /// Optional peeled object ID when the final ref came from `packed-refs`
    /// with a peel line.
    pub peeled: Option<ObjectId>,
    /// Symbolic reference names traversed before reaching [`Self::name`],
    /// in lookup order (empty when the starting ref was direct).
    pub symref_chain: Vec<Vec<u8>>,
}

/// Why reading or parsing git references or reflogs failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RefError {
    /// An I/O error occurred while reading reference files.
    #[error("I/O error reading references: {0}")]
    Io(#[from] io::Error),

    /// A hex object ID in a reference or reflog was malformed.
    #[error(transparent)]
    InvalidObjectId(#[from] ObjectIdError),

    /// A reference name violated git's ref format rules.
    #[error("invalid reference name: {}", Lossy(.name))]
    InvalidRefname {
        /// The rejected reference name bytes.
        name: Vec<u8>,
    },

    /// A symbolic reference file contained `ref:` with no target name.
    #[error("symbolic reference has an empty target")]
    EmptySymrefTarget,

    /// Resolving a symbolic reference chain exceeded [`MAX_SYMREF_DEPTH`] reads
    /// (up to `MAX_SYMREF_DEPTH - 1` symbolic hops).
    #[error("symbolic reference loop or depth limit ({depth}) exceeded for {}", Lossy(.name))]
    SymrefLoop {
        /// The starting reference name bytes.
        name: Vec<u8>,
        /// The configured maximum symref traversal depth.
        depth: usize,
    },

    /// A `packed-refs` file was malformed at the given 1-based line number.
    #[error("malformed packed-refs at line {line}: {reason}")]
    InvalidPackedRefs {
        /// 1-based line number where parsing failed.
        line: usize,
        /// Human-readable description of the syntax error.
        reason: &'static str,
    },

    /// A binary reftable file or `tables.list` was malformed.
    #[error("malformed reftable: {reason}")]
    InvalidReftable {
        /// Human-readable description of the syntax or format error.
        reason: &'static str,
    },

    /// A reflog file was malformed at the given 1-based line number.
    #[error("malformed reflog at line {line}: {reason}")]
    InvalidReflog {
        /// 1-based line number where parsing failed.
        line: usize,
        /// Human-readable description of the syntax error.
        reason: &'static str,
    },

    /// The identity segment of a reflog entry failed to parse.
    #[error("malformed reflog identity at line {line}: {source}")]
    InvalidReflogIdentity {
        /// 1-based line number where parsing failed.
        line: usize,
        /// Underlying identity parse failure.
        #[source]
        source: IdentError,
    },

    /// A reference or reflog file exceeded the configured maximum read size.
    #[error("reference file exceeds limit of {max} bytes")]
    TooLarge {
        /// The maximum permitted file size in bytes.
        max: usize,
    },

    /// A reference path could not be represented safely on the host OS.
    #[error("unsafe or invalid reference path: {}", Lossy(.path))]
    InvalidPath {
        /// The offending reference path bytes.
        path: Vec<u8>,
    },
}

/// Displays arbitrary bytes lossily as UTF-8 in error messages.
struct Lossy<'a>(&'a [u8]);

impl fmt::Display for Lossy<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.0))
    }
}
