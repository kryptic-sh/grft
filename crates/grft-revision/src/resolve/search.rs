//! Commit message search for `:/<text>` and `<rev>^{/<text>}`.

use std::cmp::Reverse;
use std::collections::{
    BinaryHeap,
    HashSet,
};

use grft_hash::ObjectId;
use grft_object::ObjectType;
use grft_odb::Odb;
use grft_refs::RefStore;

use super::{
    ResolvedRevision,
    peel_tags_to_non_tag,
};
use crate::RevisionError;
use crate::spec::SearchPattern;

pub(super) fn search_all_refs(
    odb: &Odb,
    refs: &RefStore,
    pattern: &SearchPattern,
) -> Result<ResolvedRevision, RevisionError> {
    // The shallow file is read with the first commit: with none to search,
    // not at all.
    let mut tips = Vec::new();
    if let Some(head) = refs.resolve(b"HEAD")?
        && let Ok((commit_oid, ObjectType::Commit)) = peel_tags_to_non_tag(odb, head.oid)
    {
        tips.push(commit_oid);
    }
    for r in refs.iter_refs()? {
        if let Some(resolved) = refs.resolve(&r.name)?
            && let Ok((commit_oid, ObjectType::Commit)) = peel_tags_to_non_tag(odb, resolved.oid)
        {
            tips.push(commit_oid);
        }
    }
    let oid = search_commits_from(odb, tips, pattern)?;
    Ok(ResolvedRevision {
        oid,
        refname: None,
        object_type: Some(ObjectType::Commit),
        ref_ambiguous: false,
    })
}

pub(super) fn search_commits_from(
    odb: &Odb,
    tips: impl IntoIterator<Item = ObjectId>,
    pattern: &SearchPattern,
) -> Result<ObjectId, RevisionError> {
    let mut visited: HashSet<ObjectId> = HashSet::new();
    let mut heap: BinaryHeap<(i64, Reverse<usize>, ObjectId)> = BinaryHeap::new();
    let mut commits: Vec<(Vec<u8>, Vec<ObjectId>)> = Vec::new();

    for tip in tips {
        if visited.insert(tip) {
            let (timestamp, message, parents) = read_commit_entry(odb, tip)?;
            let seq = commits.len();
            commits.push((message, parents));
            heap.push((timestamp, Reverse(seq), tip));
        }
    }

    while let Some((_, Reverse(seq), oid)) = heap.pop() {
        let (message, parents) = std::mem::take(&mut commits[seq]);
        if matches_search_pattern(&message, pattern) {
            return Ok(oid);
        }
        for parent in parents {
            if visited.insert(parent) {
                let (timestamp, p_message, p_parents) = read_commit_entry(odb, parent)?;
                let p_seq = commits.len();
                commits.push((p_message, p_parents));
                heap.push((timestamp, Reverse(p_seq), parent));
            }
        }
    }

    Err(RevisionError::NoMatchingCommit(pattern.text.clone()))
}

fn read_commit_entry(
    odb: &Odb,
    oid: ObjectId,
) -> Result<(i64, Vec<u8>, Vec<ObjectId>), RevisionError> {
    let obj = odb.read_object(&oid)?;
    if obj.kind != ObjectType::Commit {
        return Err(RevisionError::InvalidObjectType {
            oid,
            expected: "commit",
            actual: obj.kind,
        });
    }
    let commit = odb.parse_commit(&oid, &obj.data)?;
    Ok((
        commit.committer.timestamp,
        commit.message.to_vec(),
        commit.parents,
    ))
}

fn matches_search_pattern(message: &[u8], pattern: &SearchPattern) -> bool {
    let contains = if pattern.text.is_empty() {
        true
    } else {
        message
            .windows(pattern.text.len())
            .any(|window| window == pattern.text.as_slice())
    };
    if pattern.negated { !contains } else { contains }
}
