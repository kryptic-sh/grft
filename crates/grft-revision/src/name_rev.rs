//! Symbolic commit naming from refs and tags (`git name-rev`).

use std::cmp::Reverse;
use std::collections::{
    BinaryHeap,
    HashMap,
    HashSet,
};

use grft_config::wildmatch::{
    Flags as WildmatchFlags,
    wildmatch,
};
use grft_hash::ObjectId;
use grft_object::{
    Commit,
    ObjectType,
    Tag,
};
use grft_odb::Odb;
use grft_refs::{
    RefStore,
    RefTarget,
};

use crate::RevisionError;
use crate::resolve::peel_tags_to_non_tag;

/// Penalty added to traversal distance when following a merge parent (`^2+`),
/// matching git's `MERGE_TRAVERSAL_WEIGHT`.
const MERGE_TRAVERSAL_WEIGHT: u64 = 65_535;

/// Options controlling [`build_name_map`] and commit naming.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameRevOptions {
    /// Only consider refs under `refs/tags/`.
    pub tags_only: bool,
    /// Only consider refs matching at least one pattern.
    pub refs_patterns: Vec<Vec<u8>>,
    /// Exclude refs matching any pattern.
    pub exclude_patterns: Vec<Vec<u8>>,
    /// Strip the `tags/` prefix when `tags_only` is also enabled (used with
    /// `--name-only`).
    pub strip_tags_prefix: bool,
}

/// A named commit entry produced by [`build_name_map`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevName {
    /// Full commit object ID.
    pub oid: ObjectId,
    /// Symbolic name relative to the chosen ref (for example `main~2^2` or
    /// `tags/v1.0^0`).
    pub name: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
struct NameEntry {
    from_tag: bool,
    distance: u64,
    tip_date: i64,
    refname: Vec<u8>,
    base_name: Vec<u8>,
    deref: bool,
    prefix: Vec<u8>,
    generation: usize,
}

impl NameEntry {
    fn is_better_than(&self, other: &Self) -> bool {
        (!self.from_tag, self.distance, self.tip_date, &self.refname)
            < (
                !other.from_tag,
                other.distance,
                other.tip_date,
                &other.refname,
            )
    }

    fn format(&self, strip_tags_prefix: bool) -> Vec<u8> {
        let mut out = if strip_tags_prefix {
            self.base_name
                .strip_prefix(b"tags/")
                .unwrap_or(&self.base_name)
                .to_vec()
        } else {
            self.base_name.clone()
        };
        out.extend_from_slice(&self.prefix);
        if self.generation > 0 {
            out.extend_from_slice(format!("~{}", self.generation).as_bytes());
        } else if self.distance == 0 && self.deref {
            out.extend_from_slice(b"^0");
        }
        out
    }
}

#[derive(Clone, Eq, PartialEq)]
struct QueueNode {
    from_tag: bool,
    distance: u64,
    tip_date: i64,
    seq: usize,
    oid: ObjectId,
    entry: NameEntry,
}

impl Ord for QueueNode {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // BinaryHeap is a max-heap, so reverse ordering puts the best entry on top.
        (
            !other.from_tag,
            other.distance,
            other.tip_date,
            &other.entry.refname,
            Reverse(other.seq),
        )
            .cmp(&(
                !self.from_tag,
                self.distance,
                self.tip_date,
                &self.entry.refname,
                Reverse(self.seq),
            ))
    }
}

