//! Commit DAG history walking with ordering, range exclusion, ancestry-path,
//! first-parent, merge-filter, boundary, and pagination options.

use std::cmp::Reverse;
use std::collections::{
    BinaryHeap,
    HashMap,
    HashSet,
    VecDeque,
};

use grft_hash::ObjectId;
use grft_object::{
    Commit,
    ObjectType,
};
use grft_odb::{
    Odb,
    OdbError,
};

use crate::RevisionError;
use crate::resolve::peel_tags_to_non_tag;

/// How many excluded commits in a row the walk takes, with nothing left to list
/// and only older commits queued, before it stops.
const UNINTERESTING_SLOP: usize = 5;

/// Ordering applied when walking commit history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WalkOrder {
    /// Reverse chronological by committer timestamp using a priority queue.
    #[default]
    Default,
    /// Topological order: no parent appears before all its children, grouping
    /// branch lines together (LIFO stack).
    Topo,
    /// Topological order with tie-breaking by committer timestamp descending.
    Date,
    /// Topological order with tie-breaking by author timestamp descending.
    AuthorDate,
}

/// Options controlling [`walk_commits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WalkOptions {
    /// Ordering mode.
    pub order: WalkOrder,
    /// Reverse the final commit list (applied after `skip` and `max_count`).
    pub reverse: bool,
    /// Follow only the first parent on positive commits.
    pub first_parent: bool,
    /// Emit only merge commits (two or more parents).
    pub merges_only: bool,
    /// Emit only non-merge commits (zero or one parent).
    pub no_merges: bool,
    /// Emit at most this many non-boundary commits.
    pub max_count: Option<usize>,
    /// Skip this many non-boundary commits before emitting.
    pub skip: Option<usize>,
    /// Restrict to commits on a path from at least one negative commit to at
    /// least one positive commit.
    pub ancestry_path: bool,
    /// Also emit boundary commits (unemitted parents of emitted commits).
    pub boundary: bool,
}

/// A commit produced by [`walk_commits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkCommit {
    /// The commit object ID.
    pub oid: ObjectId,
    /// The commit's parent IDs in commit-header order.
    pub parents: Vec<ObjectId>,
    /// Whether this entry is a boundary commit (an unemitted parent of an
    /// emitted commit when [`WalkOptions::boundary`] is set).
    pub boundary: bool,
}

#[derive(Clone)]
struct CommitInfo {
    committer_ts: i64,
    author_ts: i64,
    parents: Vec<ObjectId>,
}

#[derive(Clone, Copy)]
struct NodeMark {
    from_positive: bool,
    uninteresting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeapItem {
    ts: i64,
    seq: usize,
    oid: ObjectId,
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.ts
            .cmp(&other.ts)
            .then_with(|| Reverse(self.seq).cmp(&Reverse(other.seq)))
            .then_with(|| self.oid.cmp(&other.oid))
    }
}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// One tip of [`walk_commits_marked`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkTip {
    /// A commit, or a tag of one.
    pub oid: ObjectId,
    /// Whether the tip and what it reaches are left out of the walk.
    pub excluded: bool,
    /// Whether this is the left side of `a...b`.
    pub left: bool,
}

/// A tip as the walk takes it in.
#[derive(Clone, Copy)]
struct Seed {
    /// The object named: the commit, or an annotated tag of it.
    named: ObjectId,
    commit: ObjectId,
    excluded: bool,
}

/// How [`walk_commits_marked`] came to a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkMark {
    /// The index of the tip that reached the commit first.
    pub tip: usize,
    /// Whether a left tip of `a...b` reaches it.
    pub left: bool,
}

/// Walks the commit DAG starting from `positive` tips and excluding commits
/// reachable from `negative` tips, according to `opts`. The positive tips count
/// as named before the negative.
///
/// Annotated tags in `positive` and `negative` are peeled to commits; non-commit
/// objects (trees, blobs) are ignored.
///
/// A parent of an excluded commit that is not in the object database, as at the
/// edge of a shallow clone, is passed over.
///
/// # Errors
///
/// Returns [`RevisionError`] if reading or parsing a commit or tag fails, or if
/// a topological walk encounters a cycle in the commit graph.
pub fn walk_commits(
    odb: &Odb,
    positive: &[ObjectId],
    negative: &[ObjectId],
    opts: &WalkOptions,
) -> Result<Vec<WalkCommit>, RevisionError> {
    let tip = |excluded| {
        move |&oid: &ObjectId| WalkTip {
            oid,
            excluded,
            left: false,
        }
    };
    let tips: Vec<WalkTip> = positive
        .iter()
        .map(tip(false))
        .chain(negative.iter().map(tip(true)))
        .collect();
    walk_commits_marked(odb, &tips, opts).map(|(commits, _)| commits)
}

