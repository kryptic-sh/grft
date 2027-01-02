//! Strict parsing and formatting for git's four object types:
//! [`Blob`], [`Tree`], [`Commit`], and [`Tag`].
//!
//! All paths, names, and messages are preserved as raw byte slices rather than
//! UTF-8 strings, and every parser takes an [`ObjectFormat`] so SHA-1 and
//! SHA-256 objects share one code path.

mod attributes;
mod blob;
mod check;
mod commit;
mod header;
mod ident;
mod tag;
mod tree;
mod unquote;

use std::fmt;
use std::str::FromStr;

pub use attributes::{
    AttributesScan,
    scan_attributes,
};
pub use blob::Blob;
pub use check::{
    ATTRIBUTES_MAX_BYTES,
    CheckError,
    Checked,
    DotFile,
    attributes_too_large,
    check_attributes,
    check_object,
    check_submodule,
    modules_unparsable,
};
pub use commit::{
    Commit,
    CommitError,
};
use grft_hash::{
    HashError,
    ObjectFormat,
    ObjectId,
};
pub use ident::{
    IdentError,
    Identity,
};
pub use tag::{
    Tag,
    TagError,
};
pub use tree::{
    EntryMode,
    Tree,
    TreeEntry,
    TreeError,
    quote_path_c_style,
};
pub use unquote::unquote_c_style;

/// One of git's four object types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectType {
    /// File contents.
    Blob,
    /// Directory listing of [`TreeEntry`] values.
    Tree,
    /// Commit pointing to a tree, parents, author, committer, and message.
    Commit,
    /// Annotated tag pointing to another object.
    Tag,
}

/// Why bytes do not name a known git [`ObjectType`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ObjectTypeError {
    /// The type name is not `blob`, `tree`, `commit`, or `tag`.
    #[error("invalid object type: {}", Lossy(.0))]
    Unknown(Vec<u8>),
}

impl ObjectType {
    /// The ASCII bytes git writes in object headers for this type.
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::Blob => b"blob",
            Self::Tree => b"tree",
            Self::Commit => b"commit",
            Self::Tag => b"tag",
        }
    }

    /// The lowercase ASCII name of this type.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Commit => "commit",
            Self::Tag => "tag",
        }
    }

    /// Parses an exact git object type name (`blob`, `tree`, `commit`, or `tag`).
    ///
    /// # Errors
    ///
    /// Returns [`ObjectTypeError::Unknown`] if `bytes` is not one of the four
    /// lowercase object type names.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ObjectTypeError> {
        match bytes {
            b"blob" => Ok(Self::Blob),
            b"tree" => Ok(Self::Tree),
            b"commit" => Ok(Self::Commit),
            b"tag" => Ok(Self::Tag),
            _ => Err(ObjectTypeError::Unknown(bytes.to_vec())),
        }
    }
}

impl fmt::Display for ObjectType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ObjectType {
    type Err = ObjectTypeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_bytes(s.as_bytes())
    }
}

/// Computes the git [`ObjectId`] for an object of type `kind` and `content`.
///
/// # Errors
///
/// Returns [`HashError`] if hashing `content` under SHA-1 detects a collision
/// attack.
pub fn hash_object(
    format: ObjectFormat,
    kind: ObjectType,
    content: &[u8],
) -> Result<ObjectId, HashError> {
    grft_hash::hash_object(format, kind.as_bytes(), content)
}

/// Displays arbitrary bytes lossily as UTF-8 in error messages.
struct Lossy<'a>(&'a [u8]);

impl fmt::Display for Lossy<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.0))
    }
}

#[cfg(test)]
mod tests {
    use grft_hash::{
        ObjectFormat,
        ObjectId,
    };

    use super::{
        ObjectType,
        ObjectTypeError,
        hash_object,
    };

    #[test]
    fn object_types_round_trip() {
        for (kind, text) in [
            (ObjectType::Blob, "blob"),
            (ObjectType::Tree, "tree"),
            (ObjectType::Commit, "commit"),
            (ObjectType::Tag, "tag"),
        ] {
            assert_eq!(kind.as_str(), text);
            assert_eq!(kind.as_bytes(), text.as_bytes());
            assert_eq!(kind.to_string(), text);
            assert_eq!(ObjectType::from_bytes(text.as_bytes()), Ok(kind));
            assert_eq!(text.parse::<ObjectType>(), Ok(kind));
        }
    }

    #[test]
    fn unknown_object_type_is_refused() {
        assert_eq!(
            ObjectType::from_bytes(b"BLOB"),
            Err(ObjectTypeError::Unknown(b"BLOB".to_vec()))
        );
        assert_eq!(
            ObjectType::from_bytes(b"bogus"),
            Err(ObjectTypeError::Unknown(b"bogus".to_vec()))
        );
        assert_eq!(
            ObjectTypeError::Unknown(b"\xff".to_vec()).to_string(),
            "invalid object type: \u{fffd}"
        );
    }

    #[test]
    fn hash_object_matches_git_in_both_formats() {
        // `printf 'hello\n' | git hash-object --stdin`
        assert_eq!(
            hash_object(ObjectFormat::Sha1, ObjectType::Blob, b"hello\n"),
            Ok(ObjectId::from_hex(
                ObjectFormat::Sha1,
                b"ce013625030ba8dba906f756967f9e9ca394464a"
            )
            .unwrap())
        );
        assert_eq!(
            hash_object(ObjectFormat::Sha256, ObjectType::Blob, b"hello\n"),
            Ok(ObjectId::from_hex(
                ObjectFormat::Sha256,
                b"2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4"
            )
            .unwrap())
        );
    }
}
