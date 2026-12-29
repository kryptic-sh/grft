//! `git rev-parse`, for its questions about the repository (where the git
//! dir, common dir and work tree are, where the command runs within them,
//! and the repository's formats) and full `gitrevisions` resolution
//! (`HEAD`, `@`, refs, short OIDs, SHA-1 zero-padded OIDs, `~`, `^`, `^{...}`,
//! `<rev>:<path>`, `@{<n>}`, `@{-<n>}`, `:/<text>`, `^{/<text>}`, ranges,
//! `--verify`, `-q`/`--quiet`, `--symbolic`, `--symbolic-full-name`,
//! `--abbrev-ref`, `--short`).

use std::ffi::OsString;
use std::fs;
use std::io::Write;

use grft_core::odb::Odb;
use grft_core::refs::RefStore;
use grft_core::repo::path;
use grft_core::repo::{
    self,
    Repository,
};
use grft_core::revision::{
    RangeEntry,
    RangeSpec,
    ResolvedRevision,
    RevisionError,
    parse_range_spec,
    resolve_range_with_cwd,
    resolve_single_with_cwd,
};

use crate::rev_diag::{
    format_odb_oid,
    format_path_outside_worktree,
    format_reflog_out_of_range,
    format_tree_path_not_found,
    report_ambiguous_oid,
    report_invalid_object_type,
};
use crate::{
    Context,
    FATAL,
    MIN_ABBREV_LEN,
    fatal_bytes,
    named,
    not_implemented,
    open_odb,
    ref_store,
};

/// A question about the repository this answers.
#[derive(Clone, Copy)]
enum Question {
    GitDir,
    AbsoluteGitDir,
    GitCommonDir,
    ShowToplevel,
    ShowPrefix,
    ShowCdup,
    IsInsideGitDir,
    IsInsideWorkTree,
    IsBareRepository,
    IsShallowRepository,
    ShowRefFormat,
}

/// The options this answers, besides [`SHOW_OBJECT_FORMAT`] and the
/// ref-resolution flags.
const ANSWERED: &[(&str, Question)] = &[
    ("--git-dir", Question::GitDir),
    ("--absolute-git-dir", Question::AbsoluteGitDir),
    ("--git-common-dir", Question::GitCommonDir),
    ("--show-toplevel", Question::ShowToplevel),
    ("--show-prefix", Question::ShowPrefix),
    ("--show-cdup", Question::ShowCdup),
    ("--is-inside-git-dir", Question::IsInsideGitDir),
    ("--is-inside-work-tree", Question::IsInsideWorkTree),
    ("--is-bare-repository", Question::IsBareRepository),
    ("--is-shallow-repository", Question::IsShallowRepository),
    ("--show-ref-format", Question::ShowRefFormat),
];

/// The option answered with and without a value after `=`.
const SHOW_OBJECT_FORMAT: &str = "--show-object-format";

/// Every option this answers, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    ANSWERED.iter().map(|&(name, _)| name).chain([
        SHOW_OBJECT_FORMAT,
        "--verify",
        "-q",
        "--quiet",
        "--symbolic",
        "--symbolic-full-name",
        "--abbrev-ref",
        "--short",
    ])
}

/// Options git's rev-parse handles itself, exactly as written, which grft
/// does not answer yet.
const NOT_YET: &[&[u8]] = &[
    b"--",
    b"--local-env-vars",
    b"--resolve-git-dir",
    b"--git-path",
    b"-n",
    b"--default",
    b"--prefix",
    b"--revs-only",
    b"--no-revs",
    b"--flags",
    b"--no-flags",
    b"--sq",
    b"--not",
    b"--all",
    b"--bisect",
    b"--show-superproject-working-tree",
    b"--shared-index-path",
    b"--end-of-options",
];

/// Options git handles that take a value after `=` (and, for the first
/// group, none at all), which grft does not answer yet.
const NOT_YET_WITH_VALUE: &[&[u8]] = &[
    b"--path-format",
    b"--output-object-format",
    b"--branches",
    b"--tags",
    b"--remotes",
];