/// [`walk_commits`], also saying how each commit was reached.
///
/// `tips` are the tips of both kinds in the order that names them, which is the
/// order the walk takes commits of one time in, and where it stops early can
/// depend on that. A commit takes the mark of the first tip that is it, and
/// each parent not yet marked that of the child the walk takes first, newest
/// first. An excluded commit passes nothing on.
///
/// Before the walk, the parents of an excluded tip are excluded, and theirs for
/// as long as the commit reached has been read. Excluding an object holds for
/// every tip that names it, wherever in `tips` either is; an annotated tag is
/// an object of its own, not its commit. A commit that a tip names directly has
/// been read from the start, and one behind a tag from the tag's place in
/// `tips`. A walk that stops early can show the difference.
///
/// # Errors
///
/// As [`walk_commits`].
pub fn walk_commits_marked(
    odb: &Odb,
    tips: &[WalkTip],
    opts: &WalkOptions,
) -> Result<(Vec<WalkCommit>, HashMap<ObjectId, WalkMark>), RevisionError> {
    let mut marks: HashMap<ObjectId, WalkMark> = HashMap::new();
    let mut seeds = Vec::with_capacity(tips.len());
    let mut pos_tips = Vec::new();
    let mut neg_tips = Vec::new();
    let mut seen = HashSet::new();
    for (tip, named) in tips.iter().enumerate() {
        let (target, kind) = peel_tags_to_non_tag(odb, named.oid)?;
        if kind != ObjectType::Commit {
            continue;
        }
        marks
            .entry(target)
            .or_insert(WalkMark { tip, left: false })
            .left |= named.left;
        seeds.push(Seed {
            named: named.oid,
            commit: target,
            excluded: named.excluded,
        });
        if seen.insert((target, named.excluded)) {
            if named.excluded {
                neg_tips.push(target);
            } else {
                pos_tips.push(target);
            }
        }
    }
    if pos_tips.is_empty() {
        return Ok((Vec::new(), marks));
    }

    let mut cache: HashMap<ObjectId, CommitInfo> = HashMap::new();
    let mut nodes = collect_subgraph(odb, &seeds, &neg_tips, opts, &mut cache, &mut marks)?;

    if opts.ancestry_path && !neg_tips.is_empty() {
        filter_ancestry_path(&pos_tips, &neg_tips, opts.first_parent, &cache, &mut nodes);
    }

    let active_set: HashSet<ObjectId> = nodes
        .iter()
        .filter_map(|(&oid, mark)| (mark.from_positive && !mark.uninteresting).then_some(oid))
        .collect();

    if active_set.is_empty() {
        return Ok((Vec::new(), marks));
    }

    // The topological orders start as git's date walk does: newest committer
    // first, tips of one time as given.
    let mut newest_tips = pos_tips.clone();
    newest_tips.sort_by_key(|oid| Reverse(cache.get(oid).map_or(0, |info| info.committer_ts)));

    let ordered = match opts.order {
        WalkOrder::Default => order_default(&pos_tips, &active_set, opts.first_parent, &cache),
        WalkOrder::Topo => order_topo(&newest_tips, &active_set, opts.first_parent, &cache)?,
        WalkOrder::Date => {
            order_topo_by_date(&newest_tips, &active_set, opts.first_parent, false, &cache)?
        }
        WalkOrder::AuthorDate => {
            order_topo_by_date(&newest_tips, &active_set, opts.first_parent, true, &cache)?
        }
    };

    let mut out = apply_filters_and_limits(&ordered, opts, &cache);

    if opts.boundary {
        append_boundary_commits(odb, opts.order, &mut out, &mut cache)?;
    }

    if opts.reverse {
        out.reverse();
    }

    Ok((out, marks))
}

fn load_commit<'a>(
    odb: &Odb,
    oid: ObjectId,
    use_commit_graph: bool,
    cache: &'a mut HashMap<ObjectId, CommitInfo>,
) -> Result<&'a CommitInfo, RevisionError> {
    use std::collections::hash_map::Entry;
    match cache.entry(oid) {
        Entry::Occupied(entry) => Ok(entry.into_mut()),
        Entry::Vacant(entry) => {
            if use_commit_graph && let Some(cg) = odb.commit_graph_entry(&oid) {
                return Ok(entry.insert(CommitInfo {
                    committer_ts: cg.commit_time,
                    author_ts: 0,
                    parents: cg.parents,
                }));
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
            Ok(entry.insert(CommitInfo {
                committer_ts: commit.committer.timestamp,
                author_ts: commit.author.timestamp,
                parents: commit.parents,
            }))
        }
    }
}

