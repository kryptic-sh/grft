//! `git rev-parse`, for its questions about the repository (where the git
//! dir, common dir and work tree are, where the command runs within them,
//! and the repository's formats) and reference / object ID resolution
//! (`HEAD`, branch/tag/remote names, full OIDs, `--verify`, `-q`/`--quiet`,
//! `--symbolic`, `--symbolic-full-name`, `--abbrev-ref`, `--short`).
//! Revision operators (`~`, `^`, `@{`, `:`, `..`) come in Slice 9.

use std::ffi::OsString;
use std::fs;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::refs::{
    RefError,
    RefStore,
};
use grft_core::repo::path;
use grft_core::repo::{
    self,
    Repository,
};

use crate::{
    Context,
    DEFAULT_ABBREV_LEN,
    FATAL,
    MIN_ABBREV_LEN,
    fatal_bytes,
    format_oid,
    named,
    not_implemented,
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

/// Returns whether a non-flag argument uses revision operators deferred to
/// Slice 9 (`~`, `^`, `@{`, `:`, `..`).
fn has_revision_operator(arg: &[u8]) -> bool {
    arg.contains(&b'~')
        || arg.contains(&b'^')
        || arg.contains(&b':')
        || arg.windows(2).any(|w| w == b"@{" || w == b"..")
}

/// The first argument grft cannot answer the way git would, if any.
/// git echoes a flag it does not know, so those pass; a flag it knows
/// that grft does not answer, and revision operators, do not.
fn first_unanswerable(args: &[OsString]) -> Option<&[u8]> {
    args.iter().map(|a| a.as_encoded_bytes()).find(|&arg| {
        if !arg.starts_with(b"-") {
            return has_revision_operator(arg);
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
            } else if let Err(code) = resolve_and_print(arg, &repo, &store, &state, stdout, stderr)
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
            let len = match val {
                None => DEFAULT_ABBREV_LEN,
                Some(raw_len) => parse_short_len(raw_len).max(MIN_ABBREV_LEN),
            };
            state.abbrev = Some(len);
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
        if let Err(code) = resolve_and_print(rev, &repo, &store, &state, stdout, stderr) {
            return code;
        }
    }

    0
}

fn resolve_and_print(
    arg: &[u8],
    repo: &Repository,
    store: &RefStore,
    state: &RevState<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    if let Ok(oid) = ObjectId::from_hex(repo.object_format(), arg) {
        match state.symbolic {
            SymbolicMode::None => {
                let hex = format_oid(&oid, state.abbrev);
                let _ = stdout.write_all(hex.as_bytes());
                let _ = stdout.write_all(b"\n");
            }
            SymbolicMode::Symbolic => {
                let _ = stdout.write_all(arg);
                let _ = stdout.write_all(b"\n");
            }
            SymbolicMode::FullName | SymbolicMode::Abbrev { .. } => {}
        }
        return Ok(());
    }

    match store.resolve_dwim_detailed(arg) {
        Ok(Some(dwim)) => {
            if dwim.ambiguous && !state.quiet {
                let msg = [b"refname '", arg, b"' is ambiguous."].concat();
                let _ = stderr.write_all(&repo::report_line("warning", &msg));
            }
            if dwim.ambiguous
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
                    let hex = format_oid(&dwim.resolved.oid, state.abbrev);
                    let _ = stdout.write_all(hex.as_bytes());
                    let _ = stdout.write_all(b"\n");
                }
                SymbolicMode::Symbolic => {
                    let _ = stdout.write_all(arg);
                    let _ = stdout.write_all(b"\n");
                }
                SymbolicMode::FullName => {
                    let _ = stdout.write_all(&dwim.resolved.name);
                    let _ = stdout.write_all(b"\n");
                }
                SymbolicMode::Abbrev { strict } => {
                    let short = store
                        .shorten_ref(&dwim.resolved.name, strict)
                        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
                    let _ = stdout.write_all(&short);
                    let _ = stdout.write_all(b"\n");
                }
            }
            Ok(())
        }
        Ok(_) | Err(RefError::InvalidRefname { .. }) => {
            if state.verify {
                if state.quiet {
                    return Err(1);
                }
                return Err(fatal_bytes(stderr, b"Needed a single revision"));
            }

            let _ = stdout.write_all(arg);
            let _ = stdout.write_all(b"\n");
            if path_exists_in_worktree(repo, arg) {
                return Ok(());
            }
            let msg = [
                b"ambiguous argument '",
                arg,
                b"': unknown revision or path not in the working tree.\n\
                  Use '--' to separate paths from revisions, like this:\n\
                  'git <command> [<revision>...] -- [<file>...]'",
            ]
            .concat();
            Err(fatal_bytes(stderr, &msg))
        }
        Err(err) => Err(fatal_bytes(stderr, err.to_string().as_bytes())),
    }
}

fn path_exists_in_worktree(repo: &Repository, arg: &[u8]) -> bool {
    if repo.work_tree().is_none() || arg.is_empty() {
        return false;
    }
    let rel = match repo.prefix() {
        Some(prefix) => [prefix, arg].concat(),
        None => arg.to_vec(),
    };
    let joined = path::join(repo.cwd(), &rel);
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
    fn repo_questions_and_ref_resolution_flags_are_answered() {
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
                "refs/heads/main",
                "--frob",
            ])),
            None
        );
        assert_eq!(first_unanswerable(&args(&[])), None);
    }

    #[test]
    fn revision_operators_and_deferred_options_are_not_answered_yet() {
        for a in [
            "HEAD~1",
            "HEAD^",
            "HEAD^{tree}",
            "HEAD@{0}",
            ":/msg",
            "HEAD:file.txt",
            "main..HEAD",
            "main...HEAD",
            "^HEAD",
            "--",
            "-n5",
            "--path-format=absolute",
            "--since=x",
            "--all",
        ] {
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
