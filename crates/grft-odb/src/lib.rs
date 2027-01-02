//! Git object database reading and loose object writing for `grft`.
//!
//! Implements zlib-compressed loose object decoding, packfile (`.pack`) and
//! pack index (`.idx` v1/v2) parsing with `OFS_DELTA` and `REF_DELTA`
//! resolution, and object store lookups in both SHA-1 and SHA-256 object
//! formats.

pub mod alternates;
mod chunk;
pub mod commit_graph;
pub mod count;
mod loose;
pub mod midx;
pub mod pack;
mod store;
mod write;

use std::io;

pub use alternates::{
    MAX_ALTERNATE_DEPTH,
    parse_alternate_env_list,
    parse_alternates_file,
};
pub use commit_graph::{
    CommitGraph,
    CommitGraphEntry,
};
pub use count::{
    GarbageFile,
    GarbageKind,
    ObjectCounts,
    count_objects,
};
use grft_hash::{
    HashError,
    ObjectFormat,
    ObjectId,
    ShallowError,
};
use grft_object::{
    CommitError,
    ObjectType,
    ObjectTypeError,
};
pub use loose::{
    decode_loose_header,
    decode_loose_object,
};
pub use midx::{
    MidxEntry,
    MultiPackIndex,
};
pub use store::{
    Odb,
    PrefixMatch,
};
pub use write::{
    SharedRepository,
    SharedRepositoryError,
    WriteError,
    WriteOptions,
    hash_object_from,
};

/// Maximum number of decompressed bytes read while searching for the NUL
/// terminator of a loose object header (`<type> <size>\0`).
pub const HEADER_MAX_BYTES: usize = 64;

