use grft_hash::{
    ObjectFormat,
    ObjectId,
    ObjectIdError,
};

use crate::Lossy;
use crate::header::{
    HeaderError,
    HeaderValue,
    ParsedHeaders,
    split_headers_and_message,
};
use crate::ident::{
    IdentError,
    Identity,
};

/// A parsed git commit object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit<'a> {
    /// The root tree object ID.
    pub tree: ObjectId,
    /// Zero or more parent commit object IDs, in header order.
    pub parents: Vec<ObjectId>,
    /// The commit author identity.
    pub author: Identity<'a>,
    /// The committer identity.
    pub committer: Identity<'a>,
    /// Optional `encoding` header value.
    pub encoding: Option<&'a [u8]>,
    /// Additional headers (such as `gpgsig` or `mergetag`) in header order,
    /// with multi-line continuation spaces stripped and lines joined by `\n`.
    pub extra_headers: Vec<(&'a [u8], Vec<u8>)>,
    /// The commit message bytes after the blank line (empty if no blank line).
    pub message: &'a [u8],
}

/// Why raw bytes do not parse as a git commit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommitError {
    /// A header line began with a continuation space without a preceding header.
    #[error("malformed commit: continuation line without header")]
    OrphanContinuation,
    /// A header line lacked a space separating its name and value.
    #[error("malformed commit: missing space separating header name and value")]
    MissingHeaderSeparator,
    /// A single-line commit header unexpectedly had continuation lines.
    #[error("malformed commit: unexpected continuation line in '{header}' header")]
    UnexpectedContinuation {
        /// The header name.
        header: &'static str,
    },
    /// A header appeared out of git's required order (`tree`, `parent`*,
    /// `author`, `committer`, then optional extra headers).
    #[error("malformed commit: unexpected '{}' header at this position", Lossy(.0))]
    UnexpectedHeaderOrder(Vec<u8>),
    /// A required header appeared more than once (or `encoding` appeared twice).
    #[error("malformed commit: duplicate '{header}' header")]
    DuplicateHeader {
        /// The duplicated header name.
        header: &'static str,
    },
    /// The `tree` header was missing.
    #[error("malformed commit: missing 'tree' header")]
    MissingTree,
    /// The `author` header was missing.
    #[error("malformed commit: missing 'author' header")]
    MissingAuthor,
    /// The `committer` header was missing.
    #[error("malformed commit: missing 'committer' header")]
    MissingCommitter,
    /// A `tree` or `parent` object ID failed to parse.
    #[error("malformed commit '{header}' object ID: {source}")]
    InvalidOid {
        /// The header name (`tree` or `parent`).
        header: &'static str,
        /// The underlying object ID parse error.
        #[source]
        source: ObjectIdError,
    },
    /// An `author` or `committer` identity line failed to parse.
    #[error("malformed commit '{header}' identity: {source}")]
    InvalidIdentity {
        /// The header name (`author` or `committer`).
        header: &'static str,
        /// The underlying identity parse error.
        #[source]
        source: IdentError,
    },
}

impl From<HeaderError> for CommitError {
    fn from(err: HeaderError) -> Self {
        match err {
            HeaderError::OrphanContinuation => Self::OrphanContinuation,
            HeaderError::MissingSeparator => Self::MissingHeaderSeparator,
        }
    }
}

enum CommitHeaderStage {
    Tree,
    ParentOrAuthor,
    Committer,
    Extra,
}