/// Prefixes of options git handles, which grft does not answer yet.
const NOT_YET_PREFIXES: &[&[u8]] = &[
    b"--disambiguate=",
    b"--glob=",
    b"--exclude=",
    b"--exclude-hidden=",
    b"--since=",
    b"--after=",
    b"--before=",
    b"--until=",
];

/// `opt`, or `opt=<value>`: `Some(None)` for the first, `Some(Some(value))`
/// for the second.
fn with_value<'a>(arg: &'a [u8], opt: &[u8]) -> Option<Option<&'a [u8]>> {
    let rest = arg.strip_prefix(opt)?;
    match rest {
        [] => Some(None),
        [b'=', value @ ..] => Some(Some(value)),
        _ => None,
    }
}

/// The first argument grft cannot answer the way git would, if any.
/// git echoes a flag it does not know, so those pass; a flag it knows
/// that grft does not answer does not.
fn first_unanswerable(args: &[OsString]) -> Option<&[u8]> {
    args.iter().map(|a| a.as_encoded_bytes()).find(|&arg| {
        if !arg.starts_with(b"-") {
            return false;
        }
        if named(ANSWERED, arg).is_some()
            || with_value(arg, SHOW_OBJECT_FORMAT.as_bytes()).is_some()
            || with_value(arg, b"--abbrev-ref").is_some()
            || with_value(arg, b"--short").is_some()
            || matches!(
                arg,
                b"--verify" | b"-q" | b"--quiet" | b"--symbolic" | b"--symbolic-full-name"
            )
        {
            return false;
        }
        NOT_YET.contains(&arg)
            || arg.starts_with(b"-n")
            || NOT_YET_WITH_VALUE
                .iter()
                .any(|opt| with_value(arg, opt).is_some())
            || NOT_YET_PREFIXES.iter().any(|p| arg.starts_with(p))
    })
}

/// Options git's rev-parse answers before it looks for a repository, when
/// they come first.
const BEFORE_SETUP: &[&[u8]] = &[
    b"--parseopt",
    b"--sq-quote",
    b"-h",
    b"--local-env-vars",
    b"--resolve-git-dir",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SymbolicMode {
    None,
    Symbolic,
    FullName,
    Abbrev { strict: bool },
}

struct RevState<'a> {
    verify: bool,
    quiet: bool,
    symbolic: SymbolicMode,
    abbrev: Option<usize>,
    verify_revs: Vec<&'a [u8]>,
}

