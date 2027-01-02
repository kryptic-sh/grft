//! `git log`: show commit logs with pretty formats, date formatting, and
//! history walk options.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::object::{
    Commit,
    ObjectType,
};
use grft_core::revision::{
    WalkTip,
    walk_commits_marked,
};

use crate::pretty::{
    Clock,
    CommitView,
    DateModeParse,
    Decoration,
    FormatOptions,
    PrettyFormat,
    PrettyParse,
    format_commit,
    load_decorations,
    parse_date_mode,
    parse_pretty,
    terminal_columns,
    unrecognized_argument_fatal,
};
use crate::walk_cli::{
    NamedTip,
    RevInput,
    Tips,
    WalkCliState,
    collect_tips,
    try_parse_walk_flag,
    unborn_head_fatal,
};
use crate::{
    Context,
    FATAL,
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
        "--first-parent",
        "--merges",
        "--no-merges",
        "--topo-order",
        "--date-order",
        "--author-date-order",
        "--parents",
        "--boundary",
        "--ancestry-path",
        "--abbrev-commit",
        "--no-abbrev-commit",
        "--abbrev",
        "--no-abbrev",
        "--oneline",
        "--pretty",
        "--format",
        "--date",
        "--no-decorate",
    ]
    .into_iter()
}

const NOT_YET_EXACT: &[&[u8]] = &[
    b"-p",
    b"--patch",
    b"-u",
    b"--stat",
    b"--numstat",
    b"--shortstat",
    b"--summary",
    b"--name-only",
    b"--name-status",
    b"--graph",
    b"--decorate",
    b"--follow",
    b"--cc",
    b"-c",
    b"-m",
    b"--raw",
    b"-S",
    b"-G",
    b"--pickaxe-all",
    b"--pickaxe-regex",
    b"--color",
    b"--no-color",
    b"--relative-date",
    b"--source",
    b"--notes",
    b"--no-notes",
    b"--show-signature",
    b"--stdin",
    b"--children",
    b"--left-right",
    b"--cherry-pick",
    b"--cherry-mark",
    b"--cherry",
    b"--simplify-by-decoration",
    b"--full-history",
    b"--dense",
    b"--sparse",
    b"--simplify-merges",
    b"--bisect",
    b"--walk-reflogs",
    b"-g",
    b"-L",
    b"--help",
    b"--grep",
    b"--author",
    b"--committer",
    b"--since",
    b"--after",
    b"--until",
    b"--before",
    b"--max-age",
    b"--min-age",
    b"--min-parents",
    b"--max-parents",
    b"--exclude",
    b"--glob",
    b"--full-diff",
];

const NOT_YET_PREFIXES: &[&[u8]] = &[
    b"--decorate=",
    b"--grep=",
    b"--author=",
    b"--committer=",
    b"--since=",
    b"--after=",
    b"--until=",
    b"--before=",
    b"--max-age=",
    b"--min-age=",
    b"--min-parents=",
    b"--max-parents=",
    b"--diff-filter=",
    b"--color=",
    b"--exclude=",
    b"--glob=",
    b"-S",
    b"-G",
    b"-L",
];

