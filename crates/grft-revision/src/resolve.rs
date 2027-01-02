//! Revision, reflog, tree-path, message-search, range, and merge-base
//! resolution against an [`Odb`] and [`RefStore`].

mod merge_base;
mod reflog;
mod search;
mod tree_path;

use std::collections::HashSet;

use grft_hash::{
    ObjectId,
    ShortId,
};
use grft_object::{
    Commit,
    ObjectType,
    Tag,
};
use grft_odb::{
    Odb,
    PrefixMatch,
};
use grft_refs::{
    RefStore,
    is_valid_refname,
};
pub use merge_base::{
    independent_commits,
    is_ancestor,
    merge_bases,
    merge_bases_many,
};
use reflog::resolve_reflog_suffix;
use search::{
    search_all_refs,
    search_commits_from,
};
use tree_path::resolve_tree_path;

use crate::RevisionError;
use crate::commit::commit_links;
use crate::spec::{
    PeelKind,
    RangeSpec,
    ReflogSelector,
    RevBase,
    RevSpec,
    RevSuffix,
    find_range_operator,
    parse_range_spec,
    parse_rev_spec,
};

/// Maximum depth of nested annotated tags allowed during peeling.
const MAX_TAG_DEPTH: usize = 64;

/// Result of resolving a single git revision expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRevision {
    /// The resolved object ID.
    pub oid: ObjectId,
    /// Full reference name if resolved directly from a reference (or reflog),
    /// or `None` if resolved from an object ID, path, parent, or search.
    pub refname: Option<Vec<u8>>,
    /// The object type when known or inspected during resolution.
    pub object_type: Option<ObjectType>,
    /// Whether the reference name matched more than one DWIM rule.
    pub ref_ambiguous: bool,
}

/// One endpoint produced by resolving a revision range specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeEntry {
    /// The resolved object ID.
    pub oid: ObjectId,
    /// Whether this endpoint is excluded (`^<oid>`).
    pub excluded: bool,
    /// The original input revision/range specification bytes.
    pub original_spec: Vec<u8>,
    /// What git calls the endpoint (`%S`): the revision as written, `HEAD`
    /// for an omitted side, and the object ID for a merge base.
    pub name: Vec<u8>,
    /// Whether this is the left side of `a...b`.
    pub symmetric_left: bool,
}

/// Resolves a single revision expression (`gitrevisions`) against `odb` and
/// `refs`.
///
/// # Errors
///
/// Returns [`RevisionError`] if `spec` is syntactically invalid, names a
/// missing or ambiguous object/ref, fails a type peel, path walk, or message
/// search, or hits a tag/commit cycle.
pub fn resolve_single(
    odb: &Odb,
    refs: &RefStore,
    spec: &[u8],
) -> Result<ResolvedRevision, RevisionError> {
    resolve_single_with_cwd(odb, refs, None, spec)
}

/// Resolves a single revision expression against `odb` and `refs`, using
/// `cwd_prefix` (relative to the repository root, using `/`) to resolve
/// `<rev>:./path` and `<rev>:../path` specs.
///
/// # Errors
///
/// Returns [`RevisionError`] on invalid syntax, missing/ambiguous objects or
/// refs, escaping above the repository root with `../`, or ODB/ref failures.
pub fn resolve_single_with_cwd(
    odb: &Odb,
    refs: &RefStore,
    cwd_prefix: Option<&[u8]>,
    spec: &[u8],
) -> Result<ResolvedRevision, RevisionError> {
    let parsed = parse_rev_spec(spec)?;
    resolve_rev_spec(odb, refs, cwd_prefix, &parsed, spec)
}

/// Resolves a revision or range expression (`gitrevisions`) against `odb` and
/// `refs`.
///
/// # Errors
///
/// Returns [`RevisionError`] if `spec` is syntactically invalid, any endpoint
/// fails to resolve, or computing merge bases / parents encounters an error.
pub fn resolve_range(
    odb: &Odb,
    refs: &RefStore,
    spec: &[u8],
) -> Result<Vec<RangeEntry>, RevisionError> {
    resolve_range_with_cwd(odb, refs, None, spec)
}

