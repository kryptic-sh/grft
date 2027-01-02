//! Shared CLI option parsing, tip collection, and revision diagnostic helpers
//! for history-walking commands (`rev-list`, `log`) and `show`.

use std::ffi::OsString;
use std::io::Write;

use grft_core::config::wildmatch::{
    Flags as WildmatchFlags,
    wildmatch,
};
use grft_core::hash::ObjectId;
use grft_core::odb::{
    Odb,
    OdbError,
};
use grft_core::refs::{
    RefStore,
    RefTarget,
    Reference,
};
use grft_core::repo::Repository;
use grft_core::revision::{
    RevisionError,
    WalkOptions,
    WalkOrder,
    WalkTip,
    resolve_range_with_cwd,
};

use crate::rev_diag::{
    ambiguous_argument_fatal,
    format_path_outside_worktree,
    format_reflog_out_of_range,
    format_tree_path_not_found,
    report_ambiguous_oid,
    report_invalid_object_type,
};
use crate::{
    DEFAULT_ABBREV_LEN,
    FATAL,
    MIN_ABBREV_LEN,
    fatal_bytes,
};

/// A revision-range or ref-selector input collected from command arguments.
pub enum RevInput<'a> {
    Range {
        spec: &'a [u8],
        negated: bool,
    },
    All {
        negated: bool,
    },
    Branches {
        pattern: Option<&'a [u8]>,
        negated: bool,
    },
    Tags {
        pattern: Option<&'a [u8]>,
        negated: bool,
    },
    Remotes {
        pattern: Option<&'a [u8]>,
        negated: bool,
    },
}

/// Accumulated walk options and revision inputs shared by `rev-list` and `log`.
#[derive(Default)]
pub struct WalkCliState<'a> {
    pub walk: WalkOptions,
    pub parents: bool,
    pub abbrev_commit: bool,
    pub no_abbrev: bool,
    pub abbrev_len: Option<usize>,
    pub inputs: Vec<RevInput<'a>>,
    pub has_ref_selector: bool,
    pub negated: bool,
}

