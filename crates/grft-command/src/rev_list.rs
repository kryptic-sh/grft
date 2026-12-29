//! `git rev-list`: walk and list commit objects in reverse chronological or
//! topological order with range, filter, and formatting options.

use std::ffi::OsString;
use std::io::Write;

use grft_core::config::wildmatch::{
    Flags as WildmatchFlags,
    wildmatch,
};
use grft_core::hash::ObjectId;
use grft_core::object::{
    Commit,
    ObjectType,
};
use grft_core::odb::Odb;
use grft_core::refs::{
    RefStore,
    RefTarget,
};
use grft_core::repo::Repository;
use grft_core::revision::{
    RevisionError,
    WalkOptions,
    WalkOrder,
    resolve_range_with_cwd,
    walk_commits,
};

use crate::rev_diag::{
    ambiguous_argument_fatal,
    format_odb_oid,
    format_path_outside_worktree,
    format_reflog_out_of_range,
    format_tree_path_not_found,
    report_ambiguous_oid,
    report_invalid_object_type,
};
use crate::{
    Context,
    DEFAULT_ABBREV_LEN,
    FATAL,
    MIN_ABBREV_LEN,
    USAGE,
    fatal_bytes,
    not_implemented,
    open_odb,
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    [
        "--all",
        "--branches",
        "--tags",
        "--remotes",
        "--not",
        "-n",
        "--max-count",
        "--skip",
        "--reverse",
        "--count",
        "--first-parent",
        "--merges",
        "--no-merges",
        "--topo-order",
        "--date-order",
        "--author-date-order",
        "--parents",
        "--boundary",
        "--abbrev-commit",
        "--abbrev",
        "--no-abbrev",
        "--oneline",
        "--ancestry-path",
    ]
    .into_iter()
}

const NOT_YET_EXACT: &[&[u8]] = &[
    b"--objects",
    b"--objects-edge",
    b"--objects-edge-aggressive",
    b"--bisect",
    b"--bisect-vars",
    b"--bisect-all",
    b"--children",
    b"--left-right",
    b"--graph",
    b"--header",
    b"--pretty",
    b"--stdin",
    b"--quiet",
    b"-q",
    b"--disk-usage",
    b"--unpacked",
    b"-z",
    b"--remove-empty",
    b"--sparse",
    b"--full-history",
    b"--dense",
    b"--simplify-merges",
    b"--simplify-by-decoration",
    b"--date-order=none",
    b"--help",
];

const NOT_YET_PREFIXES: &[&[u8]] = &[
    b"--pretty=",
    b"--format=",
    b"--grep=",
    b"--author=",
    b"--committer=",
    b"--since=",
    b"--after=",
    b"--before=",
    b"--until=",
    b"--max-age=",
    b"--min-age=",
    b"--min-parents=",
    b"--max-parents=",
    b"--disk-usage=",
    b"--ancestry-path=",
    b"--exclude=",
    b"--exclude-hidden=",
    b"--glob=",
];

enum RevInput<'a> {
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

