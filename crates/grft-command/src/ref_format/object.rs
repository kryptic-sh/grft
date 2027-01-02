//! Reading the object a ref names, and the one a tag points at, checked as
//! far as git checks an object before it shows a field of it.

use grft_core::hash::{
    ObjectFormat,
    ObjectId,
};
use grft_core::object::ObjectType;
use grft_core::odb::{
    Odb,
    OdbError,
};

use super::FieldError;

/// An object a field is taken from.
#[derive(Debug)]
pub(super) struct Object {
    pub oid: ObjectId,
    pub kind: ObjectType,
    pub size: u64,
    /// The content up to its first NUL, where git's field readers stop.
    /// Empty when only the type and size were read.
    pub content: Vec<u8>,
    pub header: Header,
}

/// The headers that name other objects.
#[derive(Debug)]
pub(super) enum Header {
    Commit {
        tree: ObjectId,
        parents: Vec<ObjectId>,
    },
    Tag {
        target: ObjectId,
        kind: ObjectType,
        name: Vec<u8>,
    },
    /// A blob, a tree, or an object whose content was not read.
    Other,
}

/// The type and size of `oid`, without its content.
fn read_header(odb: &Odb, oid: ObjectId) -> Result<Object, OdbError> {
    let header = odb.read_header(&oid)?;
    Ok(Object {
        oid,
        kind: header.kind,
        size: header.size,
        content: Vec::new(),
        header: Header::Other,
    })
}

/// `oid` for a field: its content only when `content` is set and it is a
/// commit or a tag, so that a large blob is never read for its type.
pub(super) fn load(odb: &Odb, oid: ObjectId, content: bool) -> Result<Object, OdbError> {
    let mut object = read_header(odb, oid)?;
    if content && matches!(object.kind, ObjectType::Commit | ObjectType::Tag) {
        object.content = odb.read_object(&oid)?.data;
    }
    Ok(object)
}

/// Why an object's headers are no good.
pub(super) enum Bogus {
    /// git's `error:` line for the headers, if it has one.
    Headers(Option<Vec<u8>>),
    /// The parents history gives a commit could not be learnt.
    History(OdbError),
}

/// Checks a commit's or tag's headers, then cuts the content at its NUL. A
/// commit gets the parents history gives it.
pub(super) fn check(odb: &Odb, mut object: Object) -> Result<Object, Bogus> {
    let oid = object.oid;
    let format = oid.format();
    object.header = match object.kind {
        ObjectType::Commit => commit_header(odb, &oid, &object.content)?,
        ObjectType::Tag => tag_header(format, &oid, &object.content)?,
        ObjectType::Tree | ObjectType::Blob => Header::Other,
    };
    if let Some(nul) = object.content.iter().position(|&b| b == 0) {
        object.content.truncate(nul);
    }
    Ok(object)
}

/// `<name> <hex>\n` at the start of `data`: the ID and what follows.
fn oid_line<'a>(format: ObjectFormat, data: &'a [u8], name: &[u8]) -> Option<(ObjectId, &'a [u8])> {
    let rest = data.strip_prefix(name)?.strip_prefix(b" ")?;
    let (hex, rest) = rest.split_at_checked(format.hex_len())?;
    let oid = ObjectId::from_hex(format, hex).ok()?;
    Some((oid, rest.strip_prefix(b"\n")?))
}

fn commit_header(odb: &Odb, oid: &ObjectId, data: &[u8]) -> Result<Header, Bogus> {
    let format = odb.format();
    let complain = |what: &str| Bogus::Headers(Some(format!("{what} {oid}").into_bytes()));
    // The tree line must be there at its length, with something after it,
    // before its ID is looked at.
    let line_len = b"tree \n".len() + format.hex_len();
    let framed = data.len() > line_len
        && data.starts_with(b"tree ")
        && data.get(line_len - 1) == Some(&b'\n');
    if !framed {
        return Err(complain("bogus commit object"));
    }
    let (tree, mut rest) =
        oid_line(format, data, b"tree").ok_or_else(|| complain("bad tree pointer in commit"))?;
    let mut parents = Vec::new();
    // git stops looking once too little is left for a parent line.
    let parent_len = b"parent \n".len() + format.hex_len();
    while rest.len() >= parent_len && rest.starts_with(b"parent ") {
        let (parent, after) = oid_line(format, rest, b"parent")
            .filter(|(_, after)| !after.is_empty())
            .ok_or_else(|| complain("bad parents in commit"))?;
        parents.push(parent);
        rest = after;
    }
    let parents = odb.history_parents(oid, parents).map_err(Bogus::History)?;
    Ok(Header::Commit { tree, parents })
}

/// The bytes a tag has at least, beside the ID it names.
const TAG_MIN_EXTRA_BYTES: usize = 24;

