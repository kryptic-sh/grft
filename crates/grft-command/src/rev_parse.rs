//! `git rev-parse`, for its questions about the repository: where the git
//! dir, common dir and work tree are, where the command runs within them,
//! and the repository's formats. Revisions and the options that print or
//! filter them come with refs.

use std::ffi::OsString;
use std::io::Write;

use grft_core::repo::config::Locations;
use grft_core::repo::path;
use grft_core::repo::{
    self,
    DiscoverError,
    Discovery,
    Options,
    Repository,
};

use crate::{
    Context,
    FATAL,
    named,
    not_implemented,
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

/// The options this answers, besides [`SHOW_OBJECT_FORMAT`].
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
    ANSWERED
        .iter()
        .map(|&(name, _)| name)
        .chain([SHOW_OBJECT_FORMAT])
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
    b"--verify",
    b"--quiet",
    b"-q",
    b"--sq",
    b"--not",
    b"--symbolic",
    b"--symbolic-full-name",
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
    b"--short",
    b"--abbrev-ref",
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
/// that grft does not answer, and any revision or path, do not.
fn first_unanswerable(args: &[OsString]) -> Option<&[u8]> {
    args.iter().map(|a| a.as_encoded_bytes()).find(|&arg| {
        if !arg.starts_with(b"-") {
            return true;
        }
        if named(ANSWERED, arg).is_some()
            || with_value(arg, SHOW_OBJECT_FORMAT.as_bytes()).is_some()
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
    let found = match setup(cx, !args.is_empty(), stderr) {
        Ok(found) => found,
        Err(e) => {
            let _ = stderr.write_all(&repo::report_line("fatal", e.to_string().as_bytes()));
            return FATAL;
        }
    };
    let _ = stderr.write_all(&found.report());
    let Ok(repo) = found.result else {
        return FATAL;
    };
    if let Some(arg) = first_unanswerable(args) {
        let what = [b"rev-parse ", arg].concat();
        return not_implemented(stderr, Some(&what));
    }
    for arg in args {
        if let Err(message) = answer(arg.as_encoded_bytes(), &repo, stdout) {
            let _ = stderr.write_all(&repo::report_line("fatal", message.as_bytes()));
            return FATAL;
        }
    }
    0
}

/// The repository, as git sets it up for rev-parse, with what git warned
/// about on the way. With any argument, rev-parse goes on to use the
/// repository, and git checks the settings that needs. A `%(prefix)/` path
/// (`safe.directory`, an include, a condition) that needs git's runtime
/// prefix has it asked of the installed git, and setup starts again with it.
fn setup(cx: &Context, uses_repository: bool, stderr: &mut dyn Write) -> Result<Discovery, String> {
    let mut opts = Options::from_env(&cx.env).map_err(|e| e.to_string())?;
    opts.locations =
        Locations::from_env(&cx.env, cx.system_config.as_deref()).map_err(|e| e.to_string())?;
    opts.force_bare = cx.force_bare;
    opts.repository_settings = uses_repository;
    let found = repo::discover_with_warnings(&opts);
    if !matches!(found.result, Err(DiscoverError::NoRuntimePrefix(_))) {
        return Ok(found);
    }
    let prefix = grft_core::install::runtime_prefix(&cx.env, stderr).map_err(|e| e.to_string())?;
    opts.interpolation.runtime_prefix = Some(prefix);
    Ok(repo::discover_with_warnings(&opts))
}

/// Print the answer to the option `arg`; the message git dies with when
/// there is none.
fn answer(arg: &[u8], repo: &Repository, out: &mut dyn Write) -> Result<(), String> {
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
            } else {
                // A flag git does not know: it passes it through.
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
    fn the_repository_questions_are_answered() {
        assert_eq!(
            first_unanswerable(&args(&[
                "--git-dir",
                "--show-object-format=input",
                "--frob"
            ])),
            None
        );
        assert_eq!(first_unanswerable(&args(&[])), None);
    }

    #[test]
    fn revisions_and_options_not_answered_yet_are_not() {
        for a in [
            "HEAD",
            "--verify",
            "--short=7",
            "--",
            "-n5",
            "--path-format=absolute",
            "--since=x",
        ] {
            assert_eq!(first_unanswerable(&args(&[a])), Some(a.as_bytes()), "{a}");
        }
        // Not git's `--short`, so an unknown flag git echoes.
        assert_eq!(first_unanswerable(&args(&["--shortx"])), None);
        assert_eq!(
            first_unanswerable(&args(&["--git-dir", "--verify", "HEAD"])),
            Some(&b"--verify"[..])
        );
    }
}
