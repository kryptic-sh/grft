//! `git rev-list`: walk and list commit objects in reverse chronological or
//! topological order with range, filter, and formatting options.

use std::ffi::OsString;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::object::ObjectType;
use grft_core::odb::Odb;
use grft_core::revision::walk_commits_marked;

use crate::pretty::commit_subject;
use crate::rev_diag::format_odb_oid;
use crate::walk_cli::{
    RevInput,
    WalkCliState,
    collect_tips,
    try_parse_walk_flag,
};
use crate::{
    Context,
    FATAL,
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

struct Options<'a> {
    walk: WalkCliState<'a>,
    count: bool,
    oneline: bool,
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

    if opts.walk.inputs.is_empty() && !opts.walk.has_ref_selector {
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

    let tips = match collect_tips(&opts.walk.inputs, &repo, &store, &odb, stderr) {
        Ok(tips) => tips,
        Err(code) => return code,
    };

    // git reads the shallow file once the arguments resolve, if they name
    // anything.
    if tips.reads_shallow_file(opts.walk.walk.order)
        && let Err(err) = odb.check_history()
    {
        return fatal_bytes(stderr, err.to_string().as_bytes());
    }

    let walked = walk_commits_marked(&odb, &tips.walk_tips(), &opts.walk.walk);
    let commits = match walked {
        Ok((commits, _)) => commits,
        Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
    };

    if opts.count {
        let _ = writeln!(stdout, "{}", commits.len());
        return 0;
    }

    let use_abbrev = !opts.walk.no_abbrev && (opts.walk.abbrev_commit || opts.oneline);
    let min_abbrev = if use_abbrev {
        opts.walk.abbrev_len.or_else(|| repo.abbrev())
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
        if opts.walk.parents {
            for parent in &commit.parents {
                let _ = write!(stdout, " {parent}");
            }
        }
        if opts.oneline {
            let subject = match read_commit_subject(&odb, commit.oid) {
                Ok(s) => s,
                Err(err) => return fatal_bytes(stderr, err.as_bytes()),
            };
            let _ = stdout.write_all(b" ");
            let _ = stdout.write_all(&subject);
        }
        let _ = stdout.write_all(b"\n");
    }

    0
}

fn read_commit_subject(odb: &Odb, oid: ObjectId) -> Result<Vec<u8>, String> {
    let obj = odb.read_object(&oid).map_err(|e| e.to_string())?;
    if obj.kind != ObjectType::Commit {
        return Err(format!("object {oid} is a {}, not a commit", obj.kind));
    }
    let commit = odb
        .parse_commit(&oid, &obj.data)
        .map_err(|e| e.to_string())?;
    Ok(commit_subject(commit.message))
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut walk = WalkCliState::default();
    let mut count = false;
    let mut oneline = false;
    let mut first_pathspec = None;
    let mut i = 0usize;

    while i < args.len() {
        let arg = args[i].as_encoded_bytes();
        if arg == b"--" {
            if i + 1 < args.len() {
                first_pathspec = Some(args[i + 1].as_encoded_bytes());
            }
            break;
        }

        if arg == b"-h" {
            return ParseOutcome::Help;
        }

        if !arg.starts_with(b"-") || arg == b"-" {
            walk.inputs.push(RevInput::Range {
                spec: arg,
                negated: walk.negated,
            });
            i += 1;
            continue;
        }

        if NOT_YET_EXACT.contains(&arg) || NOT_YET_PREFIXES.iter().any(|p| arg.starts_with(p)) {
            return ParseOutcome::NotImplemented(arg);
        }

        if let Some(res) = try_parse_walk_flag(&mut walk, args, i, stderr) {
            match res {
                Ok(extra) => {
                    i += 1 + extra;
                    continue;
                }
                Err(code) => return ParseOutcome::Exit(code),
            }
        }

        if arg == b"--oneline" {
            oneline = true;
            walk.abbrev_commit = true;
        } else if arg == b"--count" {
            count = true;
        } else {
            return ParseOutcome::UsageError;
        }

        i += 1;
    }

    ParseOutcome::Run(Options {
        walk,
        count,
        oneline,
        first_pathspec,
    })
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
