//! Exact lowest common ancestors (merge bases) and reachability helpers
//! over the commit DAG.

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

type CommitCache = HashMap<ObjectId, (i64, Vec<ObjectId>)>;

/// Returns whether `ancestor` is an ancestor of `descendant` (including
/// `ancestor == descendant`) over the commit DAG.
///
/// Annotated tags are peeled to their target commits.
///
/// # Errors
///
/// Returns [`RevisionError`] if either object cannot be peeled to a commit, a
/// commit cannot be read or parsed, or an ODB error occurs.
pub fn is_ancestor(
    odb: &Odb,
    ancestor: ObjectId,
    descendant: ObjectId,
) -> Result<bool, RevisionError> {
    let ancestor = peel_to_commit_oid(odb, ancestor)?;
    let descendant = peel_to_commit_oid(odb, descendant)?;
    if ancestor == descendant {
        return Ok(true);
    }

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(descendant);
    queue.push_back(descendant);

    let mut cache: CommitCache = HashMap::new();
    while let Some(oid) = queue.pop_front() {
        let parents = commit_meta(odb, oid, &mut cache)?.1.clone();
        for p in parents {
            if p == ancestor {
                return Ok(true);
            }
            if visited.insert(p) {
                queue.push_back(p);
            }
        }
    }

    Ok(false)
}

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
    merge_bases_many(odb, &[a, b], false)
}

/// Computes all lowest common ancestors for `commits`.
///
/// When `octopus` is `false` (`git merge-base [--all] <c1> <c2> ...`), computes
/// the lowest common ancestors between `commits[0]` and the union of
/// `commits[1..]`. When `octopus` is `true` (`git merge-base --octopus`),
/// computes the lowest common ancestors shared by every commit in `commits`.
///
/// Annotated tags are peeled to their target commits. Results are sorted by
/// committer timestamp descending, then BFS discovery order from the primary
/// commit ascending (or from the last commit when `octopus` is `true`), then
/// OID ascending.
///
/// # Errors
///
/// Returns [`RevisionError`] if any commit cannot be peeled to a commit, a
/// commit cannot be read or parsed, or an ODB error occurs.
pub fn merge_bases_many(
    odb: &Odb,
    commits: &[ObjectId],
    octopus: bool,
) -> Result<Vec<ObjectId>, RevisionError> {
    let mut peeled = Vec::with_capacity(commits.len());
    for &oid in commits {
        peeled.push(peel_to_commit_oid(odb, oid)?);
    }

    let Some((&first, rest)) = peeled.split_first() else {
        return Ok(Vec::new());
    };
    if rest.is_empty() {
        return if octopus {
            Ok(vec![first])
        } else {
            Ok(Vec::new())
        };
    }

    let mut cache: CommitCache = HashMap::new();
    let (mut common, mut order_map) = collect_ancestors_ordered(odb, first, &mut cache)?;

    if octopus {
        for (idx, &other) in rest.iter().enumerate() {
            if idx + 1 == rest.len() {
                let (other_ancestors, last_order) =
                    collect_ancestors_ordered(odb, other, &mut cache)?;
                order_map = last_order;
                common.retain(|oid| other_ancestors.contains(oid));
            } else {
                let other_ancestors = collect_ancestors(odb, other, &mut cache)?;
                common.retain(|oid| other_ancestors.contains(oid));
            }
            if common.is_empty() {
                return Ok(Vec::new());
            }
        }
    } else {
        let mut ancestors_others = HashSet::new();
        for &other in rest {
            ancestors_others.extend(collect_ancestors(odb, other, &mut cache)?);
        }
        common.retain(|oid| ancestors_others.contains(oid));
    }

    lowest_common(odb, common, &order_map, &mut cache)
}

/// Filters `commits` to those not reachable from any other commit in `commits`
/// (`git merge-base --independent <commits...>`), preserving first-seen input
/// order and deduplicating repeated commits.
///
/// Annotated tags are peeled to their target commits.
///
/// # Errors
///
/// Returns [`RevisionError`] if any commit cannot be peeled to a commit, a
/// commit cannot be read or parsed, or an ODB error occurs.
pub fn independent_commits(
    odb: &Odb,
    commits: &[ObjectId],
) -> Result<Vec<ObjectId>, RevisionError> {
    let mut peeled = Vec::with_capacity(commits.len());
    for &oid in commits {
        peeled.push(peel_to_commit_oid(odb, oid)?);
    }
    if peeled.is_empty() {
        return Ok(Vec::new());
    }

    let mut cache: CommitCache = HashMap::new();
    let mut dominated = HashSet::new();
    for &oid in &peeled {
        let parents = commit_meta(odb, oid, &mut cache)?.1.clone();
        for p in parents {
            if dominated.insert(p) {
                let ancestors = collect_ancestors(odb, p, &mut cache)?;
                dominated.extend(ancestors);
            }
        }
    }

    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for oid in peeled {
        if !dominated.contains(&oid) && seen.insert(oid) {
            result.push(oid);
        }
    }
    Ok(result)
}

fn lowest_common(
    odb: &Odb,
    common: HashSet<ObjectId>,
    order_map: &HashMap<ObjectId, usize>,
    cache: &mut CommitCache,
) -> Result<Vec<ObjectId>, RevisionError> {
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
        let parents = commit_meta(odb, cur, cache)?.1.clone();
        for p in parents {
            if dominated.insert(p) {
                stack.push(p);
            }
        }
    }

    let mut bases: Vec<(i64, usize, ObjectId)> = common
        .into_iter()
        .filter(|oid| !dominated.contains(oid))
        .map(|oid| {
            let ts = cache.get(&oid).map_or(0, |(t, _)| *t);
            let seq = order_map.get(&oid).copied().unwrap_or(usize::MAX);
            (ts, seq, oid)
        })
        .collect();
    bases.sort_by(|(ts_a, seq_a, oid_a), (ts_b, seq_b, oid_b)| {
        ts_b.cmp(ts_a)
            .then_with(|| seq_a.cmp(seq_b))
            .then_with(|| oid_a.cmp(oid_b))
    });
    Ok(bases.into_iter().map(|(_, _, oid)| oid).collect())
}

fn collect_ancestors_ordered(
    odb: &Odb,
    start: ObjectId,
    cache: &mut CommitCache,
) -> Result<(HashSet<ObjectId>, HashMap<ObjectId, usize>), RevisionError> {
    let mut visited = HashSet::new();
    let mut order_map = HashMap::new();
    let mut queue = VecDeque::new();
    visited.insert(start);
    order_map.insert(start, 0);
    queue.push_back(start);
    let mut seq = 1usize;

    while let Some(oid) = queue.pop_front() {
        let parents = commit_meta(odb, oid, cache)?.1.clone();
        for p in parents {
            if visited.insert(p) {
                order_map.insert(p, seq);
                seq += 1;
                queue.push_back(p);
            }
        }
    }
    Ok((visited, order_map))
}

fn collect_ancestors(
    odb: &Odb,
    start: ObjectId,
    cache: &mut CommitCache,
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
    cache: &'a mut CommitCache,
) -> Result<&'a (i64, Vec<ObjectId>), RevisionError> {
    if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(oid) {
        if let Some(cg) = odb.commit_graph_entry(&oid) {
            entry.insert((cg.commit_time, cg.parents));
        } else {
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
    }
    Ok(cache.get(&oid).expect("inserted above"))
}
