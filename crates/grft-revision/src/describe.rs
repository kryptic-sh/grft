//! Commit description against tags and refs (`git describe`).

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

/// Default number of candidate tags considered by [`describe_commit`].
pub const DEFAULT_CANDIDATES: usize = 10;

/// Minimum abbreviated hex length used by `describe`.
const MIN_ABBREV_LEN: usize = 4;

/// Default abbreviated hex length used by `describe`.
const DEFAULT_ABBREV_LEN: usize = 7;

/// Which references [`describe_commit`] considers as candidate names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DescribeMode {
    /// Only annotated tags under `refs/tags/`.
    #[default]
    AnnotatedTags,
    /// All tags under `refs/tags/` (annotated and lightweight).
    AllTags,
    /// All references under `refs/` (annotated tags, lightweight tags, branches, remotes).
    AllRefs,
}

/// Options controlling [`describe_commit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescribeOptions {
    /// Reference selection mode.
    pub mode: DescribeMode,
    /// Always emit `<name>-<depth>-g<abbrev>` even for exact matches.
    pub long: bool,
    /// Fall back to abbreviated commit OID when no tag can describe the commit.
    pub always: bool,
    /// Only allow exact matches (`depth == 0`).
    pub exact_match: bool,
    /// Follow only first-parent history when searching for ancestor tags.
    pub first_parent: bool,
    /// Maximum number of candidate tags to evaluate (0 means exact match only).
    pub candidates: usize,
    /// Minimum hex length for `-g<abbrev>` / `--always` (`Some(0)` suppresses
    /// the `-<depth>-g<abbrev>` suffix; `None` emits full OID).
    pub abbrev: Option<usize>,
    /// Only consider refs whose short name matches at least one glob pattern.
    pub match_patterns: Vec<Vec<u8>>,
    /// Exclude refs whose short name matches any glob pattern.
    pub exclude_patterns: Vec<Vec<u8>>,
}

impl Default for DescribeOptions {
    fn default() -> Self {
        Self {
            mode: DescribeMode::AnnotatedTags,
            long: false,
            always: false,
            exact_match: false,
            first_parent: false,
            candidates: DEFAULT_CANDIDATES,
            abbrev: Some(DEFAULT_ABBREV_LEN),
            match_patterns: Vec::new(),
            exclude_patterns: Vec::new(),
        }
    }
}

/// Result of describing a commit with [`describe_commit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescribeResult {
    /// The commit object ID that was described.
    pub oid: ObjectId,
    /// Matched tag/ref display name, or `None` when `--always` fallback was used.
    pub name: Option<Vec<u8>>,
    /// Number of commits from the matched tag to [`Self::oid`].
    pub depth: usize,
    /// Formatted description bytes (ready to print).
    pub formatted: Vec<u8>,
}

#[derive(Clone)]
struct TagCandidate {
    display_name: Vec<u8>,
    /// `2` = annotated tag, `1` = lightweight tag, `0` = branch/remote/other ref.
    priority: u8,
    date: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QueueEntry {
    ts: i64,
    seq: usize,
    oid: ObjectId,
}

impl Ord for QueueEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.ts
            .cmp(&other.ts)
            .then_with(|| Reverse(self.seq).cmp(&Reverse(other.seq)))
            .then_with(|| self.oid.cmp(&other.oid))
    }
}

impl PartialOrd for QueueEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Describes `target` (peeled from annotated tags if necessary) using tags or
/// refs in `refs` according to `opts`.
///
/// # Errors
///
/// Returns [`RevisionError`] if `target` cannot be peeled to a commit, no
/// candidate names match (`NoNamesFound`), no tag matches under `--exact-match`
/// (`NoExactTagMatch`), no reachable tag exists (`NoTagsCanDescribe`), or an
/// ODB/ref error occurs.
pub fn describe_commit(
    odb: &Odb,
    refs: &RefStore,
    target: ObjectId,
    opts: &DescribeOptions,
) -> Result<DescribeResult, RevisionError> {
    let commit_oid = super::resolve::peel_to_commit_oid(odb, target)?;
    let candidates = collect_candidates(odb, refs, opts)?;

    if let Some(best) = candidates.get(&commit_oid) {
        let formatted = format_match(odb, commit_oid, &best.display_name, 0, opts)?;
        return Ok(DescribeResult {
            oid: commit_oid,
            name: Some(best.display_name.clone()),
            depth: 0,
            formatted,
        });
    }

    if opts.exact_match || opts.candidates == 0 {
        if candidates.is_empty() {
            return Err(RevisionError::NoNamesFound);
        }
        return Err(RevisionError::NoExactTagMatch(commit_oid));
    }

    if candidates.is_empty() {
        if opts.always {
            return always_fallback(odb, commit_oid, opts);
        }
        return Err(RevisionError::NoNamesFound);
    }

    let best_match = find_best_ancestor_match(
        odb,
        commit_oid,
        &candidates,
        opts.candidates,
        opts.first_parent,
    )?;

    let Some((depth, cand)) = best_match else {
        if opts.always {
            return always_fallback(odb, commit_oid, opts);
        }
        return Err(RevisionError::NoTagsCanDescribe(commit_oid));
    };

    let formatted = format_match(odb, commit_oid, &cand.display_name, depth, opts)?;
    Ok(DescribeResult {
        oid: commit_oid,
        name: Some(cand.display_name.clone()),
        depth,
        formatted,
    })
}