/// Resolves a revision or range expression against `odb` and `refs`, using
/// `cwd_prefix` for `<rev>:./path` and `<rev>:../path` specs.
///
/// # Errors
///
/// Returns [`RevisionError`] on invalid syntax, endpoint resolution failures,
/// or ODB/ref errors.
pub fn resolve_range_with_cwd(
    odb: &Odb,
    refs: &RefStore,
    cwd_prefix: Option<&[u8]>,
    spec: &[u8],
) -> Result<Vec<RangeEntry>, RevisionError> {
    let parsed = parse_range_spec(spec)?;
    let original_spec = spec.to_vec();
    let sides = |dots: usize| {
        let at = find_range_operator(spec)?.map_or(spec.len(), |(_, at)| at);
        let side = |bytes: &[u8]| {
            if bytes.is_empty() {
                b"HEAD".to_vec()
            } else {
                bytes.to_vec()
            }
        };
        let right = spec.get(at + dots..).unwrap_or_default();
        Ok::<_, RevisionError>((side(&spec[..at]), side(right)))
    };
    // The revision before a `^@`, `^!` or `^-<n>`.
    let before_suffix = || {
        let at = spec.iter().rposition(|&b| b == b'^').unwrap_or(spec.len());
        spec[..at].to_vec()
    };
    match parsed {
        RangeSpec::Single(rev) => {
            let res = resolve_rev_spec(odb, refs, cwd_prefix, &rev, spec)?;
            Ok(vec![RangeEntry {
                oid: res.oid,
                excluded: false,
                original_spec,
                name: spec.to_vec(),
                symmetric_left: false,
            }])
        }
        RangeSpec::Exclude(rev) => {
            let res = resolve_rev_spec(odb, refs, cwd_prefix, &rev, spec)?;
            Ok(vec![RangeEntry {
                oid: res.oid,
                excluded: true,
                original_spec,
                name: spec.strip_prefix(b"^").unwrap_or(spec).to_vec(),
                symmetric_left: false,
            }])
        }
        RangeSpec::TwoDot { left, right } => {
            let l_oid = resolve_endpoint(odb, refs, cwd_prefix, left.as_ref(), spec)?;
            let r_oid = resolve_endpoint(odb, refs, cwd_prefix, right.as_ref(), spec)?;
            let (left_name, right_name) = sides(2)?;
            Ok(vec![
                RangeEntry {
                    oid: r_oid,
                    excluded: false,
                    original_spec: original_spec.clone(),
                    name: right_name,
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: l_oid,
                    excluded: true,
                    original_spec,
                    name: left_name,
                    symmetric_left: false,
                },
            ])
        }
        RangeSpec::ThreeDot { left, right } => {
            let l_oid = resolve_endpoint(odb, refs, cwd_prefix, left.as_ref(), spec)?;
            let r_oid = resolve_endpoint(odb, refs, cwd_prefix, right.as_ref(), spec)?;
            let bases = merge_bases(odb, l_oid, r_oid)?;
            let mut entries = Vec::with_capacity(2 + bases.len());
            let (left_name, right_name) = sides(3)?;
            entries.push(RangeEntry {
                oid: r_oid,
                excluded: false,
                original_spec: original_spec.clone(),
                name: right_name,
                symmetric_left: false,
            });
            entries.push(RangeEntry {
                oid: l_oid,
                excluded: false,
                original_spec: original_spec.clone(),
                name: left_name,
                symmetric_left: true,
            });
            for base in bases {
                entries.push(RangeEntry {
                    oid: base,
                    excluded: true,
                    original_spec: original_spec.clone(),
                    name: base.to_string().into_bytes(),
                    symmetric_left: false,
                });
            }
            Ok(entries)
        }
        RangeSpec::AllParents(rev) => {
            let res = resolve_rev_spec(odb, refs, cwd_prefix, &rev, spec)?;
            let (_, parents) = read_peeled_commit_parents(odb, res.oid)?;
            Ok(parents
                .into_iter()
                .map(|parent_oid| RangeEntry {
                    oid: parent_oid,
                    excluded: false,
                    original_spec: original_spec.clone(),
                    name: before_suffix(),
                    symmetric_left: false,
                })
                .collect())
        }
        RangeSpec::ExcludeParents(rev) => {
            let res = resolve_rev_spec(odb, refs, cwd_prefix, &rev, spec)?;
            let (_, parents) = read_peeled_commit_parents(odb, res.oid)?;
            let mut entries = Vec::with_capacity(1 + parents.len());
            entries.push(RangeEntry {
                oid: res.oid,
                excluded: false,
                original_spec: original_spec.clone(),
                name: before_suffix(),
                symmetric_left: false,
            });
            for parent_oid in parents {
                entries.push(RangeEntry {
                    oid: parent_oid,
                    excluded: true,
                    original_spec: original_spec.clone(),
                    name: before_suffix(),
                    symmetric_left: false,
                });
            }
            Ok(entries)
        }
        RangeSpec::ExcludeNthParent { rev, parent } => {
            let res = resolve_rev_spec(odb, refs, cwd_prefix, &rev, spec)?;
            let (commit_oid, parents) = read_peeled_commit_parents(odb, res.oid)?;
            let parent_oid = parent
                .checked_sub(1)
                .and_then(|idx| parents.get(idx))
                .copied()
                .ok_or(RevisionError::MissingParent {
                    oid: commit_oid,
                    parent,
                })?;
            Ok(vec![
                RangeEntry {
                    oid: res.oid,
                    excluded: false,
                    original_spec: original_spec.clone(),
                    name: before_suffix(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: parent_oid,
                    excluded: true,
                    original_spec,
                    name: before_suffix(),
                    symmetric_left: false,
                },
            ])
        }
    }
}

fn resolve_endpoint(
    odb: &Odb,
    refs: &RefStore,
    cwd_prefix: Option<&[u8]>,
    spec: Option<&RevSpec>,
    raw_spec: &[u8],
) -> Result<ObjectId, RevisionError> {
    match spec {
        Some(rev) => Ok(resolve_rev_spec(odb, refs, cwd_prefix, rev, raw_spec)?.oid),
        None => Ok(resolve_head(refs)?.oid),
    }
}

fn resolve_rev_spec(
    odb: &Odb,
    refs: &RefStore,
    cwd_prefix: Option<&[u8]>,
    parsed: &RevSpec,
    raw_spec: &[u8],
) -> Result<ResolvedRevision, RevisionError> {
    match parsed {
        RevSpec::SearchAllRefs(pattern) => search_all_refs(odb, refs, pattern),
        RevSpec::IndexPath { .. } => Err(RevisionError::Unsupported {
            feature: "index revision syntax",
        }),
        RevSpec::Chain { base, suffixes } => {
            resolve_chain(odb, refs, cwd_prefix, base, suffixes, raw_spec)
        }
    }
}

fn resolve_chain(
    odb: &Odb,
    refs: &RefStore,
    cwd_prefix: Option<&[u8]>,
    base: &RevBase,
    suffixes: &[RevSuffix],
    raw_spec: &[u8],
) -> Result<ResolvedRevision, RevisionError> {
    let mut current: Option<ResolvedRevision> = None;
    let mut reflog_target: Option<Vec<u8>> = None;

    match base {
        RevBase::At => {
            reflog_target = Some(b"HEAD".to_vec());
            current = Some(resolve_head(refs)?);
        }
        RevBase::Name(name) => {
            let (res, log_ref) = resolve_base_name(odb, refs, name)?;
            reflog_target = log_ref;
            current = Some(res);
        }
        RevBase::Empty => {}
    }

    for suffix in suffixes {
        match suffix {
            RevSuffix::Reflog(selector) => {
                let resolved = resolve_reflog_suffix(
                    odb,
                    refs,
                    base,
                    current.is_none(),
                    reflog_target.as_deref(),
                    selector,
                    raw_spec,
                )?;
                reflog_target = match selector {
                    ReflogSelector::PrevBranch(_) => resolved.refname.clone(),
                    _ => None,
                };
                current = Some(resolved);
            }
            RevSuffix::Parent(n) => {
                let cur = take_current(&mut current, raw_spec, "missing base revision before '^'")?;
                reflog_target = None;
                let (commit_oid, parents) = read_peeled_commit_parents(odb, cur.oid)?;
                let next_oid = match n {
                    Some(0) => commit_oid,
                    _ => {
                        let idx = n.unwrap_or(1);
                        parents
                            .get(idx - 1)
                            .copied()
                            .ok_or(RevisionError::MissingParent {
                                oid: commit_oid,
                                parent: idx,
                            })?
                    }
                };
                current = Some(ResolvedRevision {
                    oid: next_oid,
                    refname: None,
                    object_type: Some(ObjectType::Commit),
                    ref_ambiguous: false,
                });
            }
            RevSuffix::Ancestor(n) => {
                let cur = take_current(&mut current, raw_spec, "missing base revision before '~'")?;
                reflog_target = None;
                let mut oid = peel_to_commit_oid(odb, cur.oid)?;
                let steps = n.unwrap_or(1);
                let mut seen = HashSet::new();
                for _ in 0..steps {
                    if !seen.insert(oid) {
                        return Err(RevisionError::CommitCycle(oid));
                    }
                    let first_parent = commit_links(odb, oid)?.parents.first().copied();
                    oid = first_parent.ok_or(RevisionError::MissingParent { oid, parent: 1 })?;
                }
                current = Some(ResolvedRevision {
                    oid,
                    refname: None,
                    object_type: Some(ObjectType::Commit),
                    ref_ambiguous: false,
                });
            }
            RevSuffix::Peel(kind) => {
                let cur = take_current(
                    &mut current,
                    raw_spec,
                    "missing base revision before '^{...}'",
                )?;
                reflog_target = None;
                let (oid, object_type) = peel_with_kind(odb, cur.oid, *kind)?;
                current = Some(ResolvedRevision {
                    oid,
                    refname: None,
                    object_type: Some(object_type),
                    ref_ambiguous: false,
                });
            }
            RevSuffix::SearchMessage(pattern) => {
                let cur = take_current(
                    &mut current,
                    raw_spec,
                    "missing base revision before '^{/...}'",
                )?;
                reflog_target = None;
                let start_commit = peel_to_commit_oid(odb, cur.oid)?;
                let matched = search_commits_from(odb, [start_commit], pattern)?;
                current = Some(ResolvedRevision {
                    oid: matched,
                    refname: None,
                    object_type: Some(ObjectType::Commit),
                    ref_ambiguous: false,
                });
            }
            RevSuffix::Path(path) => {
                let cur = take_current(&mut current, raw_spec, "missing base revision before ':'")?;
                reflog_target = None;
                let (oid, object_type) = resolve_tree_path(odb, cur.oid, cwd_prefix, path)?;
                current = Some(ResolvedRevision {
                    oid,
                    refname: None,
                    object_type: Some(object_type),
                    ref_ambiguous: false,
                });
            }
        }
    }

    current.ok_or_else(|| RevisionError::NotFound(raw_spec.to_vec()))
}

fn take_current(
    current: &mut Option<ResolvedRevision>,
    raw_spec: &[u8],
    reason: &'static str,
) -> Result<ResolvedRevision, RevisionError> {
    current.take().ok_or_else(|| RevisionError::InvalidSyntax {
        spec: raw_spec.to_vec(),
        reason,
    })
}

fn resolve_head(refs: &RefStore) -> Result<ResolvedRevision, RevisionError> {
    let resolved = refs
        .resolve(b"HEAD")?
        .ok_or_else(|| RevisionError::NotFound(b"HEAD".to_vec()))?;
    Ok(ResolvedRevision {
        oid: resolved.oid,
        refname: Some(resolved.name),
        object_type: None,
        ref_ambiguous: false,
    })
}

fn resolve_base_name(
    odb: &Odb,
    refs: &RefStore,
    name: &[u8],
) -> Result<(ResolvedRevision, Option<Vec<u8>>), RevisionError> {
    let format = odb.format();
    if let Ok(full_oid) = ObjectId::from_hex(format, name) {
        return Ok((
            ResolvedRevision {
                oid: full_oid,
                refname: None,
                object_type: None,
                ref_ambiguous: false,
            },
            None,
        ));
    }

    if is_valid_refname(name)
        && let Some(dwim) = refs.resolve_dwim_detailed(name)?
    {
        let log_ref = if let Some(first_sym) = dwim.resolved.symref_chain.first() {
            first_sym.clone()
        } else {
            dwim.resolved.name.clone()
        };
        return Ok((
            ResolvedRevision {
                oid: dwim.resolved.oid,
                refname: Some(dwim.resolved.name),
                object_type: None,
                ref_ambiguous: dwim.ambiguous,
            },
            Some(log_ref),
        ));
    }

    if let Ok(short) = ShortId::from_hex(format, name) {
        return Ok((resolve_short_id(odb, &short, name)?, None));
    }

    if let Some(short) = parse_describe_short_id(format, name) {
        return Ok((resolve_short_id(odb, &short, name)?, None));
    }

    Err(RevisionError::NotFound(name.to_vec()))
}

fn resolve_short_id(
    odb: &Odb,
    short: &ShortId,
    raw_name: &[u8],
) -> Result<ResolvedRevision, RevisionError> {
    match odb.resolve_prefix(short)? {
        PrefixMatch::Unique(oid) => Ok(ResolvedRevision {
            oid,
            refname: None,
            object_type: None,
            ref_ambiguous: false,
        }),
        PrefixMatch::Ambiguous(candidates) => Err(RevisionError::AmbiguousObjectId {
            prefix: raw_name.to_vec(),
            candidates,
        }),
        PrefixMatch::None => Err(RevisionError::NotFound(raw_name.to_vec())),
    }
}

fn parse_describe_short_id(format: grft_hash::ObjectFormat, name: &[u8]) -> Option<ShortId> {
    let g_pos = name.windows(2).rposition(|window| window == b"-g")?;
    let before_g = &name[..g_pos];
    let hex = &name[g_pos + 2..];
    let dash = before_g.iter().rposition(|&b| b == b'-')?;
    let tag_part = &before_g[..dash];
    let count_part = &before_g[dash + 1..];
    if tag_part.is_empty() || count_part.is_empty() || !count_part.iter().all(u8::is_ascii_digit) {
        return None;
    }
    ShortId::from_hex(format, hex).ok()
}

fn peel_with_kind(
    odb: &Odb,
    start: ObjectId,
    kind: PeelKind,
) -> Result<(ObjectId, ObjectType), RevisionError> {
    match kind {
        PeelKind::Object => {
            let hdr = odb.read_header(&start)?;
            if hdr.kind == ObjectType::Commit {
                odb.check_history()?;
            }
            Ok((start, hdr.kind))
        }
        PeelKind::Tag => {
            let hdr = odb.read_header(&start)?;
            if hdr.kind != ObjectType::Tag {
                if hdr.kind == ObjectType::Commit {
                    odb.check_history()?;
                }
                return Err(RevisionError::InvalidObjectType {
                    oid: start,
                    expected: "tag",
                    actual: hdr.kind,
                });
            }
            Ok((start, ObjectType::Tag))
        }
        PeelKind::Any => {
            let (oid, kind) = peel_tags_to_non_tag(odb, start)?;
            if kind == ObjectType::Commit {
                odb.check_history()?;
            }
            Ok((oid, kind))
        }
        PeelKind::Commit => {
            let (oid, actual) = peel_tags_to_non_tag(odb, start)?;
            if actual != ObjectType::Commit {
                return Err(RevisionError::InvalidObjectType {
                    oid,
                    expected: "commit",
                    actual,
                });
            }
            odb.check_history()?;
            Ok((oid, ObjectType::Commit))
        }
        PeelKind::Blob => {
            let (oid, actual) = peel_tags_to_non_tag(odb, start)?;
            if actual == ObjectType::Commit {
                odb.check_history()?;
            }
            if actual != ObjectType::Blob {
                return Err(RevisionError::InvalidObjectType {
                    oid,
                    expected: "blob",
                    actual,
                });
            }
            Ok((oid, ObjectType::Blob))
        }
        PeelKind::Tree => {
            let (tree_oid, from_commit) = peel_to_tree_oid(odb, start)?;
            if from_commit {
                odb.check_history()?;
            }
            Ok((tree_oid, ObjectType::Tree))
        }
    }
}

pub(crate) fn peel_tags_to_non_tag(
    odb: &Odb,
    start: ObjectId,
) -> Result<(ObjectId, ObjectType), RevisionError> {
    let mut cur = start;
    let mut visited = HashSet::new();

    for _ in 0..MAX_TAG_DEPTH {
        if !visited.insert(cur) {
            return Err(RevisionError::TagLoop {
                oid: cur,
                max_depth: MAX_TAG_DEPTH,
            });
        }
        if odb.commit_graph_entry(&cur).is_some() {
            return Ok((cur, ObjectType::Commit));
        }
        let obj = odb.read_object(&cur)?;
        if obj.kind != ObjectType::Tag {
            return Ok((cur, obj.kind));
        }
        let tag = Tag::parse(odb.format(), &obj.data)?;
        cur = tag.object;
    }

    Err(RevisionError::TagLoop {
        oid: cur,
        max_depth: MAX_TAG_DEPTH,
    })
}

fn read_peeled_commit_parents(
    odb: &Odb,
    start: ObjectId,
) -> Result<(ObjectId, Vec<ObjectId>), RevisionError> {
    let oid = peel_to_commit_oid(odb, start)?;
    Ok((oid, commit_links(odb, oid)?.parents))
}

pub(crate) fn peel_to_commit_oid(odb: &Odb, start: ObjectId) -> Result<ObjectId, RevisionError> {
    let (oid, kind) = peel_tags_to_non_tag(odb, start)?;
    if kind != ObjectType::Commit {
        return Err(RevisionError::InvalidObjectType {
            oid,
            expected: "commit",
            actual: kind,
        });
    }
    odb.check_history()?;
    Ok(oid)
}

/// The tree of `start`, and whether a commit was passed on the way. The tree
/// is read from the commit's first line, whatever its parents.
#[expect(
    clippy::disallowed_methods,
    reason = "only the tree is taken, which git reads with a shallow file it refuses elsewhere"
)]
fn peel_to_tree_oid(odb: &Odb, start: ObjectId) -> Result<(ObjectId, bool), RevisionError> {
    let (oid, kind) = peel_tags_to_non_tag(odb, start)?;
    match kind {
        ObjectType::Tree => Ok((oid, false)),
        ObjectType::Commit => {
            if let Some(cg) = odb.commit_graph_entry(&oid) {
                return Ok((cg.tree_oid, true));
            }
            let obj = odb.read_object(&oid)?;
            let commit = Commit::parse(odb.format(), &obj.data)?;
            Ok((commit.tree, true))
        }
        other => Err(RevisionError::InvalidObjectType {
            oid,
            expected: "tree-ish",
            actual: other,
        }),
    }
}

#[cfg(test)]
mod tests;
