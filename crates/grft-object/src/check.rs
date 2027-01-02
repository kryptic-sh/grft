//! The format checks git makes of a tree, commit or tag before it hashes
//! one for `hash-object` (a strict `fsck` of the one object), with its
//! messages. [`Tree::parse`](crate::Tree::parse) and the other parsers read
//! what is already stored, and take and refuse other things than these.

mod blobs;
mod commit;
mod names;
mod tree;

#[cfg(test)]
mod tests;

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

pub use self::blobs::{
    ATTRIBUTES_MAX_BYTES,
    DotFile,
    attributes_too_large,
    check_attributes,
    check_submodule,
    modules_unparsable,
};
use crate::ObjectType;

/// Why git would not take an object.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    /// The object is malformed: the `error: ` lines git prints, without
    /// that prefix.
    #[error("refusing to create malformed object")]
    Malformed(Vec<Vec<u8>>),
}

/// What a check leaves of an object git takes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// The `error: ` lines git prints all the same, without that prefix.
    pub said: Vec<Vec<u8>>,
    /// What a tree's `.gitmodules` entries name, in tree order: git looks
    /// at these blobs in the repository ([`check_submodule`]).
    pub modules: Vec<ObjectId>,
    /// The same for its `.gitattributes` entries ([`check_attributes`]).
    pub attributes: Vec<ObjectId>,
}

/// Checks the content `data` of an object of type `kind` as git does before
/// hashing it. `is_refname` says whether bytes are a valid ref name, which a
/// tag's name must make below `refs/tags/`. A blob is never refused.
///
/// # Errors
///
/// Returns [`CheckError`] for what git refuses.
pub fn check_object(
    format: ObjectFormat,
    kind: ObjectType,
    data: &[u8],
    is_refname: &dyn Fn(&[u8]) -> bool,
) -> Result<Checked, CheckError> {
    let one = |message: Vec<u8>| CheckError::Malformed(vec![message]);
    let mut checked = Checked::default();
    match kind {
        ObjectType::Blob => {}
        ObjectType::Tree => tree::check(format, data, &mut checked)?,
        ObjectType::Commit => commit::check_commit(format, data).map_err(one)?,
        ObjectType::Tag => {
            let said = commit::check_tag(format, data, is_refname).map_err(one)?;
            checked.said.extend(said);
        }
    }
    Ok(checked)
}

/// git's message for the check `id` failing.
fn fsck(id: &str, text: &str) -> Vec<u8> {
    format!("object fails fsck: {id}: {text}").into_bytes()
}