fn collect_subgraph(
    odb: &Odb,
    seeds: &[Seed],
    neg_tips: &[ObjectId],
    opts: &WalkOptions,
    cache: &mut HashMap<ObjectId, CommitInfo>,
    marks: &mut HashMap<ObjectId, WalkMark>,
) -> Result<HashMap<ObjectId, NodeMark>, RevisionError> {
    let use_commit_graph = opts.order != WalkOrder::AuthorDate;
    let mut nodes: HashMap<ObjectId, NodeMark> = HashMap::new();
    let mut queue: BinaryHeap<HeapItem> = BinaryHeap::new();
    let mut queued_positive: HashSet<ObjectId> = HashSet::new();
    // Commits known to be excluded, visited or not.
    let mut excluded: HashSet<ObjectId> = HashSet::new();
    let mut seq = 0usize;

    // git excludes the parents of a commit named as excluded before it walks,
    // and goes on through those it has already read. A walk stopped early by
    // newer excluded commits has then left them out. From two steps below a
    // named commit git does list them, and so does this.
    //
    // git marks the object an argument names, so excluding it holds at every
    // tip that names the same one, earlier tips included. A tag carries its own
    // mark, apart from its commit's.
    let excluded_names: HashSet<ObjectId> = seeds
        .iter()
        .filter(|seed| seed.excluded)
        .map(|seed| seed.named)
        .collect();
    // A commit named directly has been read, and marked, before any tip is
    // taken in. One behind an annotated tag is read when the tag's turn comes.
    for seed in seeds.iter().filter(|seed| seed.named == seed.commit) {
        load_commit(odb, seed.commit, use_commit_graph, cache)?;
        if excluded_names.contains(&seed.named) {
            excluded.insert(seed.commit);
        }
    }
    // Commits of one time leave the queue in the order they were named,
    // excluded or not.
    let negative: HashSet<ObjectId> = neg_tips.iter().copied().collect();
    for seed in seeds {
        let oid = seed.commit;
        let ts = load_commit(odb, oid, use_commit_graph, cache)?.committer_ts;
        if excluded_names.contains(&seed.named) {
            excluded.insert(oid);
            exclude_parents(oid, cache, &mut nodes, &mut excluded, &mut queued_positive);
        }
        if nodes.contains_key(&oid) {
            continue;
        }
        let uninteresting = negative.contains(&oid) || excluded.contains(&oid);
        nodes.insert(
            oid,
            NodeMark {
                from_positive: !uninteresting,
                uninteresting,
            },
        );
        if !uninteresting {
            queued_positive.insert(oid);
        }
        queue.push(HeapItem { ts, seq, oid });
        seq += 1;
    }
    let mut last_listed_ts: Option<i64> = None;
    let mut slop = UNINTERESTING_SLOP;

    while let Some(item) = queue.pop() {
        let Some(mark) = nodes.get(&item.oid).copied() else {
            continue;
        };
        queued_positive.remove(&item.oid);

        if !mark.uninteresting {
            last_listed_ts = Some(item.ts);
            let parents = load_commit(odb, item.oid, use_commit_graph, cache)?
                .parents
                .clone();
            let count = if opts.first_parent {
                parents.len().min(1)
            } else {
                parents.len()
            };
            pass_mark(marks, item.oid, &parents[..count]);
            for &parent in &parents[..count] {
                match nodes.get_mut(&parent) {
                    Some(pmark) => {
                        pmark.from_positive = true;
                    }
                    None => {
                        let pts = load_commit(odb, parent, use_commit_graph, cache)?.committer_ts;
                        let uninteresting = excluded.contains(&parent);
                        nodes.insert(
                            parent,
                            NodeMark {
                                from_positive: true,
                                uninteresting,
                            },
                        );
                        if !uninteresting {
                            queued_positive.insert(parent);
                        }
                        queue.push(HeapItem {
                            ts: pts,
                            seq,
                            oid: parent,
                        });
                        seq += 1;
                    }
                }
            }
            continue;
        }

        let parents = load_commit(odb, item.oid, use_commit_graph, cache)?
            .parents
            .clone();
        for parent in parents {
            // git passes over a missing parent of an excluded commit.
            let pts = match load_commit(odb, parent, use_commit_graph, cache) {
                Ok(info) => info.committer_ts,
                Err(RevisionError::Odb(OdbError::NotFound(missing))) if missing == parent => {
                    continue;
                }
                Err(err) => return Err(err),
            };
            excluded.insert(parent);
            if let Some(pmark) = nodes.get_mut(&parent) {
                pmark.uninteresting = true;
                queued_positive.remove(&parent);
            } else {
                nodes.insert(
                    parent,
                    NodeMark {
                        from_positive: false,
                        uninteresting: true,
                    },
                );
                queue.push(HeapItem {
                    ts: pts,
                    seq,
                    oid: parent,
                });
                seq += 1;
            }
            // Reading the parent has made its own parents known, which git
            // excludes at once.
            exclude_parents(
                parent,
                cache,
                &mut nodes,
                &mut excluded,
                &mut queued_positive,
            );
        }

        // The walk goes on while something queued may still be listed, or is no
        // older than the commit listed last.
        let Some(next) = queue.peek() else {
            break;
        };
        if opts.ancestry_path
            || !queued_positive.is_empty()
            || last_listed_ts.is_some_and(|ts| next.ts >= ts)
        {
            slop = UNINTERESTING_SLOP;
        } else {
            slop -= 1;
            if slop == 0 {
                break;
            }
        }
    }

    Ok(nodes)
}

