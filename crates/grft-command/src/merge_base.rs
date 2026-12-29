//! `git merge-base`: find best common ancestors, check ancestry, or filter
//! independent commits.

use std::ffi::OsString;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::object::ObjectType;
use grft_core::odb::Odb;
use grft_core::refs::RefStore;
use grft_core::repo::Repository;
use grft_core::revision::{
    independent_commits,
    is_ancestor,
    merge_bases_many,
};

use crate::rev_diag::resolve_object_arg;
use crate::{
    Context,
    FATAL,
    USAGE,
    fatal_bytes,
    not_implemented,
    open_odb,
    peel_tag,
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    ["-a", "--all", "--octopus", "--is-ancestor", "--independent"].into_iter()
}

struct Options<'a> {
    all: bool,
    octopus: bool,
    is_ancestor: bool,
    independent: bool,
    revs: Vec<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git merge-base <args>`.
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
            let what = [b"merge-base ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    if let Some(code) = validate_options(&opts, stderr) {
        return code;
    }

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };
    let odb = match open_odb(&repo, &cx.env) {
        Ok(odb) => odb,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    let oids = match resolve_all_revs(&opts.revs, &odb, &store, &repo, stderr) {
        Ok(oids) => oids,
        Err(code) => return code,
    };

    if opts.is_ancestor {
        return run_is_ancestor(&odb, oids[0], oids[1], stderr);
    }

    if opts.independent {
        return match independent_commits(&odb, &oids) {
            Ok(list) => {
                for oid in list {
                    let _ = writeln!(stdout, "{oid}");
                }
                0
            }
            Err(err) => fatal_bytes(stderr, err.to_string().as_bytes()),
        };
    }

    match merge_bases_many(&odb, &oids, opts.octopus) {
        Ok(bases) if bases.is_empty() => 1,
        Ok(bases) => {
            if opts.all {
                for oid in bases {
                    let _ = writeln!(stdout, "{oid}");
                }
            } else {
                let _ = writeln!(stdout, "{}", bases[0]);
            }
            0
        }
        Err(err) => fatal_bytes(stderr, err.to_string().as_bytes()),
    }
}

fn validate_options(opts: &Options<'_>, stderr: &mut dyn Write) -> Option<u8> {
    if opts.is_ancestor && opts.all {
        return Some(fatal_bytes(
            stderr,
            b"options '--is-ancestor' and '--all' cannot be used together",
        ));
    }
    if opts.independent && opts.all {
        return Some(fatal_bytes(
            stderr,
            b"options '--independent' and '--all' cannot be used together",
        ));
    }
    if opts.is_ancestor && opts.octopus {
        let _ = writeln!(
            stderr,
            "error: options '--octopus' and '--is-ancestor' cannot be used together"
        );
        return Some(USAGE);
    }
    if opts.independent && opts.octopus {
        let _ = writeln!(
            stderr,
            "error: options '--octopus' and '--independent' cannot be used together"
        );
        return Some(USAGE);
    }
    if opts.is_ancestor && opts.independent {
        let _ = writeln!(
            stderr,
            "error: options '--independent' and '--is-ancestor' cannot be used together"
        );
        return Some(USAGE);
    }

    if opts.is_ancestor {
        if opts.revs.len() < 2 {
            write_usage(stderr);
            return Some(USAGE);
        }
        if opts.revs.len() > 2 {
            return Some(fatal_bytes(
                stderr,
                b"--is-ancestor takes exactly two commits",
            ));
        }
    } else if opts.independent || opts.octopus {
        if opts.revs.is_empty() {
            write_usage(stderr);
            return Some(USAGE);
        }
    } else if opts.revs.len() < 2 {
        write_usage(stderr);
        return Some(USAGE);
    }

    None
}

fn resolve_all_revs(
    revs: &[&[u8]],
    odb: &Odb,
    store: &RefStore,
    repo: &Repository,
    stderr: &mut dyn Write,
) -> Result<Vec<ObjectId>, u8> {
    let mut oids = Vec::with_capacity(revs.len());
    for &rev in revs {
        let raw_oid = resolve_object_arg(odb, store, repo, rev, stderr)?;
        let peeled = match peel_tag(odb, repo.object_format(), raw_oid) {
            Ok(Some(p)) => p,
            Ok(None) => raw_oid,
            Err(msg) => return Err(fatal_bytes(stderr, msg.as_bytes())),
        };
        let hdr = match odb.read_header(&peeled) {
            Ok(hdr) => hdr,
            Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
        };
        if hdr.kind != ObjectType::Commit {
            let _ = writeln!(
                stderr,
                "error: object {raw_oid} is a {}, not a commit",
                hdr.kind
            );
            return Err(fatal_bytes(
                stderr,
                &[b"Not a valid commit name ", rev].concat(),
            ));
        }
        oids.push(peeled);
    }
    Ok(oids)
}

fn run_is_ancestor(
    odb: &Odb,
    ancestor: ObjectId,
    descendant: ObjectId,
    stderr: &mut dyn Write,
) -> u8 {
    match is_ancestor(odb, ancestor, descendant) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(err) => fatal_bytes(stderr, err.to_string().as_bytes()),
    }
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        all: false,
        octopus: false,
        is_ancestor: false,
        independent: false,
        revs: Vec::new(),
    };
    let mut after_double_dash = false;

    for raw in args {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            opts.revs.push(arg);
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            opts.revs.push(arg);
            continue;
        }

        if let Some(name) = arg.strip_prefix(b"--") {
            match name {
                b"all" => opts.all = true,
                b"no-all" => opts.all = false,
                b"octopus" => opts.octopus = true,
                b"is-ancestor" => opts.is_ancestor = true,
                b"independent" => opts.independent = true,
                b"fork-point" | b"no-fork-point" | b"help" => {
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
            continue;
        }

        for &ch in &arg[1..] {
            match ch {
                b'a' => opts.all = true,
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
    }

    ParseOutcome::Run(opts)
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git merge-base [-a | --all] <commit> <commit>...
   or: git merge-base [-a | --all] --octopus <commit>...
   or: git merge-base --is-ancestor <commit> <commit>
   or: git merge-base --independent <commit>...
   or: git merge-base --fork-point <ref> [<commit>]

    -a, --[no-]all        output all common ancestors
    --octopus             find ancestors for a single n-way merge
    --independent         list revs not reachable from others
    --is-ancestor         is the first one ancestor of the other?
    --fork-point          find where <commit> forked from reflog of <ref>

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
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git merge-base "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git merge-base "));
    }
}
