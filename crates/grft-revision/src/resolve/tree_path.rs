//! Tree path resolution for `<rev>:<path>` and `<rev>:./path` expressions.

use grft_hash::ObjectId;
use grft_object::{
    ObjectType,
    Tree,
};
use grft_odb::Odb;

use super::peel_to_tree_oid;
use crate::RevisionError;

pub(super) fn resolve_tree_path(
    odb: &Odb,
    start: ObjectId,
    cwd_prefix: Option<&[u8]>,
    path: &[u8],
) -> Result<(ObjectId, ObjectType), RevisionError> {
    let (mut tree_oid, _) = peel_to_tree_oid(odb, start)?;
    if path.is_empty() {
        return Ok((tree_oid, ObjectType::Tree));
    }

    let (components, require_tree) = normalize_tree_path(cwd_prefix, path)?;
    if components.is_empty() {
        return Ok((tree_oid, ObjectType::Tree));
    }

    for (idx, comp) in components.iter().enumerate() {
        let obj = odb.read_object(&tree_oid)?;
        if obj.kind != ObjectType::Tree {
            return Err(RevisionError::InvalidObjectType {
                oid: tree_oid,
                expected: "tree",
                actual: obj.kind,
            });
        }
        let tree = Tree::parse(odb.format(), &obj.data)?;
        let entry = tree
            .entries()
            .iter()
            .find(|entry| entry.name == comp.as_slice())
            .ok_or_else(|| RevisionError::PathNotFound(path.to_vec()))?;
        let kind = entry.mode.object_type();
        if idx + 1 == components.len() {
            if require_tree && kind != ObjectType::Tree {
                return Err(RevisionError::PathNotATree(path.to_vec()));
            }
            return Ok((entry.oid, kind));
        }
        if kind != ObjectType::Tree {
            return Err(RevisionError::PathNotFound(path.to_vec()));
        }
        tree_oid = entry.oid;
    }

    Ok((tree_oid, ObjectType::Tree))
}

fn normalize_tree_path(
    cwd_prefix: Option<&[u8]>,
    path: &[u8],
) -> Result<(Vec<Vec<u8>>, bool), RevisionError> {
    let require_tree = path.ends_with(b"/");
    if path.starts_with(b"./") || path.starts_with(b"../") {
        let mut stack: Vec<Vec<u8>> = Vec::new();
        if let Some(prefix) = cwd_prefix {
            for comp in prefix.split(|&b| b == b'/') {
                if !comp.is_empty() && comp != b"." {
                    stack.push(comp.to_vec());
                }
            }
        }
        let trimmed = path.strip_suffix(b"/").unwrap_or(path);
        for comp in trimmed.split(|&b| b == b'/') {
            match comp {
                b"" | b"." => {}
                b".." => {
                    if stack.pop().is_none() {
                        return Err(RevisionError::PathOutsideWorktree(path.to_vec()));
                    }
                }
                _ => stack.push(comp.to_vec()),
            }
        }
        return Ok((stack, require_tree));
    }

    if path.starts_with(b"/") {
        return Err(RevisionError::PathNotFound(path.to_vec()));
    }
    let trimmed = path.strip_suffix(b"/").unwrap_or(path);
    let mut components = Vec::new();
    for comp in trimmed.split(|&b| b == b'/') {
        if comp.is_empty() || comp == b"." || comp == b".." {
            return Err(RevisionError::PathNotFound(path.to_vec()));
        }
        components.push(comp.to_vec());
    }
    Ok((components, require_tree))
}