/// The length from which a tag's `type` value is not even reported as unknown.
const TAG_TYPE_LINE_END: usize = 20;

/// The value of the `<name> ` line at the start of `data`, and what follows.
fn text_line<'a>(data: &'a [u8], name: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let rest = data.strip_prefix(name)?.strip_prefix(b" ")?;
    let end = rest.iter().position(|&b| b == b'\n')?;
    Some((&rest[..end], &rest[end + 1..]))
}

fn tag_header(format: ObjectFormat, oid: &ObjectId, data: &[u8]) -> Result<Header, Bogus> {
    if data.len() < format.hex_len() + TAG_MIN_EXTRA_BYTES {
        return Err(Bogus::Headers(None));
    }
    let (target, rest) = oid_line(format, data, b"object").ok_or(Bogus::Headers(None))?;
    let (kind, rest) = text_line(rest, b"type").ok_or(Bogus::Headers(None))?;
    if kind.len() >= TAG_TYPE_LINE_END {
        return Err(Bogus::Headers(None));
    }
    let kind = kind.split(|&b| b == 0).next().unwrap_or_default();
    let Ok(kind) = ObjectType::from_bytes(kind) else {
        let message = [
            b"unknown tag type '",
            kind,
            b"' in ",
            oid.to_string().as_bytes(),
        ]
        .concat();
        return Err(Bogus::Headers(Some(message)));
    };
    let (name, _) = text_line(rest, b"tag").ok_or(Bogus::Headers(None))?;
    let name = name.split(|&b| b == 0).next().unwrap_or_default();
    Ok(Header::Tag {
        target,
        kind,
        name: name.to_vec(),
    })
}

/// git's failure for the object `oid` of the ref `refname`.
pub(super) fn parse_failure(oid: &ObjectId, refname: &[u8], bogus: Bogus) -> FieldError {
    let error = match bogus {
        Bogus::Headers(error) => error,
        Bogus::History(err) => return FieldError::fatal(err.to_string().into_bytes()),
    };
    let hex = oid.to_string();
    FieldError {
        error,
        fatal: [
            b"parse_object_buffer failed on ",
            hex.as_bytes(),
            b" for ",
            refname,
        ]
        .concat(),
    }
}

/// git's failure for a ref whose object, or the one its packed `^` line
/// names, is not there.
pub(super) fn missing(oid: &ObjectId, refname: &[u8]) -> FieldError {
    let hex = oid.to_string();
    FieldError::fatal([b"missing object ", hex.as_bytes(), b" for ", refname].concat())
}

/// The object `packed-refs` records the ref's tag as peeling to, which git
/// takes without following the tag.
pub(super) fn packed_peeled(
    odb: &Odb,
    oid: ObjectId,
    content: bool,
    refname: &[u8],
) -> Result<Object, FieldError> {
    let object = match load(odb, oid, content) {
        Ok(object) => object,
        Err(OdbError::NotFound(_)) => return Err(missing(&oid, refname)),
        Err(err) => return Err(FieldError::fatal(err.to_string().into_bytes())),
    };
    if !content {
        return Ok(object);
    }
    check(odb, object).map_err(|bogus| parse_failure(&oid, refname, bogus))
}

/// The first object past the tag `tag` and the tags it points at, with its
/// content when `content` is set.
pub(super) fn peel(
    odb: &Odb,
    tag: &Object,
    content: bool,
    refname: &[u8],
) -> Result<Object, FieldError> {
    let bad_tag = |error| FieldError {
        error,
        fatal: b"bad tag".to_vec(),
    };
    let Header::Tag {
        mut target,
        kind: mut declared,
        ..
    } = tag.header
    else {
        return Err(bad_tag(None));
    };
    // No cycle to guard against: an object's name is the hash of what names
    // the next one, and the store checks it.
    loop {
        let object = match load(odb, target, content || declared == ObjectType::Tag) {
            Ok(object) => object,
            Err(OdbError::NotFound(_)) => return Err(bad_tag(None)),
            Err(err) => return Err(FieldError::fatal(err.to_string().into_bytes())),
        };
        if object.kind != declared {
            let message = format!(
                "object {target} is a {}, not a {}",
                declared.as_str(),
                object.kind.as_str()
            );
            return Err(bad_tag(Some(message.into_bytes())));
        }
        if object.kind != ObjectType::Tag {
            if !content {
                return Ok(object);
            }
            let oid = object.oid;
            return check(odb, object).map_err(|bogus| parse_failure(&oid, refname, bogus));
        }
        let object = check(odb, object).map_err(|bogus| match bogus {
            Bogus::Headers(error) => bad_tag(error),
            Bogus::History(err) => FieldError::fatal(err.to_string().into_bytes()),
        })?;
        let Header::Tag {
            target: next, kind, ..
        } = object.header
        else {
            return Err(bad_tag(None));
        };
        target = next;
        declared = kind;
    }
}