impl PartialOrd for QueueNode {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Builds a map from reachable commit OID (and annotated tag object OID) to
/// its best symbolic name bytes according to `opts`.
///
/// # Errors
///
/// Returns [`RevisionError`] if listing refs or reading/parsing objects fails.
pub fn build_name_map(
    odb: &Odb,
    refs: &RefStore,
    opts: &NameRevOptions,
) -> Result<HashMap<ObjectId, Vec<u8>>, RevisionError> {
    let (mut out, tag_objects) = build_name_map_parts(odb, refs, opts)?;
    for (tag_oid, name) in tag_objects {
        out.entry(tag_oid).or_insert(name);
    }
    Ok(out)
}

type NameMaps = (HashMap<ObjectId, Vec<u8>>, HashMap<ObjectId, Vec<u8>>);

fn build_name_map_parts(
    odb: &Odb,
    refs: &RefStore,
    opts: &NameRevOptions,
) -> Result<NameMaps, RevisionError> {
    let all_refs = refs.iter_refs()?;
    let mut best: HashMap<ObjectId, NameEntry> = HashMap::new();
    let mut tag_objects: HashMap<ObjectId, NameEntry> = HashMap::new();
    let mut heap: BinaryHeap<QueueNode> = BinaryHeap::new();
    let mut seq = 0usize;

    for reference in all_refs {
        if opts.tags_only && !reference.name.starts_with(b"refs/tags/") {
            continue;
        }
        let Some(base_name) = match_and_display_name(&reference.name, opts) else {
            continue;
        };

        let target_oid = match reference.target {
            RefTarget::Direct(oid) => oid,
            RefTarget::Symbolic(_) => {
                let Some(resolved) = refs.resolve(&reference.name)? else {
                    continue;
                };
                resolved.oid
            }
        };

        let (commit_oid, deref, tip_date) = if let Some(cg) = odb.commit_graph_entry(&target_oid) {
            (target_oid, false, cg.commit_time)
        } else {
            let Ok(obj) = odb.read_object(&target_oid) else {
                continue;
            };

            if obj.kind == ObjectType::Tag {
                let tag = Tag::parse(odb.format(), &obj.data)?;
                let (peeled, kind) = peel_tags_to_non_tag(odb, target_oid)?;
                if kind != ObjectType::Commit {
                    continue;
                }
                let date = match tag.tagger {
                    Some(t) => t.timestamp,
                    None => read_commit_parents_and_ts(odb, peeled)?.1,
                };
                (peeled, true, date)
            } else if obj.kind == ObjectType::Commit {
                let commit = Commit::parse(odb.format(), &obj.data)?;
                (target_oid, false, commit.committer.timestamp)
            } else {
                continue;
            }
        };

        let from_tag = reference.name.starts_with(b"refs/tags/");
        if deref {
            let tag_entry = NameEntry {
                from_tag,
                distance: 0,
                tip_date,
                refname: reference.name.clone(),
                base_name: base_name.clone(),
                deref: false,
                prefix: Vec::new(),
                generation: 0,
            };
            let replace_tag = match tag_objects.get(&target_oid) {
                None => true,
                Some(cur) => tag_entry.is_better_than(cur),
            };
            if replace_tag {
                tag_objects.insert(target_oid, tag_entry);
            }
        }
        let entry = NameEntry {
            from_tag,
            distance: 0,
            tip_date,
            refname: reference.name,
            base_name,
            deref,
            prefix: Vec::new(),
            generation: 0,
        };

        let replace = match best.get(&commit_oid) {
            None => true,
            Some(cur) => entry.is_better_than(cur),
        };
        if replace {
            best.insert(commit_oid, entry.clone());
            heap.push(QueueNode {
                from_tag,
                distance: 0,
                tip_date,
                seq,
                oid: commit_oid,
                entry,
            });
            seq += 1;
        }
    }

    let mut parent_cache: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    let mut expanded_best: HashSet<ObjectId> = HashSet::new();

    while let Some(node) = heap.pop() {
        if let Some(cur) = best.get(&node.oid)
            && cur != &node.entry
        {
            continue;
        }
        if !expanded_best.insert(node.oid) {
            continue;
        }

        let parents = match parent_cache.get(&node.oid) {
            Some(p) => p.clone(),
            None => {
                let (p, _) = read_commit_parents_and_ts(odb, node.oid)?;
                parent_cache.insert(node.oid, p.clone());
                p
            }
        };

        for (idx, &parent_oid) in parents.iter().enumerate() {
            let mut next_entry = node.entry.clone();
            if idx == 0 {
                next_entry.distance = next_entry.distance.saturating_add(1);
                next_entry.generation = next_entry.generation.saturating_add(1);
            } else {
                next_entry.distance = next_entry.distance.saturating_add(MERGE_TRAVERSAL_WEIGHT);
                if next_entry.generation > 0 {
                    next_entry
                        .prefix
                        .extend_from_slice(format!("~{}", next_entry.generation).as_bytes());
                    next_entry.generation = 0;
                }
                next_entry
                    .prefix
                    .extend_from_slice(format!("^{}", idx + 1).as_bytes());
            }

            let replace = match best.get(&parent_oid) {
                None => true,
                Some(cur) => next_entry.is_better_than(cur),
            };
            if replace {
                expanded_best.remove(&parent_oid);
                best.insert(parent_oid, next_entry.clone());
                heap.push(QueueNode {
                    from_tag: next_entry.from_tag,
                    distance: next_entry.distance,
                    tip_date: next_entry.tip_date,
                    seq,
                    oid: parent_oid,
                    entry: next_entry,
                });
                seq += 1;
            }
        }
    }

    let strip_tags = opts.strip_tags_prefix && opts.tags_only;
    let commit_map: HashMap<ObjectId, Vec<u8>> = best
        .into_iter()
        .map(|(oid, entry)| (oid, entry.format(strip_tags)))
        .collect();
    let tag_map: HashMap<ObjectId, Vec<u8>> = tag_objects
        .into_iter()
        .map(|(oid, entry)| (oid, entry.format(strip_tags)))
        .collect();
    Ok((commit_map, tag_map))
}

/// Lists all named commits reachable from the selected refs, sorted by OID.
/// Annotated tag object OIDs are excluded (only commits are returned).
///
/// # Errors
///
/// Returns [`RevisionError`] if listing refs or reading/parsing objects fails.
pub fn name_rev_all(
    odb: &Odb,
    refs: &RefStore,
    opts: &NameRevOptions,
) -> Result<Vec<RevName>, RevisionError> {
    let (commit_map, _) = build_name_map_parts(odb, refs, opts)?;
    let mut entries: Vec<RevName> = commit_map
        .into_iter()
        .map(|(oid, name)| RevName { oid, name })
        .collect();
    entries.sort_by_key(|a| a.oid);
    Ok(entries)
}

/// Returns all commit OIDs reachable from any ref under `refs/`, sorted by OID.
///
/// # Errors
///
/// Returns [`RevisionError`] if listing refs or reading/parsing objects fails.
pub fn all_reachable_commits(odb: &Odb, refs: &RefStore) -> Result<Vec<ObjectId>, RevisionError> {
    let all_refs = refs.iter_refs()?;
    let mut visited = HashSet::new();
    let mut stack = Vec::new();

    for reference in all_refs {
        let target_oid = match reference.target {
            RefTarget::Direct(oid) => oid,
            RefTarget::Symbolic(_) => {
                let Some(resolved) = refs.resolve(&reference.name)? else {
                    continue;
                };
                resolved.oid
            }
        };
        let Ok((peeled, kind)) = peel_tags_to_non_tag(odb, target_oid) else {
            continue;
        };
        if kind == ObjectType::Commit && visited.insert(peeled) {
            stack.push(peeled);
        }
    }

    while let Some(oid) = stack.pop() {
        let (parents, _) = read_commit_parents_and_ts(odb, oid)?;
        for parent in parents {
            if visited.insert(parent) {
                stack.push(parent);
            }
        }
    }

    let mut commits: Vec<ObjectId> = visited.into_iter().collect();
    commits.sort();
    Ok(commits)
}

fn match_and_display_name(refname: &[u8], opts: &NameRevOptions) -> Option<Vec<u8>> {
    if opts
        .exclude_patterns
        .iter()
        .any(|pat| ref_matches_pattern(refname, pat))
    {
        return None;
    }

    let mut matched_non_refs_prefix = false;
    if !opts.refs_patterns.is_empty() {
        let mut any_match = false;
        let mut has_refs_prefix_match = false;
        for pat in &opts.refs_patterns {
            if ref_matches_pattern(refname, pat) {
                any_match = true;
                if pat.starts_with(b"refs/") {
                    has_refs_prefix_match = true;
                }
            }
        }
        if !any_match {
            return None;
        }
        matched_non_refs_prefix = !has_refs_prefix_match;
    }

    let display = if let Some(short) = refname.strip_prefix(b"refs/heads/") {
        short.to_vec()
    } else if matched_non_refs_prefix {
        if let Some(short) = refname.strip_prefix(b"refs/tags/") {
            short.to_vec()
        } else if let Some(short) = refname.strip_prefix(b"refs/remotes/") {
            short.to_vec()
        } else {
            refname.strip_prefix(b"refs/").unwrap_or(refname).to_vec()
        }
    } else {
        refname.strip_prefix(b"refs/").unwrap_or(refname).to_vec()
    };

    Some(display)
}

fn ref_matches_pattern(refname: &[u8], pattern: &[u8]) -> bool {
    let flags = WildmatchFlags {
        pathname: false,
        ..WildmatchFlags::default()
    };
    if wildmatch(pattern, refname, flags) {
        return true;
    }
    if let Some(after_refs) = refname.strip_prefix(b"refs/")
        && wildmatch(pattern, after_refs, flags)
    {
        return true;
    }
    for prefix in [b"refs/heads/".as_slice(), b"refs/tags/", b"refs/remotes/"] {
        if let Some(short) = refname.strip_prefix(prefix)
            && wildmatch(pattern, short, flags)
        {
            return true;
        }
    }
    false
}

fn read_commit_parents_and_ts(
    odb: &Odb,
    oid: ObjectId,
) -> Result<(Vec<ObjectId>, i64), RevisionError> {
    if let Some(cg) = odb.commit_graph_entry(&oid) {
        return Ok((cg.parents, cg.commit_time));
    }
    let obj = odb.read_object(&oid)?;
    if obj.kind != ObjectType::Commit {
        return Err(RevisionError::InvalidObjectType {
            oid,
            expected: "commit",
            actual: obj.kind,
        });
    }
    let commit = Commit::parse(odb.format(), &obj.data)?;
    Ok((commit.parents, commit.committer.timestamp))
}

#[cfg(test)]
mod tests;