fn always_fallback(
    odb: &Odb,
    commit_oid: ObjectId,
    opts: &DescribeOptions,
) -> Result<DescribeResult, RevisionError> {
    let hex = format_abbrev_oid(odb, &commit_oid, opts.abbrev)?;
    Ok(DescribeResult {
        oid: commit_oid,
        name: None,
        depth: 0,
        formatted: hex.into_bytes(),
    })
}

fn format_match(
    odb: &Odb,
    commit_oid: ObjectId,
    name: &[u8],
    depth: usize,
    opts: &DescribeOptions,
) -> Result<Vec<u8>, RevisionError> {
    if opts.abbrev == Some(0) || (depth == 0 && !opts.long) {
        return Ok(name.to_vec());
    }
    let abbrev = format_abbrev_oid(odb, &commit_oid, opts.abbrev)?;
    let mut out = Vec::with_capacity(name.len() + 16 + abbrev.len());
    out.extend_from_slice(name);
    out.extend_from_slice(format!("-{depth}-g{abbrev}").as_bytes());
    Ok(out)
}

fn format_abbrev_oid(
    odb: &Odb,
    oid: &ObjectId,
    abbrev: Option<usize>,
) -> Result<String, RevisionError> {
    let full = oid.to_string();
    match abbrev {
        None | Some(0) => Ok(full),
        Some(len) => {
            let min_len = len.max(MIN_ABBREV_LEN);
            let unique_len = odb.shortest_unique_prefix_len(oid, min_len)?;
            Ok(full[..unique_len.min(full.len())].to_owned())
        }
    }
}

fn collect_candidates(
    odb: &Odb,
    refs: &RefStore,
    opts: &DescribeOptions,
) -> Result<HashMap<ObjectId, TagCandidate>, RevisionError> {
    let all_refs = refs.iter_refs()?;
    let has_patterns = !opts.match_patterns.is_empty() || !opts.exclude_patterns.is_empty();
    let mut best_by_commit: HashMap<ObjectId, TagCandidate> = HashMap::new();

    for reference in all_refs {
        let Some((short_for_pattern, display_name, is_tag)) =
            classify_ref(&reference.name, opts.mode, has_patterns)
        else {
            continue;
        };

        let pattern_flags = WildmatchFlags {
            pathname: false,
            ..WildmatchFlags::default()
        };
        if !opts.match_patterns.is_empty()
            && !opts
                .match_patterns
                .iter()
                .any(|pat| wildmatch(pat, short_for_pattern, pattern_flags))
        {
            continue;
        }
        if opts
            .exclude_patterns
            .iter()
            .any(|pat| wildmatch(pat, short_for_pattern, pattern_flags))
        {
            continue;
        }

        let target_oid = match reference.target {
            RefTarget::Direct(oid) => oid,
            RefTarget::Symbolic(_) => {
                let Some(resolved) = refs.resolve(&reference.name)? else {
                    continue;
                };
                resolved.oid
            }
        };

        let (commit_oid, priority, date) = if let Some(cg) = odb.commit_graph_entry(&target_oid) {
            if opts.mode == DescribeMode::AnnotatedTags {
                continue;
            }
            (target_oid, u8::from(is_tag), cg.commit_time)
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
                    None => commit_committer_ts(odb, peeled)?,
                };
                (peeled, 2u8, date)
            } else if obj.kind == ObjectType::Commit {
                if opts.mode == DescribeMode::AnnotatedTags {
                    continue;
                }
                let priority = u8::from(is_tag);
                let date = Commit::parse(odb.format(), &obj.data)?.committer.timestamp;
                (target_oid, priority, date)
            } else {
                continue;
            }
        };

        let cand = TagCandidate {
            display_name,
            priority,
            date,
        };
        match best_by_commit.get_mut(&commit_oid) {
            Some(existing) => {
                let better = (
                    Reverse(cand.priority),
                    Reverse(cand.date),
                    &cand.display_name,
                ) < (
                    Reverse(existing.priority),
                    Reverse(existing.date),
                    &existing.display_name,
                );
                if better {
                    *existing = cand;
                }
            }
            None => {
                best_by_commit.insert(commit_oid, cand);
            }
        }
    }

    Ok(best_by_commit)
}

