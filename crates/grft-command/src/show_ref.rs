//! `git show-ref`: list references in a local repository, verify exact ref
//! names, or check ref existence.

use std::ffi::OsString;
use std::io::Write;

use grft_core::hash::{
    ObjectFormat,
    ObjectId,
};
use grft_core::odb::Odb;
use grft_core::refs::{
    RefError,
    RefStore,
    RefTarget,
};
use grft_core::repo::Repository;

use crate::{
    Context,
    DEFAULT_ABBREV_LEN,
    FATAL,
    MIN_ABBREV_LEN,
    USAGE,
    fatal_bytes,
    format_oid,
    not_implemented,
    open_odb,
    peel_tag,
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    [
        "--head",
        "--branches",
        "--heads",
        "--tags",
        "-d",
        "--dereference",
        "-s",
        "--hash",
        "--abbrev",
        "--verify",
        "--exists",
        "-q",
        "--quiet",
    ]
    .into_iter()
}

struct Options<'a> {
    head: bool,
    branches: bool,
    tags: bool,
    dereference: bool,
    hash_only: bool,
    abbrev: Option<usize>,
    verify: bool,
    exists: bool,
    quiet: bool,
    positional: Vec<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git show-ref <args>`.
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
            let what = [b"show-ref ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    if opts.verify && opts.exists {
        return fatal_bytes(
            stderr,
            b"options '--verify' and '--exists' cannot be used together",
        );
    }

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    if opts.exists {
        return run_exists(&opts, &store, stderr);
    }

    let odb = match open_odb(&repo, &cx.env) {
        Ok(odb) => odb,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    if opts.verify {
        return run_verify(&opts, &repo, &store, &odb, stdout, stderr);
    }

    run_list(&opts, &repo, &store, &odb, stdout, stderr)
}

fn run_exists(opts: &Options<'_>, store: &RefStore, stderr: &mut dyn Write) -> u8 {
    let refname = match opts.positional.as_slice() {
        [] => return fatal_bytes(stderr, b"--exists requires a reference"),
        [name] => *name,
        _ => return fatal_bytes(stderr, b"--exists requires exactly one reference"),
    };

    match store.read_raw(refname) {
        Ok(Some(_)) => 0,
        Ok(None) | Err(RefError::InvalidRefname { .. }) => {
            let _ = stderr.write_all(b"error: reference does not exist\n");
            2
        }
        Err(err) => fatal_bytes(stderr, err.to_string().as_bytes()),
    }
}

fn run_verify(
    opts: &Options<'_>,
    repo: &Repository,
    store: &RefStore,
    odb: &Odb,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    if opts.positional.is_empty() {
        return fatal_bytes(stderr, b"--verify requires a reference");
    }

    for &refname in &opts.positional {
        match store.resolve(refname) {
            Ok(Some(resolved)) => {
                if let Err(code) = print_ref_entry(
                    repo.object_format(),
                    odb,
                    refname,
                    resolved.oid,
                    resolved.peeled,
                    opts,
                    stdout,
                    stderr,
                ) {
                    return code;
                }
            }
            Ok(None) | Err(RefError::InvalidRefname { .. }) => {
                if opts.quiet {
                    return 1;
                }
                let msg = [b"'", refname, b"' - not a valid ref"].concat();
                return fatal_bytes(stderr, &msg);
            }
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        }
    }

    0
}

fn run_list(
    opts: &Options<'_>,
    repo: &Repository,
    store: &RefStore,
    odb: &Odb,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let mut found_any = false;

    if opts.head {
        match store.resolve(b"HEAD") {
            Ok(Some(resolved)) => {
                if let Err(code) = print_ref_entry(
                    repo.object_format(),
                    odb,
                    b"HEAD",
                    resolved.oid,
                    resolved.peeled,
                    opts,
                    stdout,
                    stderr,
                ) {
                    return code;
                }
                found_any = true;
            }
            Ok(None) => {}
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        }
    }

    let refs = match store.iter_refs() {
        Ok(refs) => refs,
        Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
    };

    for reference in refs {
        if (opts.branches || opts.tags)
            && !((opts.branches && reference.name.starts_with(b"refs/heads/"))
                || (opts.tags && reference.name.starts_with(b"refs/tags/")))
        {
            continue;
        }

        if !opts.positional.is_empty()
            && !opts
                .positional
                .iter()
                .any(|pat| matches_pattern(&reference.name, pat))
        {
            continue;
        }

        let (oid, peeled) = match reference.target {
            RefTarget::Direct(oid) => (oid, reference.peeled),
            RefTarget::Symbolic(_) => match store.resolve(&reference.name) {
                Ok(Some(resolved)) => (resolved.oid, resolved.peeled),
                Ok(None) => continue,
                Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
            },
        };

        if let Err(code) = print_ref_entry(
            repo.object_format(),
            odb,
            &reference.name,
            oid,
            peeled,
            opts,
            stdout,
            stderr,
        ) {
            return code;
        }
        found_any = true;
    }

    u8::from(!found_any)
}

#[expect(
    clippy::too_many_arguments,
    reason = "printing one ref entry needs format, odb, ref fields, options, and both streams"
)]
fn print_ref_entry(
    format: ObjectFormat,
    odb: &Odb,
    name: &[u8],
    oid: ObjectId,
    packed_peeled: Option<ObjectId>,
    opts: &Options<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    let exists = !oid.is_null()
        && odb
            .exists(&oid)
            .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
    if !exists {
        let hex = oid.to_string();
        let msg = [b"git show-ref: bad ref ", name, b" (", hex.as_bytes(), b")"].concat();
        return Err(fatal_bytes(stderr, &msg));
    }

    if opts.quiet {
        return Ok(());
    }

    let formatted = format_oid(&oid, opts.abbrev);
    let _ = stdout.write_all(formatted.as_bytes());
    if !opts.hash_only {
        let _ = stdout.write_all(b" ");
        let _ = stdout.write_all(name);
    }
    let _ = stdout.write_all(b"\n");

    if opts.dereference {
        let peeled = match packed_peeled {
            Some(p) => Some(p),
            None => peel_tag(odb, format, oid).map_err(|e| fatal_bytes(stderr, e.as_bytes()))?,
        };
        if let Some(peeled_oid) = peeled {
            let peeled_hex = format_oid(&peeled_oid, opts.abbrev);
            let _ = stdout.write_all(peeled_hex.as_bytes());
            let _ = stdout.write_all(b" ");
            let _ = stdout.write_all(name);
            let _ = stdout.write_all(b"^{}\n");
        }
    }

    Ok(())
}

/// Matches a `show-ref` pattern against `refname` by exact equality or a `/`-boundary suffix.
fn matches_pattern(refname: &[u8], pattern: &[u8]) -> bool {
    if refname == pattern {
        return true;
    }
    refname.len() > pattern.len()
        && refname.ends_with(pattern)
        && refname[refname.len() - pattern.len() - 1] == b'/'
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        head: false,
        branches: false,
        tags: false,
        dereference: false,
        hash_only: false,
        abbrev: None,
        verify: false,
        exists: false,
        quiet: false,
        positional: Vec::new(),
    };
    let mut after_double_dash = false;

    for raw in args {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            opts.positional.push(arg);
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            opts.positional.push(arg);
            continue;
        }

        if let Some(name) = arg.strip_prefix(b"--") {
            if let Some(val) = name.strip_prefix(b"hash=") {
                match parse_abbrev_value(val) {
                    Some(abbrev) => {
                        opts.hash_only = true;
                        opts.abbrev = abbrev;
                    }
                    None => {
                        let _ = writeln!(stderr, "error: option `hash' expects a numerical value");
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            } else if let Some(val) = name.strip_prefix(b"abbrev=") {
                match parse_abbrev_value(val) {
                    Some(abbrev) => opts.abbrev = abbrev,
                    None => {
                        let _ =
                            writeln!(stderr, "error: option `abbrev' expects a numerical value");
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            } else if name == b"exclude-existing"
                || name.starts_with(b"exclude-existing=")
                || name == b"no-exclude-existing"
                || name == b"help"
            {
                return ParseOutcome::NotImplemented(arg);
            } else {
                match name {
                    b"head" => opts.head = true,
                    b"no-head" => opts.head = false,
                    b"branches" | b"heads" => opts.branches = true,
                    b"no-branches" | b"no-heads" => opts.branches = false,
                    b"tags" => opts.tags = true,
                    b"no-tags" => opts.tags = false,
                    b"dereference" => opts.dereference = true,
                    b"no-dereference" => opts.dereference = false,
                    b"hash" | b"no-hash" => opts.hash_only = true,
                    b"abbrev" => opts.abbrev = Some(DEFAULT_ABBREV_LEN),
                    b"no-abbrev" => opts.abbrev = None,
                    b"verify" => opts.verify = true,
                    b"no-verify" => opts.verify = false,
                    b"exists" => opts.exists = true,
                    b"no-exists" => opts.exists = false,
                    b"quiet" => opts.quiet = true,
                    b"no-quiet" => opts.quiet = false,
                    _ => {
                        let _ = stderr.write_all(b"error: unknown option `");
                        let _ = stderr.write_all(name);
                        let _ = stderr.write_all(b"'\n");
                        write_usage(stderr);
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            }
            continue;
        }

        for (idx, &ch) in arg[1..].iter().enumerate() {
            match ch {
                b'd' => opts.dereference = true,
                b's' => {
                    opts.hash_only = true;
                    let rest = &arg[1 + idx + 1..];
                    if !rest.is_empty() {
                        match parse_abbrev_value(rest) {
                            Some(abbrev) => opts.abbrev = abbrev,
                            None => {
                                let _ = writeln!(
                                    stderr,
                                    "error: option `hash' expects a numerical value"
                                );
                                return ParseOutcome::Exit(USAGE);
                            }
                        }
                        break;
                    }
                }
                b'q' => opts.quiet = true,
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

fn parse_abbrev_value(val: &[u8]) -> Option<Option<usize>> {
    let text = std::str::from_utf8(val).ok()?;
    let n: i64 = text.parse().ok()?;
    if n == 0 {
        Some(None)
    } else if n < 0 {
        Some(Some(MIN_ABBREV_LEN))
    } else {
        let len = usize::try_from(n).unwrap_or(usize::MAX);
        Some(Some(len.max(MIN_ABBREV_LEN)))
    }
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git show-ref [--head] [-d | --dereference]
                    [-s | --hash[=<n>]] [--abbrev[=<n>]] [--branches] [--tags]
                    [--] [<pattern>...]
   or: git show-ref --verify [-q | --quiet] [-d | --dereference]
                    [-s | --hash[=<n>]] [--abbrev[=<n>]]
                    [--] [<ref>...]
   or: git show-ref --exclude-existing[=<pattern>]
   or: git show-ref --exists <ref>

    --[no-]tags           only show tags (can be combined with --branches)
    --[no-]branches       only show branches (can be combined with --tags)
    --[no-]exists         check for reference existence without resolving
    --[no-]verify         stricter reference checking, requires exact ref path
    --[no-]head           show the HEAD reference, even if it would be filtered out
    -d, --[no-]dereference
                          dereference tags into object IDs
    -s, --[no-]hash[=<n>] only show SHA1 hash using <n> digits
    --[no-]abbrev[=<n>]   use <n> digits to display object names
    -q, --[no-]quiet      do not print results to stdout (useful with --verify)
    --exclude-existing[=<pattern>]
                          show refs from stdin that aren't in local repository

"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn non_utf8_unknown_option_and_switch_preserve_raw_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let opt = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&opt, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git show-ref "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git show-ref "));
    }
}