/// Default maximum uncompressed object payload size in bytes (64 MiB).
pub const DEFAULT_OBJECT_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Metadata parsed from a git object header (`<type> <size>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjectHeader {
    /// The object type (`blob`, `tree`, `commit`, or `tag`).
    pub kind: ObjectType,
    /// The uncompressed payload size in bytes declared by the header.
    pub size: u64,
}

/// A decoded git object: its type and uncompressed payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawObject {
    /// The object type (`blob`, `tree`, `commit`, or `tag`).
    pub kind: ObjectType,
    /// The raw uncompressed payload bytes.
    pub data: Vec<u8>,
}

/// Why reading or decoding a git object, packfile, or pack index failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OdbError {
    /// An object ID's hash format did not match the object store's format.
    #[error("object format mismatch: store uses {expected}, got {actual}")]
    FormatMismatch {
        /// The format configured on the object database.
        expected: ObjectFormat,
        /// The format of the requested object ID.
        actual: ObjectFormat,
    },

    /// No loose or packed object exists for the object ID.
    #[error("object {0} not found")]
    NotFound(ObjectId),

    /// Opening or reading from the underlying stream failed.
    #[error("I/O error reading object database: {0}")]
    Io(#[from] io::Error),

    /// Decompressing the zlib stream failed.
    #[error("zlib decompression failed: {0}")]
    Decompress(#[source] io::Error),

    /// The decompressed header exceeded [`HEADER_MAX_BYTES`] without a NUL terminator.
    #[error("loose object header exceeds {max} bytes without NUL terminator")]
    HeaderTooLong {
        /// The maximum allowed header size in bytes.
        max: usize,
    },

    /// The decompressed stream ended before the header's NUL terminator.
    #[error("unterminated loose object header")]
    UnterminatedHeader,

    /// The loose object header did not have a `<type> <size>` space separator.
    #[error("malformed loose object header: missing space separator")]
    MalformedHeader,

    /// The object type name in the loose header was not recognized.
    #[error(transparent)]
    InvalidObjectType(#[from] ObjectTypeError),

    /// The declared size in the loose header was invalid or overflowed `u64`.
    #[error("malformed loose object header: invalid size")]
    InvalidSize,

    /// The object's declared size exceeded the configured limit.
    #[error("object size {size} exceeds limit of {max} bytes")]
    TooLarge {
        /// The uncompressed size declared in the header.
        size: u64,
        /// The configured maximum object size in bytes.
        max: usize,
    },

    /// The decompressed payload ended before reaching the declared size.
    #[error("truncated object: expected {expected} bytes, got {actual}")]
    Truncated {
        /// The uncompressed size declared in the header.
        expected: u64,
        /// The actual number of decompressed payload bytes read.
        actual: u64,
    },

    /// The decompressed payload contained bytes beyond the declared size.
    #[error("object has trailing data past declared size {expected}")]
    TrailingData {
        /// The uncompressed size declared in the header.
        expected: u64,
    },

    /// The compressed stream contained trailing bytes after the zlib trailer.
    #[error("loose object has trailing bytes after zlib stream")]
    TrailingStreamData,

    /// Hashing the object failed (for example, SHA-1 collision detection).
    #[error(transparent)]
    Hash(#[from] HashError),

    /// The object's content hashed to a different ID than requested.
    #[error("object hash mismatch: expected {expected}, got {actual}")]
    HashMismatch {
        /// The object ID that was requested.
        expected: ObjectId,
        /// The object ID computed from the decompressed header and payload.
        actual: ObjectId,
    },

    /// The pack index file is malformed or truncated.
    #[error("malformed pack index: {0}")]
    InvalidPackIndex(&'static str),

    /// The pack index version is not supported.
    #[error("unsupported pack index version {0}")]
    UnsupportedPackIndexVersion(u32),

    /// A pack index v1 file was opened with a non-SHA-1 object format.
    #[error("pack index v1 is only supported for sha1 repositories")]
    UnsupportedPackIndexV1Format,

    /// The pack index trailing checksum did not match its contents.
    #[error("pack index checksum mismatch: expected {expected}, got {actual}")]
    PackIndexChecksumMismatch {
        /// The checksum recorded in the pack index trailer.
        expected: ObjectId,
        /// The checksum computed over the pack index body.
        actual: ObjectId,
    },

    /// A pack index v2 entry's recorded CRC32 did not match the packfile bytes.
    #[error("index CRC mismatch for object {oid} at offset {offset}")]
    PackIndexCrcMismatch {
        /// The object ID whose CRC32 mismatched.
        oid: ObjectId,
        /// The byte offset of the entry in the `.pack` file.
        offset: u64,
        /// The CRC32 stored in the `.idx` v2 file.
        expected: u32,
        /// The CRC32 computed over the `.pack` entry bytes.
        actual: u32,
    },

    /// The object count in the pack index did not match the packfile header.
    #[error("pack object count mismatch: index has {index_count}, pack header has {pack_count}")]
    PackObjectCountMismatch {
        /// The number of objects in the `.idx` file.
        index_count: usize,
        /// The number of objects declared in the `.pack` header.
        pack_count: u32,
    },

    /// The packfile is malformed or truncated.
    #[error("malformed packfile: {0}")]
    InvalidPackFile(&'static str),

    /// The packfile version is not supported.
    #[error("unsupported packfile version {0}")]
    UnsupportedPackVersion(u32),

    /// The packfile trailing checksum did not match its contents.
    #[error("packfile checksum mismatch: expected {expected}, got {actual}")]
    PackChecksumMismatch {
        /// The checksum recorded in the packfile trailer.
        expected: ObjectId,
        /// The checksum computed over the packfile body.
        actual: ObjectId,
    },

    /// An entry header in the packfile used an invalid or reserved object type ID.
    #[error("invalid packed object type {0}")]
    InvalidPackObjectType(u8),

    /// An offset into a packfile is out of bounds or invalid.
    #[error("invalid pack offset {0}")]
    InvalidPackOffset(u64),

    /// Applying or parsing a pack delta failed.
    #[error("malformed pack delta: {0}")]
    InvalidDelta(&'static str),

    /// A delta's recorded base size did not match the actual base object size.
    #[error("delta base size mismatch: expected {expected} bytes, got {actual}")]
    DeltaBaseSizeMismatch {
        /// The base size recorded at the start of the delta.
        expected: u64,
        /// The actual byte length of the resolved base object.
        actual: usize,
    },

    /// A delta chain exceeded the maximum allowed depth.
    #[error("delta chain depth exceeds maximum of {max}")]
    DeltaDepthExceeded {
        /// The maximum permitted delta chain depth.
        max: usize,
    },

    /// An `info/alternates` file or `GIT_ALTERNATE_OBJECT_DIRECTORIES` entry is malformed.
    #[error("malformed alternates: {0}")]
    InvalidAlternates(&'static str),

    /// A `multi-pack-index` file is malformed or truncated.
    #[error("malformed multi-pack-index: {0}")]
    InvalidMidx(&'static str),

    /// A `multi-pack-index` version is not supported.
    #[error("unsupported multi-pack-index version {0}")]
    UnsupportedMidxVersion(u8),

    /// A `multi-pack-index` hash version does not match the repository format.
    #[error("multi-pack-index hash version {0} does not match object format")]
    MidxHashMismatch(u8),

    /// The `multi-pack-index` trailing checksum did not match its contents.
    #[error("multi-pack-index checksum mismatch: expected {expected}, got {actual}")]
    MidxChecksumMismatch {
        /// The checksum recorded in the MIDX trailer.
        expected: ObjectId,
        /// The checksum computed over the MIDX body.
        actual: ObjectId,
    },

    /// The shallow file is malformed or too large.
    #[error(transparent)]
    Shallow(#[from] ShallowError),

    /// Parsing a commit object failed.
    #[error(transparent)]
    Commit(#[from] CommitError),

    /// A `commit-graph` file or chain is malformed or truncated.
    #[error("malformed commit-graph: {0}")]
    InvalidCommitGraph(&'static str),

    /// A `commit-graph` version is not supported.
    #[error("unsupported commit-graph version {0}")]
    UnsupportedCommitGraphVersion(u8),

    /// A `commit-graph` hash version does not match the repository format.
    #[error("commit-graph hash version {0} does not match object format")]
    CommitGraphHashMismatch(u8),

    /// The `commit-graph` trailing checksum did not match its contents.
    #[error("commit-graph checksum mismatch: expected {expected}, got {actual}")]
    CommitGraphChecksumMismatch {
        /// The checksum recorded in the commit-graph trailer.
        expected: ObjectId,
        /// The checksum computed over the commit-graph body.
        actual: ObjectId,
    },
}
