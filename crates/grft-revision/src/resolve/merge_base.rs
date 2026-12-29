//! Exact lowest common ancestors (merge bases) over the commit DAG.

use std::collections::{
    HashMap,
    HashSet,
    VecDeque,
};

use grft_hash::ObjectId;
use grft_object::{
    Commit,
    ObjectType,
};
use grft_odb::Odb;

use super::peel_to_commit_oid;
use crate::RevisionError;

/// Computes all lowest common ancestors (merge bases) of commits `a` and `b`
/// over the commit DAG, sorted by committer timestamp descending (then OID).
///
/// Annotated tags are peeled to their target commits. Returns an empty vector
/// if `a` and `b` share no common ancestor.
///
/// # Errors
///
/// Returns [`RevisionError`] if `a` or `b` cannot be peeled to a commit, a
/// commit cannot be read or parsed, or an ODB error occurs.
pub fn merge_bases(odb: &Odb, a: ObjectId, b: ObjectId) -> Result<Vec<ObjectId>, RevisionError> {
    let a = peel_to_commit_oid(odb, a)?;
    let b = peel_to_commit_oid(odb, b)?;
    if a == b {
        return Ok(vec![a]);
    }

    let mut cache: HashMap<ObjectId, (i64, Vec<ObjectId>)> = HashMap::new();
    let ancestors_a = collect_ancestors(odb, a, &mut cache)?;
    let ancestors_b = collect_ancestors(odb, b, &mut cache)?;

    let common: HashSet<ObjectId> = ancestors_a
        .into_iter()
        .filter(|oid| ancestors_b.contains(oid))
        .collect();
    if common.is_empty() {
        return Ok(Vec::new());
    }

    let mut dominated: HashSet<ObjectId> = HashSet::new();
    let mut stack: Vec<ObjectId> = Vec::new();
    for &c in &common {
        if let Some((_, parents)) = cache.get(&c) {
            for &p in parents {
                if dominated.insert(p) {
                    stack.push(p);
                }
            }
        }
    }
    while let Some(cur) = stack.pop() {
        let parents = commit_meta(odb, cur, &mut cache)?.1.clone();
        for p in parents {
            if dominated.insert(p) {
                stack.push(p);
            }
        }
    }

    let mut bases: Vec<(i64, ObjectId)> = common
        .into_iter()
        .filter(|oid| !dominated.contains(oid))
        .map(|oid| {
            let ts = cache.get(&oid).map_or(0, |(t, _)| *t);
            (ts, oid)
        })
        .collect();
    bases.sort_by(|(ts_a, oid_a), (ts_b, oid_b)| ts_b.cmp(ts_a).then_with(|| oid_a.cmp(oid_b)));
    Ok(bases.into_iter().map(|(_, oid)| oid).collect())
}

fn collect_ancestors(
    odb: &Odb,
    start: ObjectId,
    cache: &mut HashMap<ObjectId, (i64, Vec<ObjectId>)>,
) -> Result<HashSet<ObjectId>, RevisionError> {
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);

    while let Some(oid) = queue.pop_front() {
        let parents = commit_meta(odb, oid, cache)?.1.clone();
        for p in parents {
            if visited.insert(p) {
                queue.push_back(p);
            }
        }
    }
    Ok(visited)
}

fn commit_meta<'a>(
    odb: &Odb,
    oid: ObjectId,
    cache: &'a mut HashMap<ObjectId, (i64, Vec<ObjectId>)>,
) -> Result<&'a (i64, Vec<ObjectId>), RevisionError> {
    if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(oid) {
        let obj = odb.read_object(&oid)?;
        if obj.kind != ObjectType::Commit {
            return Err(RevisionError::InvalidObjectType {
                oid,
                expected: "commit",
                actual: obj.kind,
            });
        }
        let commit = Commit::parse(odb.format(), &obj.data)?;
        entry.insert((commit.committer.timestamp, commit.parents));
    }
    Ok(cache.get(&oid).expect("inserted above"))
}