/// Gives each of `parents` the mark of `child`: its tip where the parent has
/// none yet, and its side.
fn pass_mark(marks: &mut HashMap<ObjectId, WalkMark>, child: ObjectId, parents: &[ObjectId]) {
    let Some(&mark) = marks.get(&child) else {
        return;
    };
    for &parent in parents {
        marks.entry(parent).or_insert(mark).left |= mark.left;
    }
}

/// Excludes the parents of `child`, and theirs for as long as the commit
/// reached has been read. An unread commit is only remembered, so that the walk
/// takes it as excluded when it comes to it.
fn exclude_parents(
    child: ObjectId,
    cache: &HashMap<ObjectId, CommitInfo>,
    nodes: &mut HashMap<ObjectId, NodeMark>,
    excluded: &mut HashSet<ObjectId>,
    queued_positive: &mut HashSet<ObjectId>,
) {
    let mut stack = vec![child];
    while let Some(oid) = stack.pop() {
        let Some(info) = cache.get(&oid) else {
            continue;
        };
        for &parent in &info.parents {
            if !excluded.insert(parent) {
                continue;
            }
            if let Some(mark) = nodes.get_mut(&parent) {
                mark.uninteresting = true;
                queued_positive.remove(&parent);
            }
            stack.push(parent);
        }
    }
}

fn filter_ancestry_path(
    pos_tips: &[ObjectId],
    neg_tips: &[ObjectId],
    first_parent: bool,
    cache: &HashMap<ObjectId, CommitInfo>,
    nodes: &mut HashMap<ObjectId, NodeMark>,
) {
    let mut children: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    for (&oid, mark) in nodes.iter() {
        let Some(info) = cache.get(&oid) else {
            continue;
        };
        let limit = if mark.from_positive && !mark.uninteresting && first_parent {
            info.parents.len().min(1)
        } else {
            info.parents.len()
        };
        for &p in &info.parents[..limit] {
            children.entry(p).or_default().push(oid);
        }
    }

    let mut descendants = HashSet::new();
    let mut queue: VecDeque<ObjectId> = VecDeque::new();
    for &neg in neg_tips {
        if descendants.insert(neg) {
            queue.push_back(neg);
        }
    }
    while let Some(oid) = queue.pop_front() {
        if let Some(kids) = children.get(&oid) {
            for &kid in kids {
                if descendants.insert(kid) {
                    queue.push_back(kid);
                }
            }
        }
    }

    let pos_set: HashSet<ObjectId> = pos_tips.iter().copied().collect();
    for (&oid, mark) in nodes.iter_mut() {
        if mark.from_positive
            && !mark.uninteresting
            && !descendants.contains(&oid)
            && !pos_set.contains(&oid)
        {
            mark.from_positive = false;
        }
    }
    for &tip in pos_tips {
        if !descendants.contains(&tip)
            && let Some(mark) = nodes.get_mut(&tip)
        {
            mark.from_positive = false;
        }
    }
}

