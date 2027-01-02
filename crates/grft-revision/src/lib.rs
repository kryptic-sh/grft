//! Git revision specification (`gitrevisions`) parsing, resolution, and
//! commit DAG history algorithms.
//!
//! Splits pure syntax parsing ([`spec`]) from repository resolution
//! ([`resolve`]), DAG walking ([`walk`]), symbolic commit naming
//! ([`name_rev`]), and tag description ([`describe`]) across both SHA-1 and
//! SHA-256 repositories.

mod commit;
pub mod describe;
mod error;
pub mod name_rev;
pub mod resolve;
pub mod spec;
pub mod walk;

pub use describe::{
    DescribeMode,
    DescribeOptions,
    DescribeResult,
    describe_commit,
};
pub use error::RevisionError;
pub use name_rev::{
    NameRevOptions,
    RevName,
    all_reachable_commits,
    build_name_map,
    name_rev_all,
};
pub use resolve::{
    RangeEntry,
    ResolvedRevision,
    independent_commits,
    is_ancestor,
    merge_bases,
    merge_bases_many,
    resolve_range,
    resolve_range_with_cwd,
    resolve_single,
    resolve_single_with_cwd,
};
pub use spec::{
    PeelKind,
    RangeSpec,
    ReflogSelector,
    RevBase,
    RevSpec,
    RevSuffix,
    SearchPattern,
    parse_range_spec,
    parse_rev_spec,
};
pub use walk::{
    WalkCommit,
    WalkMark,
    WalkOptions,
    WalkOrder,
    WalkTip,
    walk_commits,
    walk_commits_marked,
};
