//! `git show`: show various types of objects (commits, annotated tags, trees,
//! and blobs).

use std::collections::{
    HashMap,
    HashSet,
};
use std::ffi::OsString;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::object::{
    Commit,
    Identity,
    ObjectType,
    Tag,
    Tree,
};
use grft_core::odb::Odb;
use grft_core::refs::RefStore;
use grft_core::repo::Repository;
use grft_core::revision::resolve_single_with_cwd;

use crate::pretty::{
    Clock,
    CommitView,
    DateModeParse,
    Decoration,
    FormatError,
    FormatOptions,
    PrettyFormat,
    PrettyParse,
    format_commit,
    load_decorations,
    parse_date_mode,
    parse_pretty,
    terminal_columns,
    unrecognized_argument_fatal,
    write_date_line,
    write_identity_line,
};
use crate::walk_cli::{
    parse_abbrev_len,
    report_rev_error,
    unborn_head_fatal,
};
use crate::{
    Context,
    DEFAULT_ABBREV_LEN,
    FATAL,
    MAX_TAG_PEEL_DEPTH,
    fatal_bytes,
    not_implemented,
    open_odb,
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    [
        "-s",
        "--no-patch",
        "--oneline",
        "--pretty",
        "--format",
        "--date",
        "--abbrev-commit",
        "--no-abbrev-commit",
        "--abbrev",
        "--no-abbrev",
        "--parents",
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
    b"--raw",
    b"--decorate",
    b"--color",
    b"--no-color",
    b"--cc",
    b"-c",
    b"-m",
    b"--first-parent",
    b"--show-signature",
    b"--notes",
    b"--no-notes",
    b"--help",
];

const NOT_YET_PREFIXES: &[&[u8]] = &[b"--decorate=", b"--color=", b"--diff-filter="];

struct Options<'a> {
    no_patch: bool,
    format: FormatOptions,
    objects: Vec<&'a [u8]>,
    first_pathspec: Option<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

enum ResolvedShow<'a> {
    Blob(Vec<u8>),
    Tree {
        display_name: &'a [u8],
        entries: Vec<(Vec<u8>, bool)>,
    },
    Commit {
        oid: ObjectId,
        raw: Vec<u8>,
    },
    Tag {
        raw: Vec<u8>,
        target: Box<Self>,
    },
}

/// `git show <args>`.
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
            let what = [b"show ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    opts.format.clock = Clock::from_env(&cx.env);
    if let Some(asked) = opts.format.refused() {
        let what = [b"show ", asked.as_slice()].concat();
        return not_implemented(stderr, Some(&what));
    }

    if let Some(pathspec) = opts.first_pathspec {
        let what = [b"show ", pathspec].concat();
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

    let items = match resolve_all_items(&opts, &repo, &store, &odb, stderr) {
        Ok(items) => items,
        Err(code) => return code,
    };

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
    let mut prev_was_non_blob = false;
    let mut shown_commits = HashSet::new();
    let mut buf = Vec::new();

    for (index, item) in items.iter().enumerate() {
        let source = opts.objects.get(index).copied().unwrap_or(b"HEAD");
        if let Err(err) = render_item(
            item,
            source,
            &odb,
            repo_abbrev,
            &decorations,
            &opts.format,
            &mut prev_was_non_blob,
            &mut shown_commits,
            &mut buf,
            stdout,
        ) {
            return err.report(stderr);
        }
    }

    0
}

fn resolve_all_items<'a>(
    opts: &Options<'a>,
    repo: &Repository,
    store: &RefStore,
    odb: &Odb,
    stderr: &mut dyn Write,
) -> Result<Vec<ResolvedShow<'a>>, u8> {
    let mut target_oids: Vec<(&'a [u8], ObjectId)> = Vec::new();
    if opts.objects.is_empty() {
        match store.resolve(b"HEAD") {
            Ok(Some(head)) => target_oids.push((b"HEAD", head.oid)),
            Ok(None) => return Err(unborn_head_fatal(store, stderr)),
            Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
        }
    } else {
        for &arg in &opts.objects {
            let res = resolve_single_with_cwd(odb, store, repo.prefix(), arg)
                .map_err(|err| report_rev_error(arg, repo, odb, &err, stderr))?;
            if res.ref_ambiguous {
                let msg = [b"refname '", arg, b"' is ambiguous."].concat();
                let _ = stderr.write_all(&grft_core::repo::report_line("warning", &msg));
            }
            target_oids.push((arg, res.oid));
        }
    }

    // git reads the shallow file once the arguments resolve, whatever they
    // name.
    odb.check_history()
        .map_err(|err| fatal_bytes(stderr, err.to_string().as_bytes()))?;

    let mut items = Vec::with_capacity(target_oids.len());
    for (arg, oid) in target_oids {
        items.push(resolve_object_tree(
            odb,
            arg,
            oid,
            opts.no_patch,
            0,
            stderr,
        )?);
    }
    Ok(items)
}