/// `git rev-parse <args>`.
///
/// git sets up the repository before it reads any other argument, so a
/// command grft cannot answer yet still fails as git does outside a
/// repository; inside one it is "not implemented".
pub fn run(args: &[OsString], cx: &Context, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let first = args.first().map(|a| a.as_encoded_bytes());
    let usage = args.len() == 1 && first == Some(b"--help-all");
    if let Some(arg) = first
        && (usage || BEFORE_SETUP.contains(&arg))
    {
        let what = [b"rev-parse ", arg].concat();
        return not_implemented(stderr, Some(&what));
    }
    let found = match crate::setup(cx, !args.is_empty(), stderr) {
        Ok(found) => found,
        Err(e) => return fatal_bytes(stderr, e.to_string().as_bytes()),
    };
    let _ = stderr.write_all(&found.report());
    let Ok(repo) = found.result else {
        return FATAL;
    };
    if let Some(arg) = first_unanswerable(args) {
        let what = [b"rev-parse ", arg].concat();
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

    let mut state = RevState {
        verify: false,
        quiet: false,
        symbolic: SymbolicMode::None,
        abbrev: None,
        verify_revs: Vec::new(),
    };

    for raw in args {
        let arg = raw.as_encoded_bytes();
        if !arg.starts_with(b"-") {
            if state.verify {
                state.verify_revs.push(arg);
            } else if let Err(code) =
                resolve_and_print(arg, &repo, &store, &odb, &state, stdout, stderr)
            {
                return code;
            }
            continue;
        }

        if let Some(mode) = with_value(arg, b"--abbrev-ref") {
            let strict = match mode {
                None | Some(b"strict") => true,
                Some(b"loose") => false,
                Some(other) => {
                    let msg = [b"unknown mode for --abbrev-ref: ", other].concat();
                    return fatal_bytes(stderr, &msg);
                }
            };
            state.symbolic = SymbolicMode::Abbrev { strict };
            continue;
        }

        if let Some(val) = with_value(arg, b"--short") {
            let abbrev = match val {
                None => repo.abbrev(),
                Some(raw_len) => Some(parse_short_len(raw_len).max(MIN_ABBREV_LEN)),
            };
            state.abbrev = abbrev;
            state.verify = true;
            continue;
        }

        match arg {
            b"--verify" => state.verify = true,
            b"-q" | b"--quiet" => state.quiet = true,
            b"--symbolic" => {
                if !matches!(state.symbolic, SymbolicMode::Abbrev { .. }) {
                    state.symbolic = SymbolicMode::Symbolic;
                }
            }
            b"--symbolic-full-name" => {
                if !matches!(state.symbolic, SymbolicMode::Abbrev { .. }) {
                    state.symbolic = SymbolicMode::FullName;
                }
            }
            _ => {
                if let Err(message) = answer_repo_flag(arg, &repo, state.verify, stdout) {
                    return fatal_bytes(stderr, message.as_bytes());
                }
            }
        }
    }

    if state.verify {
        let [rev] = state.verify_revs.as_slice() else {
            if state.quiet {
                return 1;
            }
            return fatal_bytes(stderr, b"Needed a single revision");
        };
        if let Err(code) = resolve_verify(rev, &repo, &store, &odb, &state, stdout, stderr) {
            return code;
        }
    }

    0
}

fn resolve_verify(
    rev: &[u8],
    repo: &Repository,
    store: &RefStore,
    odb: &Odb,
    state: &RevState<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    match resolve_single_with_cwd(odb, store, repo.prefix(), rev) {
        Ok(res) => print_single(rev, &res, store, odb, state, stdout, stderr),
        Err(err) => Err(report_rev_error(
            rev,
            repo,
            odb,
            &err,
            true,
            state.quiet,
            stdout,
            stderr,
        )),
    }
}

fn resolve_and_print(
    arg: &[u8],
    repo: &Repository,
    store: &RefStore,
    odb: &Odb,
    state: &RevState<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    let parsed_range = match parse_range_spec(arg) {
        Ok(spec) => spec,
        Err(err) => {
            return Err(report_rev_error(
                arg,
                repo,
                odb,
                &err,
                false,
                state.quiet,
                stdout,
                stderr,
            ));
        }
    };

    if matches!(parsed_range, RangeSpec::Single(_)) {
        return match resolve_single_with_cwd(odb, store, repo.prefix(), arg) {
            Ok(res) => print_single(arg, &res, store, odb, state, stdout, stderr),
            Err(err) => Err(report_rev_error(
                arg,
                repo,
                odb,
                &err,
                false,
                state.quiet,
                stdout,
                stderr,
            )),
        };
    }

    let entries = match resolve_range_with_cwd(odb, store, repo.prefix(), arg) {
        Ok(entries) => entries,
        Err(err) => {
            return Err(report_rev_error(
                arg,
                repo,
                odb,
                &err,
                false,
                state.quiet,
                stdout,
                stderr,
            ));
        }
    };

    match state.symbolic {
        SymbolicMode::None => {
            for entry in &entries {
                let hex = format_odb_oid(odb, &entry.oid, state.abbrev)
                    .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
                if entry.excluded {
                    let _ = stdout.write_all(b"^");
                }
                let _ = stdout.write_all(hex.as_bytes());
                let _ = stdout.write_all(b"\n");
            }
        }
        SymbolicMode::Symbolic => {
            print_symbolic_range(
                arg,
                &parsed_range,
                &entries,
                odb,
                state.abbrev,
                stdout,
                stderr,
            )?;
        }
        SymbolicMode::FullName | SymbolicMode::Abbrev { .. } => {}
    }

    Ok(())
}

fn print_single(
    arg: &[u8],
    res: &ResolvedRevision,
    store: &RefStore,
    odb: &Odb,
    state: &RevState<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    if res.ref_ambiguous && !state.quiet {
        let msg = [b"refname '", arg, b"' is ambiguous."].concat();
        let _ = stderr.write_all(&repo::report_line("warning", &msg));
    }
    if res.ref_ambiguous
        && matches!(
            state.symbolic,
            SymbolicMode::FullName | SymbolicMode::Abbrev { .. }
        )
    {
        let msg = [b"refname '", arg, b"' is ambiguous"].concat();
        let _ = stderr.write_all(&repo::report_line("error", &msg));
        return Ok(());
    }

    match state.symbolic {
        SymbolicMode::None => {
            let hex = format_odb_oid(odb, &res.oid, state.abbrev)
                .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
            let _ = stdout.write_all(hex.as_bytes());
            let _ = stdout.write_all(b"\n");
        }
        SymbolicMode::Symbolic => {
            let _ = stdout.write_all(arg);
            let _ = stdout.write_all(b"\n");
        }
        SymbolicMode::FullName => {
            if let Some(refname) = &res.refname {
                let _ = stdout.write_all(refname);
                let _ = stdout.write_all(b"\n");
            }
        }
        SymbolicMode::Abbrev { strict } => {
            if let Some(refname) = &res.refname {
                let short = store
                    .shorten_ref(refname, strict)
                    .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
                let _ = stdout.write_all(&short);
                let _ = stdout.write_all(b"\n");
            }
        }
    }
    Ok(())
}

fn print_symbolic_range(
    arg: &[u8],
    range_spec: &RangeSpec,
    entries: &[RangeEntry],
    odb: &Odb,
    abbrev: Option<usize>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    let write_line = |out: &mut dyn Write, line: &[u8]| {
        let _ = out.write_all(line);
        let _ = out.write_all(b"\n");
    };
    match range_spec {
        RangeSpec::Single(_) | RangeSpec::Exclude(_) => {
            write_line(stdout, arg);
        }
        RangeSpec::TwoDot { .. } => {
            if let Some((left, right)) = split_range_sides(arg, b"..") {
                write_line(stdout, if right.is_empty() { b"HEAD" } else { right });
                let mut excl = b"^".to_vec();
                excl.extend_from_slice(if left.is_empty() { b"HEAD" } else { left });
                write_line(stdout, &excl);
            }
        }
        RangeSpec::ThreeDot { .. } => {
            if let Some((left, right)) = split_range_sides(arg, b"...") {
                write_line(stdout, if right.is_empty() { b"HEAD" } else { right });
                write_line(stdout, if left.is_empty() { b"HEAD" } else { left });
                for entry in entries.iter().skip(2) {
                    let hex = format_odb_oid(odb, &entry.oid, abbrev)
                        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
                    let _ = stdout.write_all(b"^");
                    write_line(stdout, hex.as_bytes());
                }
            }
        }
        RangeSpec::AllParents(_) => {
            let base = arg.strip_suffix(b"^@").unwrap_or(arg);
            for idx in 1..=entries.len() {
                let mut line = base.to_vec();
                line.extend_from_slice(format!("^{idx}").as_bytes());
                write_line(stdout, &line);
            }
        }
        RangeSpec::ExcludeParents(_) => {
            let base = arg.strip_suffix(b"^!").unwrap_or(arg);
            write_line(stdout, base);
            for idx in 1..entries.len() {
                let mut line = b"^".to_vec();
                line.extend_from_slice(base);
                line.extend_from_slice(format!("^{idx}").as_bytes());
                write_line(stdout, &line);
            }
        }
        RangeSpec::ExcludeNthParent { parent, .. } => {
            let base = arg
                .windows(2)
                .rposition(|w| w == b"^-")
                .map_or(arg, |pos| &arg[..pos]);
            write_line(stdout, base);
            let mut line = b"^".to_vec();
            line.extend_from_slice(base);
            line.extend_from_slice(format!("^{parent}").as_bytes());
            write_line(stdout, &line);
        }
    }
    Ok(())
}

fn split_range_sides<'a>(arg: &'a [u8], sep: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let mut pos = 0usize;
    while pos < arg.len() {
        if arg[pos..].starts_with(b"^{") || arg[pos..].starts_with(b"@{") {
            let mut depth = 1usize;
            pos += 2;
            while pos < arg.len() && depth > 0 {
                match arg[pos] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                pos += 1;
            }
            continue;
        }
        if arg[pos] == b':' {
            return None;
        }
        if arg[pos..].starts_with(sep) {
            return Some((&arg[..pos], &arg[pos + sep.len()..]));
        }
        pos += 1;
    }
    None
}