impl<'a> Commit<'a> {
    /// Parses a git commit object from its raw object payload.
    ///
    /// Enforces git's header order: `tree`, zero or more `parent`s, `author`,
    /// `committer`, then optional extra headers (including `encoding`).
    ///
    /// # Errors
    ///
    /// Returns [`CommitError`] if headers are syntactically malformed, appear
    /// out of order, any of `tree`, `author`, or `committer` is missing or
    /// duplicated, `encoding` is duplicated, or an object ID or identity line
    /// is invalid.
    pub fn parse(format: ObjectFormat, data: &'a [u8]) -> Result<Self, CommitError> {
        let ParsedHeaders { headers, message } = split_headers_and_message(data)?;

        let mut stage = CommitHeaderStage::Tree;
        let mut tree: Option<ObjectId> = None;
        let mut parents = Vec::new();
        let mut author: Option<Identity<'a>> = None;
        let mut committer: Option<Identity<'a>> = None;
        let mut encoding: Option<&'a [u8]> = None;
        let mut extra_headers = Vec::new();

        for (name, value) in headers {
            match (&stage, name) {
                (CommitHeaderStage::Tree, b"tree") => {
                    tree = Some(parse_commit_oid(format, "tree", &value)?);
                    stage = CommitHeaderStage::ParentOrAuthor;
                }
                (CommitHeaderStage::ParentOrAuthor, b"parent") => {
                    parents.push(parse_commit_oid(format, "parent", &value)?);
                }
                (CommitHeaderStage::ParentOrAuthor, b"author") => {
                    author = Some(parse_commit_ident("author", &value)?);
                    stage = CommitHeaderStage::Committer;
                }
                (CommitHeaderStage::Committer, b"committer") => {
                    committer = Some(parse_commit_ident("committer", &value)?);
                    stage = CommitHeaderStage::Extra;
                }
                (CommitHeaderStage::Extra, b"encoding") => {
                    if encoding.is_some() {
                        return Err(CommitError::DuplicateHeader { header: "encoding" });
                    }
                    let raw = value
                        .as_single()
                        .ok_or(CommitError::UnexpectedContinuation { header: "encoding" })?;
                    encoding = Some(raw);
                }
                (
                    CommitHeaderStage::Extra
                    | CommitHeaderStage::ParentOrAuthor
                    | CommitHeaderStage::Committer,
                    b"tree",
                ) => {
                    return Err(CommitError::DuplicateHeader { header: "tree" });
                }
                (CommitHeaderStage::Extra | CommitHeaderStage::Committer, b"author") => {
                    return Err(CommitError::DuplicateHeader { header: "author" });
                }
                (CommitHeaderStage::Extra, b"committer") => {
                    return Err(CommitError::DuplicateHeader {
                        header: "committer",
                    });
                }
                (CommitHeaderStage::Extra, b"parent") => {
                    return Err(CommitError::UnexpectedHeaderOrder(name.to_vec()));
                }
                (CommitHeaderStage::Extra, _) => {
                    extra_headers.push((name, value.into_vec()));
                }
                _ => {
                    return Err(CommitError::UnexpectedHeaderOrder(name.to_vec()));
                }
            }
        }

        match stage {
            CommitHeaderStage::Tree => Err(CommitError::MissingTree),
            CommitHeaderStage::ParentOrAuthor => Err(CommitError::MissingAuthor),
            CommitHeaderStage::Committer => Err(CommitError::MissingCommitter),
            CommitHeaderStage::Extra => Ok(Self {
                tree: tree.ok_or(CommitError::MissingTree)?,
                parents,
                author: author.ok_or(CommitError::MissingAuthor)?,
                committer: committer.ok_or(CommitError::MissingCommitter)?,
                encoding,
                extra_headers,
                message,
            }),
        }
    }
}

fn parse_commit_oid(
    format: ObjectFormat,
    header: &'static str,
    value: &HeaderValue<'_>,
) -> Result<ObjectId, CommitError> {
    let raw = value
        .as_single()
        .ok_or(CommitError::UnexpectedContinuation { header })?;
    ObjectId::from_hex(format, raw).map_err(|source| CommitError::InvalidOid { header, source })
}

fn parse_commit_ident<'a>(
    header: &'static str,
    value: &HeaderValue<'a>,
) -> Result<Identity<'a>, CommitError> {
    let raw = value
        .as_single()
        .ok_or(CommitError::UnexpectedContinuation { header })?;
    Identity::parse(raw).map_err(|source| CommitError::InvalidIdentity { header, source })
}

#[cfg(test)]
mod tests;