struct Options<'a> {
    walk: WalkCliState<'a>,
    format: FormatOptions,
    first_pathspec: Option<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git log <args>`.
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

    let mut opts = match parse_args(args, terminal_columns(&cx.env), stderr) {
        ParseOutcome::Run(opts) => opts,
        ParseOutcome::Help => {
            write_usage(stdout);
            return 0;
        }
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"log ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    opts.format.clock = Clock::from_env(&cx.env);
    if let Some(asked) = opts.format.refused() {
        let what = [b"log ", asked.as_slice()].concat();
        return not_implemented(stderr, Some(&what));
    }

    if let Some(pathspec) = opts.first_pathspec {
        let what = [b"log ", pathspec].concat();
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

    let tips = if opts.walk.inputs.is_empty() && !opts.walk.has_ref_selector {
        match store.resolve(b"HEAD") {
            Ok(Some(head)) => Tips {
                positive: vec![head.oid],
                negative: Vec::new(),
                named: vec![NamedTip {
                    oid: head.oid,
                    name: b"HEAD".to_vec(),
                    left: false,
                }],
            },
            Ok(None) => return unborn_head_fatal(&store, stderr),
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        }
    } else {
        match collect_tips(&opts.walk.inputs, &repo, &store, &odb, stderr) {
            Ok(tips) => tips,
            Err(code) => return code,
        }
    };

    let marked: Vec<WalkTip> = if opts.format.pretty.needs_marks() {
        tips.named
            .iter()
            .map(|tip| WalkTip {
                oid: tip.oid,
                left: tip.left,
            })
            .collect()
    } else {
        Vec::new()
    };
    let walked = walk_commits_marked(
        &odb,
        &tips.positive,
        &tips.negative,
        &opts.walk.walk,
        &marked,
    );
    let (commits, marks) = match walked {
        Ok(walked) => walked,
        Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
    };

    opts.format.abbrev_commit = opts.walk.abbrev_commit;
    opts.format.no_abbrev = opts.walk.no_abbrev;
    opts.format.abbrev_len = opts.walk.abbrev_len;
    opts.format.parents = opts.walk.parents;

    let decorations: HashMap<ObjectId, Vec<Decoration>> = if opts.format.pretty.needs_decorations()
    {
        match load_decorations(&store, &odb) {
            Ok(map) => map,
            Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
        }
    } else {
        HashMap::new()
    };

    let repo_abbrev = repo.abbrev();
    let empty_decs: &[Decoration] = &[];
    let mut buf = Vec::new();

    for (idx, walk_commit) in commits.iter().enumerate() {
        let obj = match odb.read_object(&walk_commit.oid) {
            Ok(obj) => obj,
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        };
        if obj.kind != ObjectType::Commit {
            return fatal_bytes(
                stderr,
                format!("object {} is a {}, not a commit", walk_commit.oid, obj.kind).as_bytes(),
            );
        }
        let commit = match Commit::parse(odb.format(), &obj.data) {
            Ok(commit) => commit,
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        };

        if idx > 0 && opts.format.pretty.uses_blank_separator() {
            let _ = stdout.write_all(b"\n");
        }

        buf.clear();
        let decs = decorations
            .get(&walk_commit.oid)
            .map_or(empty_decs, Vec::as_slice);
        let mark = marks.get(&walk_commit.oid);
        let source = mark
            .and_then(|mark| tips.named.get(mark.tip))
            .map(|tip| tip.name.as_slice());
        if let Err(err) = format_commit(
            &odb,
            repo_abbrev,
            &CommitView {
                oid: &walk_commit.oid,
                commit: &commit,
                boundary: walk_commit.boundary,
                decorations: decs,
                source,
                left: mark.is_some_and(|mark| mark.left),
            },
            &opts.format,
            &mut buf,
        ) {
            return err.report(stderr);
        }
        let _ = stdout.write_all(&buf);
    }

    0
}

fn parse_args<'a>(args: &'a [OsString], columns: i32, stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut walk = WalkCliState::default();
    let mut format = FormatOptions::default();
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

        if arg == b"--no-abbrev-commit" {
            walk.abbrev_commit = false;
        } else if arg == b"--oneline" {
            format.pretty = PrettyFormat::Oneline;
            walk.abbrev_commit = true;
        } else if arg == b"--pretty" {
            format.pretty = PrettyFormat::Medium;
        } else if let Some(val) = arg
            .strip_prefix(b"--pretty=")
            .or_else(|| arg.strip_prefix(b"--format="))
        {
            match parse_pretty(val, columns) {
                PrettyParse::Ok(pretty) => format.pretty = pretty,
                PrettyParse::NotImplemented => return ParseOutcome::NotImplemented(arg),
                PrettyParse::Invalid => {
                    return ParseOutcome::Exit(fatal_bytes(
                        stderr,
                        &[b"invalid --pretty format: ", val].concat(),
                    ));
                }
            }
        } else if let Some(val) = arg.strip_prefix(b"--date=") {
            match parse_date_mode(val) {
                DateModeParse::Ok(mode) => format.date_mode = Some(mode),
                DateModeParse::NotImplemented => return ParseOutcome::NotImplemented(arg),
                DateModeParse::Unknown => {
                    return ParseOutcome::Exit(fatal_bytes(
                        stderr,
                        &[b"unknown date format ", val].concat(),
                    ));
                }
            }
        } else if arg == b"--date" {
            let Some(next) = args.get(i + 1) else {
                return ParseOutcome::Exit(fatal_bytes(
                    stderr,
                    b"Option '--date' requires a value",
                ));
            };
            i += 1;
            let val = next.as_encoded_bytes();
            match parse_date_mode(val) {
                DateModeParse::Ok(mode) => format.date_mode = Some(mode),
                DateModeParse::NotImplemented => return ParseOutcome::NotImplemented(arg),
                DateModeParse::Unknown => {
                    return ParseOutcome::Exit(fatal_bytes(
                        stderr,
                        &[b"unknown date format ", val].concat(),
                    ));
                }
            }
        } else if arg == b"--no-decorate" {
            // Non-TTY default already omits decorations unless requested.
        } else {
            return ParseOutcome::Exit(unrecognized_argument_fatal(arg, stderr));
        }

        i += 1;
    }

    ParseOutcome::Run(Options {
        walk,
        format,
        first_pathspec,
    })
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git log [<options>] [<revision-range>] [[--] <path>...]
   or: git show [<options>] <object>...

    -n, --max-count <n>   limit the number of commits to output
    --skip <n>            skip number of commits before starting to show output
    --reverse             output the commits in reverse order
    --topo-order          show commits in topological order
    --date-order          show commits in commit timestamp order
    --author-date-order   show commits in author timestamp order
    --first-parent        follow only the first parent commit upon seeing a merge
    --merges              print only merge commits
    --no-merges           do not print commits with more than one parent
    --all                 pretend as if all the refs in refs/ are listed
    --branches[=<pattern>]
                          pretend as if all the branches are listed
    --tags[=<pattern>]    pretend as if all the tags are listed
    --remotes[=<pattern>]
                          pretend as if all the remotes are listed
    --not                 reverses the meaning of the ^ prefix
    --parents             print also the parents of the commit
    --boundary            output excluded boundary commits
    --ancestry-path       limit to commits directly on the ancestry chain
    --oneline             shorthand for --pretty=oneline --abbrev-commit
    --pretty[=<format>]   pretty-print the contents of the commit logs
    --format=<format>     pretty-print the contents of the commit logs
    --date=<format>       show dates in a specific format
    --abbrev-commit       show only a prefix of the full object name
    --no-abbrev-commit    show the full object name
    --abbrev[=<n>]        use <n> digits to display object names
    --no-abbrev           do not abbreviate object names
    --no-decorate         do not decorate commits
"
    );
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn non_utf8_unknown_option_is_fatal_unrecognized_argument() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let args = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&args, 80, &mut err),
            ParseOutcome::Exit(FATAL)
        ));
        assert_eq!(err, b"fatal: unrecognized argument: --\xffbad\n");
    }
}