#[expect(
    clippy::too_many_arguments,
    reason = "error formatting dispatches across verify/non-verify git output rules"
)]
fn report_rev_error(
    arg: &[u8],
    repo: &Repository,
    odb: &Odb,
    err: &RevisionError,
    verify: bool,
    quiet: bool,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    match err {
        RevisionError::PathOutsideWorktree(raw_path) => {
            if verify && quiet {
                return 1;
            }
            let msg = format_path_outside_worktree(repo, raw_path);
            fatal_bytes(stderr, &msg)
        }
        RevisionError::ReflogOutOfRange { refname, count, .. } => {
            if verify && quiet {
                return 1;
            }
            let msg = format_reflog_out_of_range(arg, refname, *count);
            fatal_bytes(stderr, &msg)
        }
        RevisionError::AmbiguousObjectId { prefix, candidates } => {
            if verify {
                if quiet {
                    return 1;
                }
                report_ambiguous_oid(odb, repo, prefix, candidates, stderr);
                return fatal_bytes(stderr, b"Needed a single revision");
            }
            report_ambiguous_oid(odb, repo, prefix, candidates, stderr);
            let _ = stdout.write_all(arg);
            let _ = stdout.write_all(b"\n");
            ambiguous_argument_fatal(arg, stderr)
        }
        RevisionError::InvalidObjectType {
            expected, actual, ..
        } => {
            report_invalid_object_type(arg, expected, *actual, stderr);
            if verify {
                if quiet {
                    return 1;
                }
                return fatal_bytes(stderr, b"Needed a single revision");
            }
            let _ = stdout.write_all(arg);
            let _ = stdout.write_all(b"\n");
            ambiguous_argument_fatal(arg, stderr)
        }
        RevisionError::PathNotFound(raw_path) | RevisionError::PathNotATree(raw_path) => {
            if verify {
                if quiet {
                    return 1;
                }
                return fatal_bytes(stderr, b"Needed a single revision");
            }
            let _ = stdout.write_all(arg);
            let _ = stdout.write_all(b"\n");
            let msg = format_tree_path_not_found(repo, arg, raw_path);
            fatal_bytes(stderr, &msg)
        }
        _ => {
            if verify {
                if quiet {
                    return 1;
                }
                return fatal_bytes(stderr, b"Needed a single revision");
            }
            let _ = stdout.write_all(arg);
            let _ = stdout.write_all(b"\n");
            if path_exists_in_worktree(repo, arg) {
                return 0;
            }
            ambiguous_argument_fatal(arg, stderr)
        }
    }
}