fn active_parents<'a>(
    info: &'a CommitInfo,
    active_set: &'a HashSet<ObjectId>,
    first_parent: bool,
) -> impl Iterator<Item = ObjectId> + 'a {
    let limit = if first_parent {
        info.parents.len().min(1)
    } else {
        info.parents.len()
    };
    let active = active_set;
    info.parents[..limit]
        .iter()
        .copied()
        .filter(|p| active.contains(p))
}

fn order_default(
    pos_tips: &[ObjectId],
    active_set: &HashSet<ObjectId>,
    first_parent: bool,
    cache: &HashMap<ObjectId, CommitInfo>,
) -> Vec<ObjectId> {
    let mut queue = BinaryHeap::new();
    let mut seen = HashSet::new();
    let mut seq = 0usize;

    for &tip in pos_tips {
        if active_set.contains(&tip)
            && seen.insert(tip)
            && let Some(info) = cache.get(&tip)
        {
            queue.push(HeapItem {
                ts: info.committer_ts,
                seq,
                oid: tip,
            });
            seq += 1;
        }
    }

    let mut out = Vec::with_capacity(active_set.len());
    while let Some(item) = queue.pop() {
        out.push(item.oid);
        if let Some(info) = cache.get(&item.oid) {
            let limit = if first_parent {
                info.parents.len().min(1)
            } else {
                info.parents.len()
            };
            for &p in &info.parents[..limit] {
                if active_set.contains(&p)
                    && seen.insert(p)
                    && let Some(pinfo) = cache.get(&p)
                {
                    queue.push(HeapItem {
                        ts: pinfo.committer_ts,
                        seq,
                        oid: p,
                    });
                    seq += 1;
                }
            }
        }
    }
    out
}

fn compute_in_degrees(
    active_set: &HashSet<ObjectId>,
    first_parent: bool,
    cache: &HashMap<ObjectId, CommitInfo>,
) -> HashMap<ObjectId, usize> {
    let mut in_degree: HashMap<ObjectId, usize> = active_set.iter().map(|&oid| (oid, 0)).collect();
    for &oid in active_set {
        if let Some(info) = cache.get(&oid) {
            let mut seen_parents = HashSet::new();
            for p in active_parents(info, active_set, first_parent) {
                if seen_parents.insert(p)
                    && let Some(deg) = in_degree.get_mut(&p)
                {
                    *deg += 1;
                }
            }
        }
    }
    in_degree
}

fn order_topo(
    pos_tips: &[ObjectId],
    active_set: &HashSet<ObjectId>,
    first_parent: bool,
    cache: &HashMap<ObjectId, CommitInfo>,
) -> Result<Vec<ObjectId>, RevisionError> {
    let mut in_degree = compute_in_degrees(active_set, first_parent, cache);
    let mut stack = Vec::new();
    let mut seeded = HashSet::new();

    for &tip in pos_tips.iter().rev() {
        if in_degree.get(&tip) == Some(&0) && seeded.insert(tip) {
            stack.push(tip);
        }
    }
    let mut extra_ready: Vec<ObjectId> = in_degree
        .iter()
        .filter_map(|(&oid, &deg)| (deg == 0 && !seeded.contains(&oid)).then_some(oid))
        .collect();
    extra_ready.sort();
    for oid in extra_ready {
        if seeded.insert(oid) {
            stack.push(oid);
        }
    }

    let mut out = Vec::with_capacity(active_set.len());
    while let Some(oid) = stack.pop() {
        out.push(oid);
        if let Some(info) = cache.get(&oid) {
            let mut seen_parents = HashSet::new();
            for p in active_parents(info, active_set, first_parent) {
                if seen_parents.insert(p)
                    && let Some(deg) = in_degree.get_mut(&p)
                {
                    *deg -= 1;
                    if *deg == 0 {
                        stack.push(p);
                    }
                }
            }
        }
    }

    if out.len() < active_set.len() {
        let emitted: HashSet<ObjectId> = out.into_iter().collect();
        let cycle_oid = active_set
            .iter()
            .find(|oid| !emitted.contains(oid))
            .copied()
            .unwrap_or(pos_tips[0]);
        return Err(RevisionError::CommitCycle(cycle_oid));
    }

    Ok(out)
}

