use std::fmt;

use grft_hash::{
    ObjectId,
    ObjectIdError,
};
use grft_object::{
    CommitError,
    ObjectType,
    TagError,
    TreeError,
};
use grft_odb::OdbError;
use grft_refs::RefError;

/// Why parsing or resolving a git revision or range failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RevisionError {
    /// The revision specification was empty.
    #[error("empty revision specification")]
    Empty,

    /// The revision specification was syntactically invalid.
    #[error("invalid revision syntax '{}': {reason}", Lossy(.spec))]
    InvalidSyntax {
        /// The rejected revision specification bytes.
        spec: Vec<u8>,
        /// Description of the syntax error.
        reason: &'static str,
    },

    /// A `{...}` selector or peel suffix lacked a closing `}`.
    #[error("unclosed '{{' in revision '{}'", Lossy(.spec))]
    UnclosedBrace {
        /// The rejected revision specification bytes.
        spec: Vec<u8>,
    },

    /// A numeric index or generation count could not be parsed as `usize`.
    #[error("invalid numeric suffix in revision '{}'", Lossy(.spec))]
    InvalidNumber {
        /// The rejected revision specification bytes.
        spec: Vec<u8>,
    },

    /// A `^{<type>}` peel target was not a recognized git object type.
    #[error("unknown peel type '^{{{}}}'", Lossy(.kind))]
    InvalidPeelType {
        /// The unrecognized peel type bytes inside `^{...}`.
        kind: Vec<u8>,
    },

    /// Valid syntax whose resolution requires state not provided here
    /// (for example, `@{upstream}` or index `:path`).
    #[error("unsupported revision feature: {feature}")]
    Unsupported {
        /// Name of the unsupported feature.
        feature: &'static str,
    },

    /// No reference, object ID, or describe target matched the revision.
    #[error("unknown revision '{}'", Lossy(.0))]
    NotFound(Vec<u8>),

    /// An abbreviated object ID matched more than one object in the database.
    #[error("ambiguous object ID prefix '{}'", Lossy(.prefix))]
    AmbiguousObjectId {
        /// The ambiguous hex prefix bytes.
        prefix: Vec<u8>,
        /// All matching object IDs sorted by [`ObjectId`].
        candidates: Vec<ObjectId>,
    },

    /// A commit did not have the requested 1-based parent.
    #[error("commit {oid} has no parent {parent}")]
    MissingParent {
        /// The commit whose parent was requested.
        oid: ObjectId,
        /// The 1-based parent index.
        parent: usize,
    },

    /// An object had an unexpected type for the requested operation or peel.
    #[error("expected {expected} for object {oid}, got {actual}")]
    InvalidObjectType {
        /// The object ID whose type mismatched.
        oid: ObjectId,
        /// The required object type or category.
        expected: &'static str,
        /// The actual object type found in the database.
        actual: ObjectType,
    },

    /// A path inside `<rev>:<path>` was not found in the tree.
    #[error("path '{}' does not exist in tree", Lossy(.0))]
    PathNotFound(Vec<u8>),

    /// A relative `<rev>:../path` escaped above the repository root.
    #[error("path '{}' is outside repository", Lossy(.0))]
    PathOutsideWorktree(Vec<u8>),

    /// A `<rev>:<path>/` lookup resolved to a non-tree object.
    #[error("path '{}' is not a tree", Lossy(.0))]
    PathNotATree(Vec<u8>),

    /// A reference had no reflog entries.
    #[error("reflog for '{}' does not exist or is empty", Lossy(.refname))]
    ReflogNotFound {
        /// The reference whose reflog was empty or missing.
        refname: Vec<u8>,
    },

    /// A `@{<n>}` index exceeded the length of the reference's reflog.
    #[error("reflog entry {index} does not exist for '{}'", Lossy(.refname))]
    ReflogOutOfRange {
        /// The reference whose reflog was queried.
        refname: Vec<u8>,
        /// The requested 0-based reflog index.
        index: usize,
        /// The number of entries in the reflog.
        count: usize,
    },

    /// No reachable commit matched a `:/<text>` or `^{/<text>}` search.
    #[error("no commit message matching '{}'", Lossy(.0))]
    NoMatchingCommit(Vec<u8>),

    /// Annotated tag dereferencing hit a cycle or exceeded the depth limit.
    #[error("tag dereference loop or depth limit ({max_depth}) exceeded at {oid}")]
    TagLoop {
        /// The tag object ID where traversal stopped.
        oid: ObjectId,
        /// The configured maximum tag chain depth.
        max_depth: usize,
    },

    /// Commit graph traversal encountered a parent cycle.
    #[error("commit cycle detected at {0}")]
    CommitCycle(ObjectId),

    /// No candidate tags or refs matched the `describe` filters.
    #[error("No names found, cannot describe anything.")]
    NoNamesFound,

    /// No tag directly pointed at the commit when exact match was requested.
    #[error("no tag exactly matches '{0}'")]
    NoExactTagMatch(ObjectId),

    /// No candidate tag was reachable from the commit.
    #[error("No tags can describe '{0}'.\nTry --always, or create some tags.")]
    NoTagsCanDescribe(ObjectId),

    /// Reading from the object database failed.
    #[error(transparent)]
    Odb(#[from] OdbError),

    /// Reading from the reference store failed.
    #[error(transparent)]
    Refs(#[from] RefError),

    /// Parsing a commit object failed.
    #[error(transparent)]
    Commit(#[from] CommitError),

    /// Parsing a tree object failed.
    #[error(transparent)]
    Tree(#[from] TreeError),

    /// Parsing an annotated tag object failed.
    #[error(transparent)]
    Tag(#[from] TagError),

    /// Parsing an object ID failed.
    #[error(transparent)]
    ObjectId(#[from] ObjectIdError),
}

/// Displays arbitrary bytes lossily as UTF-8 in error messages.
struct Lossy<'a>(&'a [u8]);

impl fmt::Display for Lossy<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.0))
    }
}
