use grft_hash::{
    ObjectFormat,
    ObjectId,
    ObjectIdError,
};

use crate::header::{
    HeaderError,
    ParsedHeaders,
    split_headers_and_message,
};
use crate::ident::{
    IdentError,
    Identity,
};
use crate::{
    Lossy,
    ObjectType,
    ObjectTypeError,
};

/// A parsed git annotated tag object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag<'a> {
    /// The tagged target object ID.
    pub object: ObjectId,
    /// The type of the tagged target object.
    pub object_type: ObjectType,
    /// The tag name bytes.
    pub name: &'a [u8],
    /// Optional tagger identity.
    pub tagger: Option<Identity<'a>>,
    /// Additional headers in header order, with multi-line continuation
    /// spaces stripped and lines joined by `\n`.
    pub extra_headers: Vec<(&'a [u8], Vec<u8>)>,
    /// The tag message bytes after the blank line (empty if no blank line).
    pub message: &'a [u8],
}

/// Why raw bytes do not parse as a git annotated tag.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TagError {
    /// A header line began with a continuation space without a preceding header.
    #[error("malformed tag: continuation line without header")]
    OrphanContinuation,
    /// A header line lacked a space separating its name and value.
    #[error("malformed tag: missing space separating header name and value")]
    MissingHeaderSeparator,
    /// A single-line tag header unexpectedly had continuation lines.
    #[error("malformed tag: unexpected continuation line in '{header}' header")]
    UnexpectedContinuation {
        /// The header name.
        header: &'static str,
    },
    /// A header appeared out of git's required order (`object`, `type`, `tag`,
    /// optional `tagger`, then optional extra headers).
    #[error("malformed tag: unexpected '{}' header at this position", Lossy(.0))]
    UnexpectedHeaderOrder(Vec<u8>),
    /// A header appeared more than once.
    #[error("malformed tag: duplicate '{header}' header")]
    DuplicateHeader {
        /// The duplicated header name.
        header: &'static str,
    },
    /// The `object` header was missing.
    #[error("malformed tag: missing 'object' header")]
    MissingObject,
    /// The `type` header was missing.
    #[error("malformed tag: missing 'type' header")]
    MissingType,
    /// The `tag` header was missing.
    #[error("malformed tag: missing 'tag' header")]
    MissingTag,
    /// The `tag` header had an empty tag name.
    #[error("malformed tag: empty tag name")]
    EmptyTagName,
    /// The `object` ID failed to parse.
    #[error("malformed tag 'object' ID: {0}")]
    InvalidOid(#[from] ObjectIdError),
    /// The `type` header did not name a valid object type.
    #[error("malformed tag 'type': {0}")]
    InvalidObjectType(#[from] ObjectTypeError),
    /// The `tagger` identity line failed to parse.
    #[error("malformed tag 'tagger' identity: {0}")]
    InvalidTagger(#[from] IdentError),
}

impl From<HeaderError> for TagError {
    fn from(err: HeaderError) -> Self {
        match err {
            HeaderError::OrphanContinuation => Self::OrphanContinuation,
            HeaderError::MissingSeparator => Self::MissingHeaderSeparator,
        }
    }
}

enum TagHeaderStage {
    Object,
    Type,
    Tag,
    TaggerOrExtra,
    Extra,
}

impl<'a> Tag<'a> {
    /// Parses a git annotated tag object from its raw object payload.
    ///
    /// Enforces git's header order: `object`, `type`, `tag`, optional
    /// `tagger`, then optional extra headers.
    ///
    /// # Errors
    ///
    /// Returns [`TagError`] if headers are syntactically malformed, appear out
    /// of order, any of `object`, `type`, or `tag` is missing, any known tag
    /// header is duplicated, the tag name is empty, or the object ID, object
    /// type, or tagger identity is invalid.
    pub fn parse(format: ObjectFormat, data: &'a [u8]) -> Result<Self, TagError> {
        let ParsedHeaders { headers, message } = split_headers_and_message(data)?;

        let mut stage = TagHeaderStage::Object;
        let mut object: Option<ObjectId> = None;
        let mut object_type: Option<ObjectType> = None;
        let mut tag_name: Option<&'a [u8]> = None;
        let mut tagger: Option<Identity<'a>> = None;
        let mut extra_headers = Vec::new();

        for (name, value) in headers {
            match (&stage, name) {
                (TagHeaderStage::Object, b"object") => {
                    let raw = value
                        .as_single()
                        .ok_or(TagError::UnexpectedContinuation { header: "object" })?;
                    object = Some(ObjectId::from_hex(format, raw)?);
                    stage = TagHeaderStage::Type;
                }
                (TagHeaderStage::Type, b"type") => {
                    let raw = value
                        .as_single()
                        .ok_or(TagError::UnexpectedContinuation { header: "type" })?;
                    object_type = Some(ObjectType::from_bytes(raw)?);
                    stage = TagHeaderStage::Tag;
                }
                (TagHeaderStage::Tag, b"tag") => {
                    let raw = value
                        .as_single()
                        .ok_or(TagError::UnexpectedContinuation { header: "tag" })?;
                    if raw.is_empty() {
                        return Err(TagError::EmptyTagName);
                    }
                    tag_name = Some(raw);
                    stage = TagHeaderStage::TaggerOrExtra;
                }
                (TagHeaderStage::TaggerOrExtra, b"tagger") => {
                    let raw = value
                        .as_single()
                        .ok_or(TagError::UnexpectedContinuation { header: "tagger" })?;
                    tagger = Some(Identity::parse(raw)?);
                    stage = TagHeaderStage::Extra;
                }
                (
                    TagHeaderStage::TaggerOrExtra
                    | TagHeaderStage::Extra
                    | TagHeaderStage::Type
                    | TagHeaderStage::Tag,
                    b"object",
                ) => {
                    return Err(TagError::DuplicateHeader { header: "object" });
                }
                (
                    TagHeaderStage::TaggerOrExtra | TagHeaderStage::Extra | TagHeaderStage::Tag,
                    b"type",
                ) => {
                    return Err(TagError::DuplicateHeader { header: "type" });
                }
                (TagHeaderStage::TaggerOrExtra | TagHeaderStage::Extra, b"tag") => {
                    return Err(TagError::DuplicateHeader { header: "tag" });
                }
                (TagHeaderStage::Extra, b"tagger") => {
                    if tagger.is_some() {
                        return Err(TagError::DuplicateHeader { header: "tagger" });
                    }
                    return Err(TagError::UnexpectedHeaderOrder(name.to_vec()));
                }
                (TagHeaderStage::TaggerOrExtra | TagHeaderStage::Extra, _) => {
                    extra_headers.push((name, value.into_vec()));
                    stage = TagHeaderStage::Extra;
                }
                _ => {
                    return Err(TagError::UnexpectedHeaderOrder(name.to_vec()));
                }
            }
        }

        match stage {
            TagHeaderStage::Object => Err(TagError::MissingObject),
            TagHeaderStage::Type => Err(TagError::MissingType),
            TagHeaderStage::Tag => Err(TagError::MissingTag),
            TagHeaderStage::TaggerOrExtra | TagHeaderStage::Extra => Ok(Self {
                object: object.ok_or(TagError::MissingObject)?,
                object_type: object_type.ok_or(TagError::MissingType)?,
                name: tag_name.ok_or(TagError::MissingTag)?,
                tagger,
                extra_headers,
                message,
            }),
        }
    }
}

#[cfg(test)]
mod tests;