/// Attempts to parse a walk option shared by `rev-list` and `log` at `args[idx]`.
///
/// Returns `None` if `args[idx]` is not one of the shared walk options.
/// On match, returns `Ok(extra)` where `extra` (`0` or `1`) is the number of
/// following argument elements consumed, or `Err(code)` with the exit status.
pub fn try_parse_walk_flag<'a>(
    state: &mut WalkCliState<'a>,
    args: &'a [OsString],
    idx: usize,
    stderr: &mut dyn Write,
) -> Option<Result<usize, u8>> {
    let arg = args[idx].as_encoded_bytes();

    if let Some(val) = arg.strip_prefix(b"--max-count=") {
        return Some(parse_count(val, stderr).map(|n| {
            state.walk.max_count = n;
            0
        }));
    }
    if arg == b"--max-count" {
        let Some(next) = args.get(idx + 1) else {
            return Some(Err(fatal_bytes(
                stderr,
                b"Option '--max-count' requires a value",
            )));
        };
        return Some(parse_count(next.as_encoded_bytes(), stderr).map(|n| {
            state.walk.max_count = n;
            1
        }));
    }
    if arg == b"-n" {
        let Some(next) = args.get(idx + 1) else {
            let _ = stderr.write_all(b"error: -n requires an argument\n");
            return Some(Err(FATAL));
        };
        return Some(parse_count(next.as_encoded_bytes(), stderr).map(|n| {
            state.walk.max_count = n;
            1
        }));
    }
    if let Some(val) = arg.strip_prefix(b"-n") {
        return Some(parse_count(val, stderr).map(|n| {
            state.walk.max_count = n;
            0
        }));
    }
    if arg.starts_with(b"-") && arg.len() >= 2 && arg[1..].iter().all(u8::is_ascii_digit) {
        return Some(parse_count(&arg[1..], stderr).map(|n| {
            state.walk.max_count = n;
            0
        }));
    }
    if let Some(val) = arg.strip_prefix(b"--skip=") {
        return Some(parse_count(val, stderr).map(|n| {
            state.walk.skip = n;
            0
        }));
    }
    if arg == b"--skip" {
        let Some(next) = args.get(idx + 1) else {
            return Some(Err(fatal_bytes(
                stderr,
                b"Option '--skip' requires a value",
            )));
        };
        return Some(parse_count(next.as_encoded_bytes(), stderr).map(|n| {
            state.walk.skip = n;
            1
        }));
    }
    if let Some(val) = arg.strip_prefix(b"--abbrev=") {
        state.abbrev_len = Some(parse_abbrev_len(val));
        state.no_abbrev = false;
        return Some(Ok(0));
    }
    if arg == b"--abbrev" {
        state.abbrev_len = Some(DEFAULT_ABBREV_LEN);
        state.no_abbrev = false;
        return Some(Ok(0));
    }
    if arg == b"--no-abbrev" {
        state.no_abbrev = true;
        state.abbrev_commit = false;
        return Some(Ok(0));
    }
    if arg == b"--abbrev-commit" {
        state.abbrev_commit = true;
        return Some(Ok(0));
    }
    if arg == b"--all" {
        state.has_ref_selector = true;
        state.inputs.push(RevInput::All {
            negated: state.negated,
        });
        return Some(Ok(0));
    }
    if arg == b"--branches" {
        state.has_ref_selector = true;
        state.inputs.push(RevInput::Branches {
            pattern: None,
            negated: state.negated,
        });
        return Some(Ok(0));
    }
    if let Some(pat) = arg.strip_prefix(b"--branches=") {
        state.has_ref_selector = true;
        state.inputs.push(RevInput::Branches {
            pattern: Some(pat),
            negated: state.negated,
        });
        return Some(Ok(0));
    }
    if arg == b"--tags" {
        state.has_ref_selector = true;
        state.inputs.push(RevInput::Tags {
            pattern: None,
            negated: state.negated,
        });
        return Some(Ok(0));
    }
    if let Some(pat) = arg.strip_prefix(b"--tags=") {
        state.has_ref_selector = true;
        state.inputs.push(RevInput::Tags {
            pattern: Some(pat),
            negated: state.negated,
        });
        return Some(Ok(0));
    }
    if arg == b"--remotes" {
        state.has_ref_selector = true;
        state.inputs.push(RevInput::Remotes {
            pattern: None,
            negated: state.negated,
        });
        return Some(Ok(0));
    }
    if let Some(pat) = arg.strip_prefix(b"--remotes=") {
        state.has_ref_selector = true;
        state.inputs.push(RevInput::Remotes {
            pattern: Some(pat),
            negated: state.negated,
        });
        return Some(Ok(0));
    }
    if arg == b"--not" {
        state.negated = !state.negated;
        return Some(Ok(0));
    }
    if arg == b"--reverse" {
        state.walk.reverse = true;
        return Some(Ok(0));
    }
    if arg == b"--first-parent" {
        state.walk.first_parent = true;
        return Some(Ok(0));
    }
    if arg == b"--merges" {
        state.walk.merges_only = true;
        return Some(Ok(0));
    }
    if arg == b"--no-merges" {
        state.walk.no_merges = true;
        return Some(Ok(0));
    }
    if arg == b"--topo-order" {
        state.walk.order = WalkOrder::Topo;
        return Some(Ok(0));
    }
    if arg == b"--date-order" {
        state.walk.order = WalkOrder::Date;
        return Some(Ok(0));
    }
    if arg == b"--author-date-order" {
        state.walk.order = WalkOrder::AuthorDate;
        return Some(Ok(0));
    }
    if arg == b"--parents" {
        state.parents = true;
        return Some(Ok(0));
    }
    if arg == b"--boundary" {
        state.walk.boundary = true;
        return Some(Ok(0));
    }
    if arg == b"--ancestry-path" {
        state.walk.ancestry_path = true;
        return Some(Ok(0));
    }

    None
}

/// The tips of a walk.
#[derive(Default)]
pub struct Tips {
    /// Both kinds with the name each was given by, in the order git reads
    /// them: the first to name a commit gives it its name.
    pub named: Vec<NamedTip>,
}