fn resolve_object_tree<'a>(
    odb: &Odb,
    display_name: &'a [u8],
    oid: ObjectId,
    no_patch: bool,
    depth: usize,
    stderr: &mut dyn Write,
) -> Result<ResolvedShow<'a>, u8> {
    let obj = odb
        .read_object(&oid)
        .map_err(|err| fatal_bytes(stderr, err.to_string().as_bytes()))?;

    match obj.kind {
        ObjectType::Blob => Ok(ResolvedShow::Blob(obj.data)),
        ObjectType::Tree => {
            let tree = Tree::parse(odb.format(), &obj.data)
                .map_err(|err| fatal_bytes(stderr, err.to_string().as_bytes()))?;
            let entries = tree
                .entries()
                .iter()
                .map(|entry| {
                    (
                        entry.name.to_vec(),
                        entry.mode.object_type() == ObjectType::Tree,
                    )
                })
                .collect();
            Ok(ResolvedShow::Tree {
                display_name,
                entries,
            })
        }
        ObjectType::Commit => {
            let commit = odb
                .parse_commit(&oid, &obj.data)
                .map_err(|err| fatal_bytes(stderr, err.to_string().as_bytes()))?;
            if !no_patch
                && commit_needs_diff(odb, &commit).map_err(|m| fatal_bytes(stderr, m.as_bytes()))?
            {
                return Err(not_implemented(stderr, Some(b"show diff")));
            }
            Ok(ResolvedShow::Commit { oid, raw: obj.data })
        }
        ObjectType::Tag => {
            if depth >= MAX_TAG_PEEL_DEPTH {
                return Err(fatal_bytes(stderr, b"tag peel depth exceeded"));
            }
            let tag = Tag::parse(odb.format(), &obj.data)
                .map_err(|err| fatal_bytes(stderr, err.to_string().as_bytes()))?;
            let target =
                resolve_object_tree(odb, display_name, tag.object, no_patch, depth + 1, stderr)?;
            Ok(ResolvedShow::Tag {
                raw: obj.data,
                target: Box::new(target),
            })
        }
    }
}

/// Returns `true` when `git show` would print a diff or combined-diff
/// separator for `commit` (non-empty root tree, differing parent tree, or
/// merge commit).
fn commit_needs_diff(odb: &Odb, commit: &Commit<'_>) -> Result<bool, String> {
    if commit.parents.len() >= 2 {
        return Ok(true);
    }
    if let Some(&parent_oid) = commit.parents.first() {
        let pobj = odb.read_object(&parent_oid).map_err(|e| e.to_string())?;
        if pobj.kind != ObjectType::Commit {
            return Err(format!(
                "object {parent_oid} is a {}, not a commit",
                pobj.kind
            ));
        }
        let parent = odb
            .parse_commit(&parent_oid, &pobj.data)
            .map_err(|e| e.to_string())?;
        Ok(commit.tree != parent.tree)
    } else {
        let tobj = odb.read_object(&commit.tree).map_err(|e| e.to_string())?;
        if tobj.kind != ObjectType::Tree {
            return Err(format!(
                "object {} is a {}, not a tree",
                commit.tree, tobj.kind
            ));
        }
        let tree = Tree::parse(odb.format(), &tobj.data).map_err(|e| e.to_string())?;
        Ok(!tree.entries().is_empty())
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursively renders resolved objects using shared formatting buffers"
)]
fn render_item(
    item: &ResolvedShow<'_>,
    source: &[u8],
    odb: &Odb,
    repo_abbrev: Option<usize>,
    decorations: &HashMap<ObjectId, Vec<Decoration>>,
    format: &FormatOptions,
    prev_was_non_blob: &mut bool,
    shown_commits: &mut HashSet<ObjectId>,
    buf: &mut Vec<u8>,
    stdout: &mut dyn Write,
) -> Result<(), FormatError> {
    let unreadable = |e: &dyn std::fmt::Display| FormatError::Object(e.to_string());
    match item {
        ResolvedShow::Blob(data) => {
            let _ = stdout.write_all(data);
            *prev_was_non_blob = false;
        }
        ResolvedShow::Tree {
            display_name,
            entries,
        } => {
            if *prev_was_non_blob {
                let _ = stdout.write_all(b"\n");
            }
            let _ = stdout.write_all(b"tree ");
            let _ = stdout.write_all(display_name);
            let _ = stdout.write_all(b"\n\n");
            for (name, is_dir) in entries {
                let _ = stdout.write_all(name);
                if *is_dir {
                    let _ = stdout.write_all(b"/\n");
                } else {
                    let _ = stdout.write_all(b"\n");
                }
            }
            *prev_was_non_blob = true;
        }
        ResolvedShow::Tag { raw, target } => {
            if *prev_was_non_blob {
                let _ = stdout.write_all(b"\n");
            }
            let tag = Tag::parse(odb.format(), raw).map_err(|e| unreadable(&e))?;
            buf.clear();
            format_tag_header(&tag, format, buf);
            let _ = stdout.write_all(buf);
            *prev_was_non_blob = true;
            render_item(
                target,
                source,
                odb,
                repo_abbrev,
                decorations,
                format,
                prev_was_non_blob,
                shown_commits,
                buf,
                stdout,
            )?;
        }
        ResolvedShow::Commit { oid, raw } => {
            if !shown_commits.insert(*oid) {
                return Ok(());
            }
            if *prev_was_non_blob && format.pretty.uses_blank_separator() {
                let _ = stdout.write_all(b"\n");
            }
            let (commit, written) = odb.parse_commit_with_written(oid, raw)?;
            buf.clear();
            let empty_decs: &[Decoration] = &[];
            let decs = decorations.get(oid).map_or(empty_decs, Vec::as_slice);
            format_commit(
                odb,
                repo_abbrev,
                &CommitView {
                    oid,
                    commit: &commit,
                    boundary: false,
                    decorations: decs,
                    source: Some(source),
                    left: false,
                    written_parents: written.as_deref(),
                },
                format,
                buf,
            )?;
            let _ = stdout.write_all(buf);
            *prev_was_non_blob = true;
        }
    }
    Ok(())
}

