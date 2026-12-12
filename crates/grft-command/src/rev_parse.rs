//! `git rev-parse`, for its questions about the repository: where the git
//! dir, common dir and work tree are, where the command runs within them,
//! and the repository's formats. Revisions and the options that print or
//! filter them come with refs.

use std::ffi::OsString;
use std::io::Write;

use grft_core::repo::config::Locations;
use grft_core::repo::path;
use grft_core::repo::{self, DiscoverError, Discovery, Options, Repository};

use crate::{Context, FATAL, not_implemented};

/// The options this answers.
const ANSWERED: &[&[u8]] = &[
    b"--git-dir",
    b"--absolute-git-dir",
    b"--git-common-dir",
    b"--show-toplevel",
    b"--show-prefix",
    b"--show-cdup",
    b"--is-inside-git-dir",
    b"--is-inside-work-tree",
    b"--is-bare-repository",
    b"--is-shallow-repository",
    b"--show-ref-format",
];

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

/// Whether grft can run `args` the way git would. git echoes a flag it
/// does not know, so those pass; a flag it knows that grft does not
/// answer, and any revision or path, do not.
fn answerable(args: &[OsString]) -> bool {
    args.iter().map(|a| a.as_encoded_bytes()).all(|arg| {
        if !arg.starts_with(b"-") {
            return false;
        }
        if ANSWERED.contains(&arg) || with_value(arg, b"--show-object-format").is_some() {
            return true;
        }
        let git_handles = NOT_YET.contains(&arg)
            || arg.starts_with(b"-n")
            || NOT_YET_WITH_VALUE
                .iter()
                .any(|opt| with_value(arg, opt).is_some())
            || NOT_YET_PREFIXES.iter().any(|p| arg.starts_with(p));
        !git_handles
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
    if usage || first.is_some_and(|a| BEFORE_SETUP.contains(&a)) {
        return not_implemented(stderr);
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
    if !answerable(args) {
        return not_implemented(stderr);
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
    match arg {
        b"--git-dir" => line(&repo.reported_git_dir().map_err(|e| e.to_string())?),
        b"--absolute-git-dir" => line(&repo.absolute_git_dir().map_err(|e| e.to_string())?),
        b"--git-common-dir" => {
            line(&path::relative_path(
                repo.common_dir(),
                repo.prefix().unwrap_or_default(),
            ));
        }
        b"--show-toplevel" => match repo.work_tree() {
            Some(tree) => line(tree),
            None => return Err("this operation must be run in a work tree".into()),
        },
        b"--show-prefix" => line(repo.prefix().unwrap_or_default()),
        b"--show-cdup" => {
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
        b"--is-inside-git-dir" => {
            line(yes_no(repo.is_inside_git_dir().map_err(|e| e.to_string())?))
        }
        b"--is-inside-work-tree" => line(yes_no(
            repo.is_inside_work_tree().map_err(|e| e.to_string())?,
        )),
        b"--is-bare-repository" => line(yes_no(repo.is_bare())),
        b"--is-shallow-repository" => line(yes_no(repo.is_shallow().map_err(|e| e.to_string())?)),
        b"--show-ref-format" => line(repo.ref_storage().name().as_bytes()),
        _ => {
            if let Some(mode) = with_value(arg, b"--show-object-format") {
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
        assert!(answerable(&args(&[
            "--git-dir",
            "--show-object-format=input",
            "--frob"
        ])));
        assert!(answerable(&args(&[])));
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
            assert!(!answerable(&args(&[a])), "{a}");
        }
        // Not git's `--short`, so an unknown flag git echoes.
        assert!(answerable(&args(&["--shortx"])));
    }
}