fn ambiguous_argument_fatal(arg: &[u8], stderr: &mut dyn Write) -> u8 {
    let msg = [
        b"ambiguous argument '",
        arg,
        b"': unknown revision or path not in the working tree.\n\
          Use '--' to separate paths from revisions, like this:\n\
          'git <command> [<revision>...] -- [<file>...]'",
    ]
    .concat();
    fatal_bytes(stderr, &msg)
}

fn path_exists_in_worktree(repo: &Repository, arg: &[u8]) -> bool {
    let Some(work_tree) = repo.work_tree() else {
        return false;
    };
    if arg.is_empty() {
        return false;
    }
    let rel = match repo.prefix() {
        Some(prefix) => [prefix, arg].concat(),
        None => arg.to_vec(),
    };
    let joined = path::join(work_tree, &rel);
    path::to_os(&joined).is_ok_and(|os_path| fs::symlink_metadata(os_path.as_ref()).is_ok())
}

fn parse_short_len(raw: &[u8]) -> usize {
    let mut val = 0usize;
    for &b in raw {
        if !b.is_ascii_digit() {
            break;
        }
        val = val.saturating_mul(10).saturating_add(usize::from(b - b'0'));
    }
    val
}

/// Print the answer to the repository flag `arg`; the message git dies with
/// when there is none.
fn answer_repo_flag(
    arg: &[u8],
    repo: &Repository,
    verify: bool,
    out: &mut dyn Write,
) -> Result<(), String> {
    let mut line = |bytes: &[u8]| {
        let _ = out.write_all(bytes);
        let _ = out.write_all(b"\n");
    };
    let yes_no = |b: bool| if b { &b"true"[..] } else { &b"false"[..] };
    match named(ANSWERED, arg) {
        Some(Question::GitDir) => line(&repo.reported_git_dir().map_err(|e| e.to_string())?),
        Some(Question::AbsoluteGitDir) => {
            line(&repo.absolute_git_dir().map_err(|e| e.to_string())?)
        }
        Some(Question::GitCommonDir) => {
            line(&path::relative_path(
                repo.common_dir(),
                repo.prefix().unwrap_or_default(),
            ));
        }
        Some(Question::ShowToplevel) => match repo.work_tree() {
            Some(tree) => line(tree),
            None => return Err("this operation must be run in a work tree".into()),
        },
        Some(Question::ShowPrefix) => line(repo.prefix().unwrap_or_default()),
        Some(Question::ShowCdup) => {
            if repo.is_inside_work_tree().map_err(|e| e.to_string())? {
                let depth = repo
                    .prefix()
                    .unwrap_or_default()
                    .iter()
                    .filter(|&&b| b == b'/')
                    .count();
                line(&b"../".repeat(depth));
            } else if let Some(tree) = repo.work_tree() {
                line(tree);
            }
        }
        Some(Question::IsInsideGitDir) => {
            line(yes_no(repo.is_inside_git_dir().map_err(|e| e.to_string())?))
        }
        Some(Question::IsInsideWorkTree) => line(yes_no(
            repo.is_inside_work_tree().map_err(|e| e.to_string())?,
        )),
        Some(Question::IsBareRepository) => line(yes_no(repo.is_bare())),
        Some(Question::IsShallowRepository) => {
            line(yes_no(repo.is_shallow().map_err(|e| e.to_string())?))
        }
        Some(Question::ShowRefFormat) => line(repo.ref_storage().name().as_bytes()),
        None => {
            if let Some(mode) = with_value(arg, SHOW_OBJECT_FORMAT.as_bytes()) {
                match mode.unwrap_or(b"storage") {
                    b"storage" | b"input" | b"output" => {
                        line(repo.object_format().name().as_bytes())
                    }
                    b"compat" => line(
                        repo.compat_object_format()
                            .map_or("", |f| f.name())
                            .as_bytes(),
                    ),
                    other => {
                        return Err(format!(
                            "unknown mode for --show-object-format: {}",
                            String::from_utf8_lossy(other)
                        ));
                    }
                }
            } else if !verify {
                // A flag git does not know: it passes it through (except in `--verify` mode).
                line(arg);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn repo_questions_and_revision_expressions_are_answered() {
        assert_eq!(
            first_unanswerable(&args(&[
                "--git-dir",
                "--show-object-format=input",
                "--verify",
                "-q",
                "--quiet",
                "--symbolic",
                "--symbolic-full-name",
                "--abbrev-ref=loose",
                "--short=7",
                "HEAD",
                "HEAD~1",
                "HEAD^",
                "HEAD^{tree}",
                "HEAD@{0}",
                ":/msg",
                "HEAD:file.txt",
                "main..HEAD",
                "main...HEAD",
                "^HEAD",
                "refs/heads/main",
                "--frob",
            ])),
            None
        );
        assert_eq!(first_unanswerable(&args(&[])), None);
    }

    #[test]
    fn deferred_options_are_not_answered_yet() {
        for a in ["--", "-n5", "--path-format=absolute", "--since=x", "--all"] {
            assert_eq!(first_unanswerable(&args(&[a])), Some(a.as_bytes()), "{a}");
        }
        // Not git's `--short`, so an unknown flag git echoes.
        assert_eq!(first_unanswerable(&args(&["--shortx"])), None);
        assert_eq!(
            first_unanswerable(&args(&["--git-dir", "--all", "HEAD"])),
            Some(&b"--all"[..])
        );
    }
}
