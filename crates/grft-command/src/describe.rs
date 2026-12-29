//! `git describe`: give an object a human readable name based on an
//! available ref.

use std::ffi::OsString;
use std::io::Write;

use grft_core::object::ObjectType;
use grft_core::revision::{
    DescribeMode,
    DescribeOptions,
    describe_commit,
};

use crate::rev_diag::resolve_object_arg;
use crate::{
    Context,
    DEFAULT_ABBREV_LEN,
    FATAL,
    MIN_ABBREV_LEN,
    USAGE,
    fatal_bytes,
    not_implemented,
    open_odb,
    peel_tag,
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    [
        "--all",
        "--tags",
        "--long",
        "--first-parent",
        "--abbrev",
        "--exact-match",
        "--candidates",
        "--match",
        "--exclude",
        "--always",
    ]
    .into_iter()
}

struct Options<'a> {
    describe: DescribeOptions,
    abbrev_override: Option<Option<usize>>,
    targets: Vec<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git describe <args>`.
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

    let mut opts = match parse_args(args, stderr) {
        ParseOutcome::Run(opts) => opts,
        ParseOutcome::Help => {
            write_usage(stdout);
            return 0;
        }
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"describe ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    opts.describe.abbrev = match opts.abbrev_override {
        Some(v) => v,
        None => repo.abbrev(),
    };

    if opts.describe.long && opts.describe.abbrev == Some(0) {
        return fatal_bytes(
            stderr,
            b"options '--long' and '--abbrev=0' cannot be used together",
        );
    }

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };
    let odb = match open_odb(&repo, &cx.env) {
        Ok(odb) => odb,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    let targets: Vec<&[u8]> = if opts.targets.is_empty() {
        vec![b"HEAD"]
    } else {
        opts.targets
    };

    for target in targets {
        let oid = match resolve_object_arg(&odb, &store, &repo, target, stderr) {
            Ok(oid) => oid,
            Err(code) => return code,
        };

        let peeled = match peel_tag(&odb, repo.object_format(), oid) {
            Ok(Some(p)) => p,
            Ok(None) => oid,
            Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
        };

        match odb.read_header(&peeled) {
            Ok(hdr) if hdr.kind == ObjectType::Commit => {}
            Ok(hdr) if hdr.kind == ObjectType::Blob => {
                return not_implemented(stderr, Some(b"describe <blob>"));
            }
            Ok(_) => {
                return fatal_bytes(stderr, &[target, b" is neither a commit nor blob"].concat());
            }
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        }

        match describe_commit(&odb, &store, oid, &opts.describe) {
            Ok(res) => {
                let _ = stdout.write_all(&res.formatted);
                let _ = stdout.write_all(b"\n");
            }
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        }
    }

    0
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        describe: DescribeOptions::default(),
        abbrev_override: None,
        targets: Vec::new(),
    };
    let mut after_double_dash = false;
    let mut i = 0usize;

    while i < args.len() {
        let arg = args[i].as_encoded_bytes();
        if after_double_dash {
            opts.targets.push(arg);
            i += 1;
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            opts.targets.push(arg);
            i += 1;
            continue;
        }

        if let Some(name) = arg.strip_prefix(b"--") {
            if name == b"dirty"
                || name.starts_with(b"dirty=")
                || name == b"no-dirty"
                || name == b"broken"
                || name.starts_with(b"broken=")
                || name == b"no-broken"
                || name == b"contains"
                || name == b"no-contains"
                || name == b"debug"
                || name == b"no-debug"
                || name == b"help"
            {
                return ParseOutcome::NotImplemented(arg);
            } else if let Some(val) = name.strip_prefix(b"abbrev=") {
                match parse_abbrev(val) {
                    Some(v) => opts.abbrev_override = Some(v),
                    None => {
                        let _ =
                            writeln!(stderr, "error: option `abbrev' expects a numerical value");
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            } else if let Some(val) = name.strip_prefix(b"candidates=") {
                match parse_candidates(val) {
                    Some(n) => opts.describe.candidates = n,
                    None => {
                        let _ = writeln!(
                            stderr,
                            "error: option `candidates' expects a numerical value"
                        );
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            } else if name == b"candidates" {
                let Some(next) = args.get(i + 1) else {
                    let _ = writeln!(stderr, "error: option `candidates' requires a value");
                    write_usage(stderr);
                    return ParseOutcome::Exit(USAGE);
                };
                i += 1;
                match parse_candidates(next.as_encoded_bytes()) {
                    Some(n) => opts.describe.candidates = n,
                    None => {
                        let _ = writeln!(
                            stderr,
                            "error: option `candidates' expects a numerical value"
                        );
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            } else if let Some(pat) = name.strip_prefix(b"match=") {
                opts.describe.match_patterns.push(pat.to_vec());
            } else if name == b"match" {
                let Some(next) = args.get(i + 1) else {
                    let _ = writeln!(stderr, "error: option `match' requires a value");
                    write_usage(stderr);
                    return ParseOutcome::Exit(USAGE);
                };
                i += 1;
                opts.describe
                    .match_patterns
                    .push(next.as_encoded_bytes().to_vec());
            } else if let Some(pat) = name.strip_prefix(b"exclude=") {
                opts.describe.exclude_patterns.push(pat.to_vec());
            } else if name == b"exclude" {
                let Some(next) = args.get(i + 1) else {
                    let _ = writeln!(stderr, "error: option `exclude' requires a value");
                    write_usage(stderr);
                    return ParseOutcome::Exit(USAGE);
                };
                i += 1;
                opts.describe
                    .exclude_patterns
                    .push(next.as_encoded_bytes().to_vec());
            } else {
                match name {
                    b"all" => opts.describe.mode = DescribeMode::AllRefs,
                    b"no-all" => opts.describe.mode = DescribeMode::AnnotatedTags,
                    b"tags" => {
                        if opts.describe.mode != DescribeMode::AllRefs {
                            opts.describe.mode = DescribeMode::AllTags;
                        }
                    }
                    b"no-tags" => {
                        if opts.describe.mode == DescribeMode::AllTags {
                            opts.describe.mode = DescribeMode::AnnotatedTags;
                        }
                    }
                    b"long" => opts.describe.long = true,
                    b"no-long" => opts.describe.long = false,
                    b"first-parent" => opts.describe.first_parent = true,
                    b"no-first-parent" => opts.describe.first_parent = false,
                    b"abbrev" => opts.abbrev_override = Some(Some(DEFAULT_ABBREV_LEN)),
                    b"no-abbrev" => opts.abbrev_override = Some(Some(0)),
                    b"exact-match" => opts.describe.exact_match = true,
                    b"no-exact-match" => opts.describe.exact_match = false,
                    b"no-candidates" => opts.describe.candidates = 0,
                    b"no-match" => opts.describe.match_patterns.clear(),
                    b"no-exclude" => opts.describe.exclude_patterns.clear(),
                    b"always" => opts.describe.always = true,
                    b"no-always" => opts.describe.always = false,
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

fn parse_abbrev(raw: &[u8]) -> Option<Option<usize>> {
    let text = std::str::from_utf8(raw).ok()?;
    let n: i64 = text.parse().ok()?;
    if n == 0 {
        Some(Some(0))
    } else if n < 0 {
        Some(Some(MIN_ABBREV_LEN))
    } else {
        let len = usize::try_from(n).unwrap_or(usize::MAX);
        Some(Some(len.max(MIN_ABBREV_LEN)))
    }
}

fn parse_candidates(raw: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(raw).ok()?;
    let n: i64 = text.parse().ok()?;
    if n <= 0 {
        Some(0)
    } else {
        Some(usize::try_from(n).unwrap_or(usize::MAX))
    }
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git describe [--all] [--tags] [--contains] [--abbrev=<n>] [<commit-ish>...]
   or: git describe [--all] [--tags] [--contains] [--abbrev=<n>] --dirty[=<mark>]
   or: git describe <blob>

    --[no-]contains       find the tag that comes after the commit
    --[no-]debug          debug search strategy on stderr
    --[no-]all            use any ref
    --[no-]tags           use any tag, even unannotated
    --[no-]long           always use long format
    --[no-]first-parent   only follow first parent
    --[no-]abbrev[=<n>]   use <n> digits to display object names
    --[no-]exact-match    only output exact matches
    --[no-]candidates <n> consider <n> most recent tags (default: 10)
    --[no-]match <pattern>
                          only consider tags matching <pattern>
    --[no-]exclude <pattern>
                          do not consider tags matching <pattern>
    --[no-]always         show abbreviated commit object as fallback
    --[no-]dirty[=<mark>] append <mark> on dirty working tree (default: \"-dirty\")
    --[no-]broken[=<mark>]
                          append <mark> on broken working tree (default: \"-broken\")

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
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git describe "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git describe "));
    }
}