fn order_topo_by_date(
    pos_tips: &[ObjectId],
    active_set: &HashSet<ObjectId>,
    first_parent: bool,
    use_author_date: bool,
    cache: &HashMap<ObjectId, CommitInfo>,
) -> Result<Vec<ObjectId>, RevisionError> {
    let mut in_degree = compute_in_degrees(active_set, first_parent, cache);
    let mut heap = BinaryHeap::new();
    let mut seeded = HashSet::new();
    let mut seq = 0usize;

    let timestamp_of = |oid: ObjectId| -> i64 {
        cache.get(&oid).map_or(0, |info| {
            if use_author_date {
                info.author_ts
            } else {
                info.committer_ts
            }
        })
    };

    for &tip in pos_tips {
        if in_degree.get(&tip) == Some(&0) && seeded.insert(tip) {
            heap.push(HeapItem {
                ts: timestamp_of(tip),
                seq,
                oid: tip,
            });
            seq += 1;
        }
    }
    let mut extra_ready: Vec<ObjectId> = in_degree
        .iter()
        .filter_map(|(&oid, &deg)| (deg == 0 && !seeded.contains(&oid)).then_some(oid))
        .collect();
    extra_ready.sort();
    for oid in extra_ready {
        if seeded.insert(oid) {
            heap.push(HeapItem {
                ts: timestamp_of(oid),
                seq,
                oid,
            });
            seq += 1;
        }
    }

    let mut out = Vec::with_capacity(active_set.len());
    while let Some(item) = heap.pop() {
        out.push(item.oid);
        if let Some(info) = cache.get(&item.oid) {
            let mut seen_parents = HashSet::new();
            for p in active_parents(info, active_set, first_parent) {
                if seen_parents.insert(p)
                    && let Some(deg) = in_degree.get_mut(&p)
                {
                    *deg -= 1;
                    if *deg == 0 {
                        heap.push(HeapItem {
                            ts: timestamp_of(p),
                            seq,
                            oid: p,
                        });
                        seq += 1;
                    }
                }
            }
        }
    }

    if out.len() < active_set.len() {
        let emitted: HashSet<ObjectId> = out.into_iter().collect();
        let cycle_oid = active_set
            .iter()
            .find(|oid| !emitted.contains(oid))
            .copied()
            .unwrap_or(pos_tips[0]);
        return Err(RevisionError::CommitCycle(cycle_oid));
    }

    Ok(out)
}

fn apply_filters_and_limits(
    ordered: &[ObjectId],
    opts: &WalkOptions,
    cache: &HashMap<ObjectId, CommitInfo>,
) -> Vec<WalkCommit> {
    let mut out = Vec::new();
    let mut remaining_skip = opts.skip.unwrap_or(0);

    for &oid in ordered {
        if let Some(max) = opts.max_count
            && out.len() >= max
        {
            break;
        }
        let parents = cache
            .get(&oid)
            .map_or_else(Vec::new, |info| info.parents.clone());
        if opts.merges_only && parents.len() < 2 {
            continue;
        }
        if opts.no_merges && parents.len() > 1 {
            continue;
        }
        if remaining_skip > 0 {
            remaining_skip -= 1;
            continue;
        }
        out.push(WalkCommit {
            oid,
            parents,
            boundary: false,
        });
    }

    out
}

fn append_boundary_commits(
    odb: &Odb,
    order: WalkOrder,
    out: &mut Vec<WalkCommit>,
    cache: &mut HashMap<ObjectId, CommitInfo>,
) -> Result<(), RevisionError> {
    let emitted: HashSet<ObjectId> = out.iter().map(|c| c.oid).collect();
    let mut boundary_oids = Vec::new();
    let mut seen_boundary = HashSet::new();

    for c in out.iter() {
        for &p in &c.parents {
            if !emitted.contains(&p) && seen_boundary.insert(p) {
                boundary_oids.push(p);
            }
        }
    }
    if boundary_oids.is_empty() {
        return Ok(());
    }
    boundary_oids.reverse();

    let use_commit_graph = order != WalkOrder::AuthorDate;
    for &oid in &boundary_oids {
        load_commit(odb, oid, use_commit_graph, cache)?;
    }

    let ordered = match order {
        WalkOrder::Default | WalkOrder::Topo => {
            order_topo(&boundary_oids, &seen_boundary, false, cache)?
        }
        WalkOrder::Date => order_topo_by_date(&boundary_oids, &seen_boundary, false, false, cache)?,
        WalkOrder::AuthorDate => {
            order_topo_by_date(&boundary_oids, &seen_boundary, false, true, cache)?
        }
    };

    for oid in ordered {
        let parents = cache
            .get(&oid)
            .map_or_else(Vec::new, |info| info.parents.clone());
        out.push(WalkCommit {
            oid,
            parents,
            boundary: true,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
