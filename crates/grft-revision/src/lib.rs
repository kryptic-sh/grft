//! Git revision specification (`gitrevisions`) parsing and resolution.
//!
//! Splits pure syntax parsing ([`spec`]) from repository resolution
//! ([`resolve`]) so revision expressions can be fuzzed directly without I/O
//! and resolved against an [`grft_odb::Odb`] and [`grft_refs::RefStore`] in
//! both SHA-1 and SHA-256 repositories.

mod error;
pub mod resolve;
pub mod spec;

pub use error::RevisionError;
pub use resolve::{
    RangeEntry,
    ResolvedRevision,
    merge_bases,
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
