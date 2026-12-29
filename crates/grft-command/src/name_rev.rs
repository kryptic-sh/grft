//! `git name-rev`: find symbolic names for given revisions.

use std::ffi::OsString;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::odb::Odb;
use grft_core::repo::Repository;
use grft_core::revision::{
    NameRevOptions,
    all_reachable_commits,
    build_name_map,
    resolve_single_with_cwd,
};

use crate::rev_diag::format_odb_oid;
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
        "--name-only",
        "--tags",
        "--refs",
        "--exclude",
        "--all",
        "--undefined",
        "--no-undefined",
        "--always",
    ]
    .into_iter()
}

struct Options<'a> {
    name_only: bool,
    tags_only: bool,
    refs_patterns: Vec<Vec<u8>>,
    exclude_patterns: Vec<Vec<u8>>,
    all: bool,
    allow_undefined: bool,
    always: bool,
    revs: Vec<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git name-rev <args>`.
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
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"name-rev ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    if opts.all && !opts.revs.is_empty() {
        let _ = writeln!(stderr, "error: Specify either a list, or --all, not both!");
        write_usage(stderr);
        return USAGE;
    }

    if !opts.all && opts.revs.is_empty() {
        return 0;
    }

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };
    let odb = match open_odb(&repo, &cx.env) {
        Ok(odb) => odb,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    let lib_opts = NameRevOptions {
        tags_only: opts.tags_only,
        refs_patterns: opts.refs_patterns.clone(),
        exclude_patterns: opts.exclude_patterns.clone(),
        strip_tags_prefix: opts.name_only,
    };

    let name_map = match build_name_map(&odb, &store, &lib_opts) {
        Ok(map) => map,
        Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
    };

    if opts.all {
        let commits = match all_reachable_commits(&odb, &store) {
            Ok(commits) => commits,
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        };
        for oid in commits {
            let label = oid.to_string();
            if let Err(code) = emit_named_rev(
                label.as_bytes(),
                oid,
                name_map.get(&oid).map(Vec::as_slice),
                &opts,
                &repo,
                &odb,
                stdout,
                stderr,
            ) {
                return code;
            }
        }
        return 0;
    }

    for &rev in &opts.revs {
        let Ok(resolved) = resolve_single_with_cwd(&odb, &store, repo.prefix(), rev) else {
            let _ = stderr.write_all(b"Could not get sha1 for ");
            let _ = stderr.write_all(rev);
            let _ = stderr.write_all(b". Skipping.\n");
            continue;
        };

        if let Err(code) = emit_named_rev(
            rev,
            resolved.oid,
            name_map.get(&resolved.oid).map(Vec::as_slice),
            &opts,
            &repo,
            &odb,
            stdout,
            stderr,
        ) {
            return code;
        }
    }

    0
}

#[expect(
    clippy::too_many_arguments,
    reason = "emitting one name-rev entry shares options, repo abbrev, odb, and streams"
)]
fn emit_named_rev(
    display_rev: &[u8],
    oid: ObjectId,
    found_name: Option<&[u8]>,
    opts: &Options<'_>,
    repo: &Repository,
    odb: &Odb,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    if let Some(name) = found_name {
        if !opts.name_only {
            let _ = stdout.write_all(display_rev);
            let _ = stdout.write_all(b" ");
        }
        let _ = stdout.write_all(name);
        let _ = stdout.write_all(b"\n");
        return Ok(());
    }

    if opts.allow_undefined {
        if !opts.name_only {
            let _ = stdout.write_all(display_rev);
            let _ = stdout.write_all(b" ");
        }
        let _ = stdout.write_all(b"undefined\n");
        return Ok(());
    }

    if opts.always {
        let hex = format_odb_oid(odb, &oid, repo.abbrev())
            .map_err(|err| fatal_bytes(stderr, err.to_string().as_bytes()))?;
        if !opts.name_only {
            let _ = stdout.write_all(display_rev);
            let _ = stdout.write_all(b" ");
        }
        let _ = writeln!(stdout, "{hex}");
        return Ok(());
    }

    if !opts.name_only {
        let _ = stdout.write_all(display_rev);
        let _ = stdout.write_all(b" ");
    }
    Err(fatal_bytes(
        stderr,
        format!("cannot describe '{oid}'").as_bytes(),
    ))
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        name_only: false,
        tags_only: false,
        refs_patterns: Vec::new(),
        exclude_patterns: Vec::new(),
        all: false,
        allow_undefined: true,
        always: false,
        revs: Vec::new(),
    };
    let mut after_double_dash = false;
    let mut i = 0usize;

    while i < args.len() {
        let arg = args[i].as_encoded_bytes();
        if after_double_dash {
            opts.revs.push(arg);
            i += 1;
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            opts.revs.push(arg);
            i += 1;
            continue;
        }

        if let Some(name) = arg.strip_prefix(b"--") {
            if let Some(pat) = name.strip_prefix(b"refs=") {
                opts.refs_patterns.push(pat.to_vec());
            } else if name == b"refs" {
                let Some(next) = args.get(i + 1) else {
                    let _ = writeln!(stderr, "error: option `refs' requires a value");
                    write_usage(stderr);
                    return ParseOutcome::Exit(USAGE);
                };
                i += 1;
                opts.refs_patterns.push(next.as_encoded_bytes().to_vec());
            } else if let Some(pat) = name.strip_prefix(b"exclude=") {
                opts.exclude_patterns.push(pat.to_vec());
            } else if name == b"exclude" {
                let Some(next) = args.get(i + 1) else {
                    let _ = writeln!(stderr, "error: option `exclude' requires a value");
                    write_usage(stderr);
                    return ParseOutcome::Exit(USAGE);
                };
                i += 1;
                opts.exclude_patterns.push(next.as_encoded_bytes().to_vec());
            } else {
                match name {
                    b"name-only" => opts.name_only = true,
                    b"no-name-only" => opts.name_only = false,
                    b"tags" => opts.tags_only = true,
                    b"no-tags" => opts.tags_only = false,
                    b"no-refs" => opts.refs_patterns.clear(),
                    b"no-exclude" => opts.exclude_patterns.clear(),
                    b"all" => opts.all = true,
                    b"no-all" => opts.all = false,
                    b"undefined" => opts.allow_undefined = true,
                    b"no-undefined" => opts.allow_undefined = false,
                    b"always" => opts.always = true,
                    b"no-always" => opts.always = false,
                    b"annotate-stdin" | b"no-annotate-stdin" | b"stdin" | b"help" => {
                        return ParseOutcome::NotImplemented(arg);
                    }
                    _ => {
                        let _ = stderr.write_all(b"error: unknown option `");
                        let _ = stderr.write_all(name);
                        let _ = stderr.write_all(b"'\n");
                        write_usage(stderr);
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            }
            i += 1;
            continue;
        }

        if let Some(&ch) = arg[1..].first() {
            match ch {
                b'h' => return ParseOutcome::Help,
                other => {
                    let _ = stderr.write_all(b"error: unknown switch `");
                    let _ = stderr.write_all(&[other]);
                    let _ = stderr.write_all(b"'\n");
                    write_usage(stderr);
                    return ParseOutcome::Exit(USAGE);
                }
            }
        }
        i += 1;
    }

    ParseOutcome::Run(opts)
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git name-rev [<options>] <commit>...
   or: git name-rev [<options>] --all
   or: git name-rev [<options>] --annotate-stdin

    --[no-]name-only      print only ref-based names (no object names)
    --[no-]tags           only use tags to name the commits
    --[no-]refs <pattern> only use refs matching <pattern>
    --[no-]exclude <pattern>
                          ignore refs matching <pattern>

    --[no-]all            list all commits reachable from all refs
    --[no-]annotate-stdin annotate text from stdin
    --[no-]undefined      allow to print `undefined` names (default)
    --[no-]always         show abbreviated commit object as fallback

"
    );
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn non_utf8_unknown_option_and_switch_preserve_raw_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let opt = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&opt, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git name-rev "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git name-rev "));
    }
}