struct Options<'a> {
    walk: WalkOptions,
    count: bool,
    parents: bool,
    oneline: bool,
    abbrev_commit: bool,
    no_abbrev: bool,
    abbrev_len: Option<usize>,
    inputs: Vec<RevInput<'a>>,
    has_ref_selector: bool,
    first_pathspec: Option<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    UsageError,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git rev-list <args>`.
pub fn run(args: &[OsString], cx: &Context, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    if args.len() == 1 && args[0].as_encoded_bytes() == b"-h" {
        write_usage(stdout);
        return 0;
    }

    let found = match crate::setup(cx, true, stderr) {
        Ok(found) => found,
        Err(e) => return fatal_bytes(stderr, e.to_string().as_bytes()),
    };
    let _ = stderr.write_all(&found.report());
    let Ok(repo) = found.result else {
        return FATAL;
    };

    let opts = match parse_args(args, stderr) {
        ParseOutcome::Run(opts) => opts,
        ParseOutcome::Help => {
            write_usage(stdout);
            return 0;
        }
        ParseOutcome::UsageError => {
            write_usage(stderr);
            return USAGE;
        }
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"rev-list ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    if opts.inputs.is_empty() && !opts.has_ref_selector {
        write_usage(stderr);
        return USAGE;
    }
    if let Some(pathspec) = opts.first_pathspec {
        let what = [b"rev-list ", pathspec].concat();
        return not_implemented(stderr, Some(&what));
    }

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };
    let odb = match open_odb(&repo, &cx.env) {
        Ok(odb) => odb,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    let (positive, negative) = match collect_tips(&opts.inputs, &repo, &store, &odb, stderr) {
        Ok(tips) => tips,
        Err(code) => return code,
    };

    let commits = match walk_commits(&odb, &positive, &negative, &opts.walk) {
        Ok(commits) => commits,
        Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
    };

    if opts.count {
        let _ = writeln!(stdout, "{}", commits.len());
        return 0;
    }

    let use_abbrev = !opts.no_abbrev && (opts.abbrev_commit || opts.oneline);
    let min_abbrev = if use_abbrev {
        opts.abbrev_len.or_else(|| repo.abbrev())
    } else {
        None
    };

    for commit in &commits {
        if commit.boundary {
            let _ = stdout.write_all(b"-");
        }
        let oid_str = match format_odb_oid(&odb, &commit.oid, min_abbrev) {
            Ok(s) => s,
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        };
        let _ = stdout.write_all(oid_str.as_bytes());
        if opts.parents {
            for parent in &commit.parents {
                let _ = write!(stdout, " {parent}");
            }
        }
        if opts.oneline {
            let subject = match read_commit_subject(&odb, commit.oid) {
                Ok(s) => s,
                Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
            };
            let _ = stdout.write_all(b" ");
            let _ = stdout.write_all(&subject);
        }
        let _ = stdout.write_all(b"\n");
    }

    0
}

fn read_commit_subject(odb: &Odb, oid: ObjectId) -> Result<Vec<u8>, RevisionError> {
    let obj = odb.read_object(&oid)?;
    if obj.kind != ObjectType::Commit {
        return Err(RevisionError::InvalidObjectType {
            oid,
            expected: "commit",
            actual: obj.kind,
        });
    }
    let commit = Commit::parse(odb.format(), &obj.data)?;
    let mut lines = commit
        .message
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .skip_while(|l| l.is_empty());
    let mut subject = Vec::new();
    for line in &mut lines {
        if line.is_empty() {
            break;
        }
        if !subject.is_empty() {
            subject.push(b' ');
        }
        subject.extend_from_slice(line);
    }
    Ok(subject)
}

fn collect_tips(
    inputs: &[RevInput<'_>],
    repo: &Repository,
    store: &RefStore,
    odb: &Odb,
    stderr: &mut dyn Write,
) -> Result<(Vec<ObjectId>, Vec<ObjectId>), u8> {
    let mut positive = Vec::new();
    let mut negative = Vec::new();

    for input in inputs {
        match input {
            RevInput::Range { spec, negated } => {
                let entries = match resolve_range_with_cwd(odb, store, repo.prefix(), spec) {
                    Ok(entries) => entries,
                    Err(err) => return Err(report_rev_error(spec, repo, odb, &err, stderr)),
                };
                for entry in entries {
                    let is_neg = entry.excluded ^ *negated;
                    if is_neg {
                        negative.push(entry.oid);
                    } else {
                        positive.push(entry.oid);
                    }
                }
            }
            RevInput::All { negated } => {
                add_matching_refs(
                    store,
                    None,
                    None,
                    *negated,
                    &mut positive,
                    &mut negative,
                    stderr,
                )?;
                match store.resolve(b"HEAD") {
                    Ok(Some(head)) => {
                        if *negated {
                            negative.push(head.oid);
                        } else {
                            positive.push(head.oid);
                        }
                    }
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
                    &mut positive,
                    &mut negative,
                    stderr,
                )?;
            }
            RevInput::Tags { pattern, negated } => {
                add_matching_refs(
                    store,
                    Some(b"refs/tags/"),
                    *pattern,
                    *negated,
                    &mut positive,
                    &mut negative,
                    stderr,
                )?;
            }
            RevInput::Remotes { pattern, negated } => {
                add_matching_refs(
                    store,
                    Some(b"refs/remotes/"),
                    *pattern,
                    *negated,
                    &mut positive,
                    &mut negative,
                    stderr,
                )?;
            }
        }
    }

    Ok((positive, negative))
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
    positive: &mut Vec<ObjectId>,
    negative: &mut Vec<ObjectId>,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    let refs = store
        .iter_refs()
        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;

    for reference in refs {
        if let Some(pfx) = prefix {
            let Some(short) = reference.name.strip_prefix(pfx) else {
                continue;
            };
            if let Some(pat) = pattern
                && !matches_ref_glob(short, pat)
            {
                continue;
            }
        }
        let oid = match reference.target {
            RefTarget::Direct(oid) => oid,
            RefTarget::Symbolic(_) => match store.resolve(&reference.name) {
                Ok(Some(resolved)) => resolved.oid,
                Ok(None) => continue,
                Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
            },
        };
        if negated {
            negative.push(oid);
        } else {
            positive.push(oid);
        }
    }

    Ok(())
}

fn report_rev_error(
    arg: &[u8],
    repo: &Repository,
    odb: &Odb,
    err: &RevisionError,
    stderr: &mut dyn Write,
) -> u8 {
    match err {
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

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        walk: WalkOptions::default(),
        count: false,
        parents: false,
        oneline: false,
        abbrev_commit: false,
        no_abbrev: false,
        abbrev_len: None,
        inputs: Vec::new(),
        has_ref_selector: false,
        first_pathspec: None,
    };
    let mut negated = false;
    let mut i = 0usize;

    while i < args.len() {
        let arg = args[i].as_encoded_bytes();
        if arg == b"--" {
            if i + 1 < args.len() {
                opts.first_pathspec = Some(args[i + 1].as_encoded_bytes());
            }
            break;
        }

        if arg == b"-h" {
            return ParseOutcome::Help;
        }

        if !arg.starts_with(b"-") || arg == b"-" {
            opts.inputs.push(RevInput::Range { spec: arg, negated });
            i += 1;
            continue;
        }

        if NOT_YET_EXACT.contains(&arg) || NOT_YET_PREFIXES.iter().any(|p| arg.starts_with(p)) {
            return ParseOutcome::NotImplemented(arg);
        }

        if let Some(val) = arg.strip_prefix(b"--max-count=") {
            match parse_count(val, stderr) {
                Ok(n) => opts.walk.max_count = n,
                Err(code) => return ParseOutcome::Exit(code),
            }
        } else if arg == b"--max-count" || arg == b"-n" {
            let Some(next) = args.get(i + 1) else {
                return ParseOutcome::UsageError;
            };
            i += 1;
            match parse_count(next.as_encoded_bytes(), stderr) {
                Ok(n) => opts.walk.max_count = n,
                Err(code) => return ParseOutcome::Exit(code),
            }
        } else if let Some(val) = arg.strip_prefix(b"-n") {
            match parse_count(val, stderr) {
                Ok(n) => opts.walk.max_count = n,
                Err(code) => return ParseOutcome::Exit(code),
            }
        } else if arg.len() >= 2 && arg[1..].iter().all(u8::is_ascii_digit) {
            match parse_count(&arg[1..], stderr) {
                Ok(n) => opts.walk.max_count = n,
                Err(code) => return ParseOutcome::Exit(code),
            }
        } else if let Some(val) = arg.strip_prefix(b"--skip=") {
            match parse_count(val, stderr) {
                Ok(n) => opts.walk.skip = n,
                Err(code) => return ParseOutcome::Exit(code),
            }
        } else if arg == b"--skip" {
            let Some(next) = args.get(i + 1) else {
                return ParseOutcome::UsageError;
            };
            i += 1;
            match parse_count(next.as_encoded_bytes(), stderr) {
                Ok(n) => opts.walk.skip = n,
                Err(code) => return ParseOutcome::Exit(code),
            }
        } else if let Some(val) = arg.strip_prefix(b"--abbrev=") {
            let n = parse_abbrev_len(val);
            opts.abbrev_len = Some(n);
            opts.no_abbrev = false;
        } else if arg == b"--abbrev" {
            opts.abbrev_len = Some(DEFAULT_ABBREV_LEN);
            opts.no_abbrev = false;
        } else if arg == b"--no-abbrev" {
            opts.no_abbrev = true;
            opts.abbrev_commit = false;
        } else if arg == b"--abbrev-commit" {
            opts.abbrev_commit = true;
        } else if arg == b"--oneline" {
            opts.oneline = true;
            opts.abbrev_commit = true;
        } else if arg == b"--all" {
            opts.has_ref_selector = true;
            opts.inputs.push(RevInput::All { negated });
        } else if arg == b"--branches" {
            opts.has_ref_selector = true;
            opts.inputs.push(RevInput::Branches {
                pattern: None,
                negated,
            });
        } else if let Some(pat) = arg.strip_prefix(b"--branches=") {
            opts.has_ref_selector = true;
            opts.inputs.push(RevInput::Branches {
                pattern: Some(pat),
                negated,
            });
        } else if arg == b"--tags" {
            opts.has_ref_selector = true;
            opts.inputs.push(RevInput::Tags {
                pattern: None,
                negated,
            });
        } else if let Some(pat) = arg.strip_prefix(b"--tags=") {
            opts.has_ref_selector = true;
            opts.inputs.push(RevInput::Tags {
                pattern: Some(pat),
                negated,
            });
        } else if arg == b"--remotes" {
            opts.has_ref_selector = true;
            opts.inputs.push(RevInput::Remotes {
                pattern: None,
                negated,
            });
        } else if let Some(pat) = arg.strip_prefix(b"--remotes=") {
            opts.has_ref_selector = true;
            opts.inputs.push(RevInput::Remotes {
                pattern: Some(pat),
                negated,
            });
        } else if arg == b"--not" {
            negated = !negated;
        } else if arg == b"--reverse" {
            opts.walk.reverse = true;
        } else if arg == b"--count" {
            opts.count = true;
        } else if arg == b"--first-parent" {
            opts.walk.first_parent = true;
        } else if arg == b"--merges" {
            opts.walk.merges_only = true;
        } else if arg == b"--no-merges" {
            opts.walk.no_merges = true;
        } else if arg == b"--topo-order" {
            opts.walk.order = WalkOrder::Topo;
        } else if arg == b"--date-order" {
            opts.walk.order = WalkOrder::Date;
        } else if arg == b"--author-date-order" {
            opts.walk.order = WalkOrder::AuthorDate;
        } else if arg == b"--parents" {
            opts.parents = true;
        } else if arg == b"--boundary" {
            opts.walk.boundary = true;
        } else if arg == b"--ancestry-path" {
            opts.walk.ancestry_path = true;
        } else {
            return ParseOutcome::UsageError;
        }

        i += 1;
    }

    ParseOutcome::Run(opts)
}

fn parse_count(raw: &[u8], stderr: &mut dyn Write) -> Result<Option<usize>, u8> {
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

fn parse_abbrev_len(raw: &[u8]) -> usize {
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

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git rev-list [<options>] <commit>... [--] [<path>...]

  limiting output:
    --max-count=<n>
    --max-age=<epoch>
    --min-age=<epoch>
    --sparse
    --no-merges
    --min-parents=<n>
    --no-min-parents
    --max-parents=<n>
    --no-max-parents
    --remove-empty
    --all
    --branches
    --tags
    --remotes
    --stdin
    --exclude-hidden=[fetch|receive|uploadpack]
    --quiet
  ordering output:
    --topo-order
    --date-order
    --reverse
  formatting output:
    --parents
    --children
    --objects | --objects-edge
    --disk-usage[=human]
    --unpacked
    --header | --pretty
    --[no-]object-names
    --abbrev=<n> | --no-abbrev
    --abbrev-commit
    --left-right
    --count
    -z
  special purpose:
    --bisect
    --bisect-vars
    --bisect-all
"
    );
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn non_utf8_unknown_option_is_usage_error() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let args = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&args, &mut err),
            ParseOutcome::UsageError
        ));
    }
}