fn format_tag_header(tag: &Tag<'_>, format: &FormatOptions, out: &mut Vec<u8>) {
    out.extend_from_slice(b"tag ");
    out.extend_from_slice(tag.name);
    out.push(b'\n');

    if let Some(tagger) = &tag.tagger {
        write_tagger_header(tagger, format, out);
    }

    out.push(b'\n');
    if !tag.message.is_empty() {
        out.extend_from_slice(tag.message);
        if !tag.message.ends_with(b"\n") {
            out.push(b'\n');
        }
    }
}

fn write_tagger_header(tagger: &Identity<'_>, format: &FormatOptions, out: &mut Vec<u8>) {
    let date_mode = format.effective_date_mode();
    match &format.pretty {
        PrettyFormat::Oneline => {}
        PrettyFormat::Fuller => {
            write_identity_line(b"Tagger:     ", tagger, out);
            write_date_line(b"TaggerDate: ", tagger, date_mode, format.clock.now, out);
        }
        PrettyFormat::Medium => {
            write_identity_line(b"Tagger: ", tagger, out);
            write_date_line(b"Date:   ", tagger, date_mode, format.clock.now, out);
        }
        PrettyFormat::Short
        | PrettyFormat::Full
        | PrettyFormat::Reference
        | PrettyFormat::Raw
        | PrettyFormat::Format(_)
        | PrettyFormat::Tformat(_) => {
            write_identity_line(b"Tagger: ", tagger, out);
        }
    }
}

fn parse_args<'a>(args: &'a [OsString], columns: i32, stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut no_patch = false;
    let mut format = FormatOptions::default();
    let mut objects = Vec::new();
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
            objects.push(arg);
            i += 1;
            continue;
        }

        if NOT_YET_EXACT.contains(&arg) || NOT_YET_PREFIXES.iter().any(|p| arg.starts_with(p)) {
            return ParseOutcome::NotImplemented(arg);
        }

        if arg == b"-s" || arg == b"--no-patch" {
            no_patch = true;
        } else if arg == b"--oneline" {
            format.pretty = PrettyFormat::Oneline;
            format.abbrev_commit = true;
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
        } else if arg == b"--abbrev-commit" {
            format.abbrev_commit = true;
        } else if arg == b"--no-abbrev-commit" {
            format.abbrev_commit = false;
        } else if let Some(val) = arg.strip_prefix(b"--abbrev=") {
            format.abbrev_len = Some(parse_abbrev_len(val));
            format.no_abbrev = false;
        } else if arg == b"--abbrev" {
            format.abbrev_len = Some(DEFAULT_ABBREV_LEN);
            format.no_abbrev = false;
        } else if arg == b"--no-abbrev" {
            format.no_abbrev = true;
            format.abbrev_commit = false;
        } else if arg == b"--parents" {
            format.parents = true;
        } else if arg == b"--no-decorate" {
            // Non-TTY default already omits decorations unless requested.
        } else {
            return ParseOutcome::Exit(unrecognized_argument_fatal(arg, stderr));
        }

        i += 1;
    }

    ParseOutcome::Run(Options {
        no_patch,
        format,
        objects,
        first_pathspec,
    })
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git log [<options>] [<revision-range>] [[--] <path>...]
   or: git show [<options>] <object>...

    -s, --no-patch        suppress diff output
    --oneline             shorthand for --pretty=oneline --abbrev-commit
    --pretty[=<format>]   pretty-print the contents of the commit logs
    --format=<format>     pretty-print the contents of the commit logs
    --date=<format>       show dates in a specific format
    --abbrev-commit       show only a prefix of the full object name
    --no-abbrev-commit    show the full object name
    --abbrev[=<n>]        use <n> digits to display object names
    --no-abbrev           do not abbreviate object names
    --parents             print also the parents of the commit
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
