//! Git object database reading for `grft`.
//!
//! Currently implements zlib-compressed loose object decoding and loose
//! object store lookups in both SHA-1 and SHA-256 object formats.

mod loose;
mod store;

use std::io;

use grft_hash::{
    HashError,
    ObjectFormat,
    ObjectId,
};
use grft_object::{
    ObjectType,
    ObjectTypeError,
};
pub use loose::{
    decode_loose_header,
    decode_loose_object,
};
pub use store::Odb;

/// Maximum number of decompressed bytes read while searching for the NUL
/// terminator of a loose object header (`<type> <size>\0`).
pub const HEADER_MAX_BYTES: usize = 64;

/// Default maximum uncompressed object payload size in bytes (64 MiB).
pub const DEFAULT_OBJECT_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Metadata parsed from a loose git object header (`<type> <size>\0`).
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

/// Why reading or decoding a loose git object failed.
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

    /// No loose object file exists at the expected path for the object ID.
    #[error("loose object {0} not found")]
    NotFound(ObjectId),

    /// Opening or reading from the underlying stream failed.
    #[error("I/O error reading loose object: {0}")]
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
    #[error("loose object size {size} exceeds limit of {max} bytes")]
    TooLarge {
        /// The uncompressed size declared in the header.
        size: u64,
        /// The configured maximum object size in bytes.
        max: usize,
    },

    /// The decompressed payload ended before reaching the declared size.
    #[error("truncated loose object: expected {expected} bytes, got {actual}")]
    Truncated {
        /// The uncompressed size declared in the header.
        expected: u64,
        /// The actual number of decompressed payload bytes read.
        actual: u64,
    },

    /// The decompressed payload contained bytes beyond the declared size.
    #[error("loose object has trailing data past declared size {expected}")]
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
}