fn classify_ref(
    refname: &[u8],
    mode: DescribeMode,
    has_patterns: bool,
) -> Option<(&[u8], Vec<u8>, bool)> {
    if let Some(short) = refname.strip_prefix(b"refs/tags/") {
        let display = if mode == DescribeMode::AllRefs {
            [b"tags/", short].concat()
        } else {
            short.to_vec()
        };
        return Some((short, display, true));
    }

    if mode != DescribeMode::AllRefs {
        return None;
    }

    if let Some(short) = refname.strip_prefix(b"refs/heads/") {
        return Some((short, [b"heads/", short].concat(), false));
    }
    if let Some(short) = refname.strip_prefix(b"refs/remotes/") {
        return Some((short, [b"remotes/", short].concat(), false));
    }
    if has_patterns {
        return None;
    }
    let short = refname.strip_prefix(b"refs/")?;
    Some((short, short.to_vec(), false))
}

fn commit_committer_ts(odb: &Odb, oid: ObjectId) -> Result<i64, RevisionError> {
    if let Some(cg) = odb.commit_graph_entry(&oid) {
        return Ok(cg.commit_time);
    }
    let obj = odb.read_object(&oid)?;
    if obj.kind != ObjectType::Commit {
        return Err(RevisionError::InvalidObjectType {
            oid,
            expected: "commit",
            actual: obj.kind,
        });
    }
    Ok(Commit::parse(odb.format(), &obj.data)?.committer.timestamp)
}

#[derive(Clone, Default)]
struct TagBits(Vec<u64>);

impl TagBits {
    fn has(&self, idx: usize) -> bool {
        let word = idx / 64;
        let bit = idx % 64;
        self.0.get(word).is_some_and(|w| (w & (1u64 << bit)) != 0)
    }

    fn set(&mut self, idx: usize) {
        let word = idx / 64;
        let bit = idx % 64;
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1u64 << bit;
    }

    fn or_assign(&mut self, other: &Self) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (dst, &src) in self.0.iter_mut().zip(other.0.iter()) {
            *dst |= src;
        }
    }

    fn count_ones(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }
}

fn find_best_ancestor_match<'a>(
    odb: &Odb,
    start: ObjectId,
    candidates: &'a HashMap<ObjectId, TagCandidate>,
    max_candidates: usize,
    first_parent: bool,
) -> Result<Option<(usize, &'a TagCandidate)>, RevisionError> {
    let mut queue = BinaryHeap::new();
    let mut queued_or_popped = HashSet::new();
    let mut bits_map: HashMap<ObjectId, TagBits> = HashMap::new();
    let mut matches: Vec<(usize, &'a TagCandidate)> = Vec::new();
    let mut seen_commits = 0usize;
    let mut seq = 0usize;

    let start_ts = commit_committer_ts(odb, start)?;
    queued_or_popped.insert(start);
    bits_map.insert(start, TagBits::default());
    queue.push(QueueEntry {
        ts: start_ts,
        seq,
        oid: start,
    });
    seq += 1;

    while let Some(item) = queue.pop() {
        let mut cur_bits = bits_map.get(&item.oid).cloned().unwrap_or_default();

        for (idx, (depth, _)) in matches.iter_mut().enumerate() {
            if !cur_bits.has(idx) {
                *depth += 1;
            }
        }

        if item.oid != start
            && let Some(cand) = candidates.get(&item.oid)
            && matches.len() < max_candidates
        {
            let idx = matches.len();
            matches.push((seen_commits, cand));
            cur_bits.set(idx);
        }

        seen_commits += 1;

        if matches.len() >= max_candidates && cur_bits.count_ones() == matches.len() {
            continue;
        }

        let parents = if let Some(cg) = odb.commit_graph_entry(&item.oid) {
            cg.parents
        } else {
            let obj = odb.read_object(&item.oid)?;
            if obj.kind != ObjectType::Commit {
                continue;
            }
            Commit::parse(odb.format(), &obj.data)?.parents
        };
        let limit = if first_parent {
            parents.len().min(1)
        } else {
            parents.len()
        };
        for &parent in &parents[..limit] {
            let pbits = bits_map.entry(parent).or_default();
            pbits.or_assign(&cur_bits);
            if queued_or_popped.insert(parent) {
                let pts = commit_committer_ts(odb, parent)?;
                queue.push(QueueEntry {
                    ts: pts,
                    seq,
                    oid: parent,
                });
                seq += 1;
            }
        }
    }

    Ok(matches.into_iter().min_by_key(|&(depth, _)| depth))
}

#[cfg(test)]
mod tests;