/// A tip and what named it.
pub struct NamedTip {
    pub oid: ObjectId,
    pub name: Vec<u8>,
    /// Left out of the walk, with what it reaches.
    pub excluded: bool,
    /// The left side of `a...b`.
    pub left: bool,
}

impl Tips {
    /// The tips as the walk takes them, in the order they were named.
    pub fn walk_tips(&self) -> Vec<WalkTip> {
        self.named
            .iter()
            .map(|tip| WalkTip {
                oid: tip.oid,
                excluded: tip.excluded,
                left: tip.left,
            })
            .collect()
    }

    /// Whether git reads the shallow file before it walks these: where they
    /// name anything, a commit or not, and to sort topologically even where
    /// they do not.
    pub fn reads_shallow_file(&self, order: WalkOrder) -> bool {
        !self.named.is_empty() || order != WalkOrder::Default
    }

    fn push(&mut self, oid: ObjectId, excluded: bool, name: &[u8], left: bool) {
        self.named.push(NamedTip {
            oid,
            name: name.to_vec(),
            excluded,
            left,
        });
    }
}

/// Resolves all parsed [`RevInput`] entries into the tips of a walk.
pub fn collect_tips(
    inputs: &[RevInput<'_>],
    repo: &Repository,
    store: &RefStore,
    odb: &Odb,
    stderr: &mut dyn Write,
) -> Result<Tips, u8> {
    let mut tips = Tips::default();

    for input in inputs {
        match input {
            RevInput::Range { spec, negated } => {
                let entries = match resolve_range_with_cwd(odb, store, repo.prefix(), spec) {
                    Ok(mut entries) => {
                        // git reads merge bases first, then the left side, which
                        // orders commits of one timestamp and names them.
                        entries.sort_by_key(|entry| (!entry.excluded, !entry.symmetric_left));
                        entries
                    }
                    Err(err) => return Err(report_rev_error(spec, repo, odb, &err, stderr)),
                };
                for entry in entries {
                    let excluded = entry.excluded ^ *negated;
                    tips.push(entry.oid, excluded, &entry.name, entry.symmetric_left);
                }
            }
            RevInput::All { negated } => {
                add_matching_refs(store, None, None, *negated, &mut tips, stderr)?;
                match store.resolve(b"HEAD") {
                    Ok(Some(head)) => tips.push(head.oid, *negated, b"HEAD", false),
                    Ok(None) => {}
                    Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
                }
            }
            RevInput::Branches { pattern, negated } => {
                add_matching_refs(
                    store,
                    Some(b"refs/heads/"),
                    *pattern,
                    *negated,
                    &mut tips,
                    stderr,
                )?;
            }
            RevInput::Tags { pattern, negated } => {
                add_matching_refs(
                    store,
                    Some(b"refs/tags/"),
                    *pattern,
                    *negated,
                    &mut tips,
                    stderr,
                )?;
            }
            RevInput::Remotes { pattern, negated } => {
                add_matching_refs(
                    store,
                    Some(b"refs/remotes/"),
                    *pattern,
                    *negated,
                    &mut tips,
                    stderr,
                )?;
            }
        }
    }

    Ok(tips)
}

fn matches_ref_glob(short_ref: &[u8], pattern: &[u8]) -> bool {
    let flags = WildmatchFlags {
        pathname: false,
        ..WildmatchFlags::default()
    };
    let has_glob = pattern
        .iter()
        .any(|&b| matches!(b, b'*' | b'?' | b'[' | b'\\'));
    if has_glob {
        return wildmatch(pattern, short_ref, flags);
    }
    let expanded = [pattern, b"/*"].concat();
    wildmatch(&expanded, short_ref, flags)
}

fn add_matching_refs(
    store: &RefStore,
    prefix: Option<&[u8]>,
    pattern: Option<&[u8]>,
    negated: bool,
    tips: &mut Tips,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    let refs = store
        .iter_refs()
        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;

    for reference in refs {
        let mut name = reference.name.as_slice();
        if let Some(pfx) = prefix {
            let Some(short) = reference.name.strip_prefix(pfx) else {
                continue;
            };
            if let Some(pat) = pattern
                && !matches_ref_glob(short, pat)
            {
                continue;
            }
            name = short;
        }
        let oid = match reference.target {
            RefTarget::Direct(oid) => oid,
            RefTarget::Symbolic(_) => match store.resolve(&reference.name) {
                Ok(Some(resolved)) => resolved.oid,
                Ok(None) => continue,
                Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
            },
        };
        tips.push(oid, negated, name, false);
    }

    Ok(())
}

/// Emits git's diagnostic for a failed revision or range lookup and returns
/// [`crate::FATAL`].
pub fn report_rev_error(
    arg: &[u8],
    repo: &Repository,
    odb: &Odb,
    err: &RevisionError,
    stderr: &mut dyn Write,
) -> u8 {
    match err {
        RevisionError::Odb(OdbError::Shallow(err)) => {
            fatal_bytes(stderr, err.to_string().as_bytes())
        }
        RevisionError::PathOutsideWorktree(raw_path) => {
            let msg = format_path_outside_worktree(repo, raw_path);
            fatal_bytes(stderr, &msg)
        }
        RevisionError::ReflogOutOfRange { refname, count, .. } => {
            let msg = format_reflog_out_of_range(arg, refname, *count);
            fatal_bytes(stderr, &msg)
        }
        RevisionError::AmbiguousObjectId { prefix, candidates } => {
            report_ambiguous_oid(odb, repo, prefix, candidates, stderr);
            ambiguous_argument_fatal(arg, stderr)
        }
        RevisionError::InvalidObjectType {
            expected, actual, ..
        } => {
            report_invalid_object_type(arg, expected, *actual, stderr);
            ambiguous_argument_fatal(arg, stderr)
        }
        RevisionError::PathNotFound(raw_path) | RevisionError::PathNotATree(raw_path) => {
            let msg = format_tree_path_not_found(repo, arg, raw_path);
            fatal_bytes(stderr, &msg)
        }
        _ => ambiguous_argument_fatal(arg, stderr),
    }
}

/// Emits `fatal: your current branch '<branch>' does not have any commits yet`
/// when `HEAD` is unborn and no explicit revision was given.
pub fn unborn_head_fatal(store: &RefStore, stderr: &mut dyn Write) -> u8 {
    let branch = match store.read_raw(b"HEAD") {
        Ok(Some(Reference {
            target: RefTarget::Symbolic(target),
            ..
        })) => target
            .strip_prefix(b"refs/heads/")
            .unwrap_or(&target)
            .to_vec(),
        _ => b"HEAD".to_vec(),
    };
    let msg = [
        b"your current branch '",
        branch.as_slice(),
        b"' does not have any commits yet",
    ]
    .concat();
    fatal_bytes(stderr, &msg)
}

pub fn parse_count(raw: &[u8], stderr: &mut dyn Write) -> Result<Option<usize>, u8> {
    let Ok(text) = std::str::from_utf8(raw) else {
        return Err(fatal_bytes(
            stderr,
            &[b"'", raw, b"': not an integer"].concat(),
        ));
    };
    let Ok(n) = text.parse::<i64>() else {
        return Err(fatal_bytes(
            stderr,
            &[b"'", raw, b"': not an integer"].concat(),
        ));
    };
    if n < 0 {
        Ok(None)
    } else {
        Ok(Some(usize::try_from(n).unwrap_or(usize::MAX)))
    }
}

/// Parses `--abbrev=<n>` values (`<= 0` clamps to `MIN_ABBREV_LEN`).
pub fn parse_abbrev_len(raw: &[u8]) -> usize {
    let Some(text) = std::str::from_utf8(raw).ok() else {
        return DEFAULT_ABBREV_LEN;
    };
    let Ok(n) = text.parse::<i64>() else {
        return DEFAULT_ABBREV_LEN;
    };
    if n <= 0 {
        MIN_ABBREV_LEN
    } else {
        usize::try_from(n).unwrap_or(usize::MAX).max(MIN_ABBREV_LEN)
    }
}
