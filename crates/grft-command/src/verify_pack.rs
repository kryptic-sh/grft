//! `git verify-pack`: validate packed Git archive files.

use std::ffi::OsString;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

use grft_core::hash::ObjectFormat;
use grft_core::odb::pack::{
    PackFile,
    PackIndex,
    verify_pack,
};
use grft_core::odb::{
    DEFAULT_OBJECT_MAX_BYTES,
    OdbError,
};
use grft_core::repo::{
    self,
    DiscoverError,
    path,
};

use crate::{
    Context,
    FATAL,
    USAGE,
    not_implemented,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    ["-v", "--verbose", "-s", "--stat-only", "--object-format"].into_iter()
}

struct Options<'a> {
    verbose: bool,
    stat_only: bool,
    object_format: Option<&'a [u8]>,
    packs: Vec<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git verify-pack <args>`.
pub fn run(args: &[OsString], cx: &Context, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let opts = match parse_args(args, stderr) {
        ParseOutcome::Run(opts) => opts,
        ParseOutcome::Help => {
            write_usage(stdout);
            return 0;
        }
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"verify-pack ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    let found = match crate::setup(cx, true, stderr) {
        Ok(found) => found,
        Err(e) => {
            let _ = stderr.write_all(&repo::report_line("fatal", e.to_string().as_bytes()));
            return FATAL;
        }
    };

    let repo_format = match &found.result {
        Ok(repo) => {
            let _ = stderr.write_all(&repo::report(&found.warnings, None));
            repo.object_format()
        }
        Err(
            DiscoverError::NotARepository
            | DiscoverError::MountPoint(_)
            | DiscoverError::DubiousOwnership { .. }
            | DiscoverError::BareRepositoryNotAllowed(_),
        ) => {
            let _ = stderr.write_all(&repo::report(&found.warnings, None));
            ObjectFormat::Sha1
        }
        Err(_) => {
            let _ = stderr.write_all(&found.report());
            return 1;
        }
    };

    let cwd = match cx.env.cwd() {
        Ok(cwd) => path::from_os(cwd),
        Err(e) => {
            let message = format!(
                "Unable to read current working directory: {}",
                path::os_error_message(e)
            );
            let _ = stderr.write_all(&repo::report_line("fatal", message.as_bytes()));
            return FATAL;
        }
    };

    let mut any_failed = false;
    for raw_pack in &opts.packs {
        let (pack_arg, idx_arg) = normalize_pack_paths(raw_pack);

        let format = match opts.object_format {
            Some(b"sha1") => ObjectFormat::Sha1,
            Some(b"sha256") => ObjectFormat::Sha256,
            Some(other) => {
                let msg = [b"unknown hash algorithm '", other, b"'"].concat();
                let _ = stderr.write_all(&repo::report_line("fatal", &msg));
                if opts.verbose || opts.stat_only {
                    write_pack_status(stdout, &pack_arg, false);
                }
                any_failed = true;
                continue;
            }
            None => repo_format,
        };

        let ok = verify_one_pack(
            format,
            &cwd,
            &pack_arg,
            &idx_arg,
            opts.verbose,
            opts.stat_only,
            stdout,
            stderr,
        );
        if !ok {
            any_failed = true;
        }
    }

    u8::from(any_failed)
}

#[expect(
    clippy::too_many_arguments,
    reason = "passing resolved CLI flags, paths, and output streams directly avoids an extra single-use wrapper"
)]
fn verify_one_pack(
    format: ObjectFormat,
    cwd: &[u8],
    pack_arg: &[u8],
    idx_arg: &[u8],
    verbose: bool,
    stat_only: bool,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> bool {
    let Ok(pack_fs) = resolve_path(cwd, pack_arg) else {
        let msg = [b"Cannot open existing pack file '", idx_arg, b"'"].concat();
        let _ = stderr.write_all(&repo::report_line("fatal", &msg));
        if verbose || stat_only {
            write_pack_status(stdout, pack_arg, false);
        }
        return false;
    };
    let Ok(idx_fs) = resolve_path(cwd, idx_arg) else {
        let msg = [b"Cannot open existing pack idx file for '", idx_arg, b"'"].concat();
        let _ = stderr.write_all(&repo::report_line("fatal", &msg));
        if verbose || stat_only {
            write_pack_status(stdout, pack_arg, false);
        }
        return false;
    };

    if File::open(&pack_fs).is_err() {
        let msg = [b"Cannot open existing pack file '", idx_arg, b"'"].concat();
        let _ = stderr.write_all(&repo::report_line("fatal", &msg));
        if verbose || stat_only {
            write_pack_status(stdout, pack_arg, false);
        }
        return false;
    }

    if File::open(&idx_fs).is_err() {
        let msg = [b"Cannot open existing pack idx file for '", idx_arg, b"'"].concat();
        let _ = stderr.write_all(&repo::report_line("fatal", &msg));
        if verbose || stat_only {
            write_pack_status(stdout, pack_arg, false);
        }
        return false;
    }

    let pack = match PackFile::open(format, &pack_fs) {
        Ok(pack) => pack,
        Err(err) => {
            let _ = stderr.write_all(&repo::report_line("fatal", err.to_string().as_bytes()));
            if verbose || stat_only {
                write_pack_status(stdout, pack_arg, false);
            }
            return false;
        }
    };

    let index = match PackIndex::open(format, &idx_fs) {
        Ok(index) => index,
        Err(err) => {
            report_idx_failure(stderr, idx_arg, &err);
            if verbose || stat_only {
                write_pack_status(stdout, pack_arg, false);
            }
            return false;
        }
    };

    match verify_pack(&pack, &index, DEFAULT_OBJECT_MAX_BYTES) {
        Ok(result) => {
            if verbose && !stat_only {
                for entry in &result.entries {
                    let kind_str = entry.kind.to_string();
                    if entry.depth == 0 {
                        let _ = writeln!(
                            stdout,
                            "{} {:<6} {} {} {}",
                            entry.oid, kind_str, entry.size, entry.size_in_packfile, entry.offset
                        );
                    } else {
                        let base_oid = entry.base_oid.expect("delta entry always has base_oid");
                        let _ = writeln!(
                            stdout,
                            "{} {:<6} {} {} {} {} {}",
                            entry.oid,
                            kind_str,
                            entry.size,
                            entry.size_in_packfile,
                            entry.offset,
                            entry.depth,
                            base_oid
                        );
                    }
                }
            }
            if verbose || stat_only {
                if result.non_delta_count > 0 {
                    let word = if result.non_delta_count == 1 {
                        "object"
                    } else {
                        "objects"
                    };
                    let _ = writeln!(stdout, "non delta: {} {word}", result.non_delta_count);
                }
                for (&depth, &count) in &result.chain_histogram {
                    let word = if count == 1 { "object" } else { "objects" };
                    let _ = writeln!(stdout, "chain length = {depth}: {count} {word}");
                }
            }
            if verbose && !stat_only {
                write_pack_status(stdout, pack_arg, true);
            }
            true
        }
        Err(err) => {
            match err {
                OdbError::PackIndexCrcMismatch { .. } => report_idx_failure(stderr, idx_arg, &err),
                _ => {
                    let _ =
                        stderr.write_all(&repo::report_line("fatal", err.to_string().as_bytes()));
                }
            }
            if verbose || stat_only {
                write_pack_status(stdout, pack_arg, false);
            }
            false
        }
    }
}

fn report_idx_failure(stderr: &mut dyn Write, idx_arg: &[u8], err: &OdbError) {
    let _ = stderr.write_all(&repo::report_line("error", err.to_string().as_bytes()));
    let msg = [b"sha1 file '", idx_arg, b"' validation error"].concat();
    let _ = stderr.write_all(&repo::report_line("fatal", &msg));
}

fn write_pack_status(stdout: &mut dyn Write, pack_arg: &[u8], ok: bool) {
    let _ = stdout.write_all(pack_arg);
    let _ = stdout.write_all(if ok { b": ok\n" } else { b": bad\n" });
}

fn resolve_path(cwd: &[u8], arg: &[u8]) -> Result<PathBuf, ()> {
    let joined = path::join(cwd, arg);
    path::to_os(&joined)
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| ())
}

/// Normalizes `<pack>.idx`, `<pack>.pack`, or `<pack>` into `(pack_path, idx_path)`.
fn normalize_pack_paths(arg: &[u8]) -> (Vec<u8>, Vec<u8>) {
    if let Some(stem) = arg.strip_suffix(b".idx") {
        ([stem, b".pack"].concat(), arg.to_vec())
    } else if let Some(stem) = arg.strip_suffix(b".pack") {
        (arg.to_vec(), [stem, b".idx"].concat())
    } else {
        ([arg, b".pack"].concat(), [arg, b".idx"].concat())
    }
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        verbose: false,
        stat_only: false,
        object_format: None,
        packs: Vec::new(),
    };
    let mut after_double_dash = false;
    let mut i = 0usize;

    while let Some(raw) = args.get(i) {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            opts.packs.push(arg);
            i += 1;
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            opts.packs.push(arg);
            i += 1;
            continue;
        }
        if let Some(name) = arg.strip_prefix(b"--") {
            if let Some(val) = name.strip_prefix(b"object-format=") {
                opts.object_format = Some(val);
            } else {
                match name {
                    b"verbose" => opts.verbose = true,
                    b"no-verbose" => opts.verbose = false,
                    b"stat-only" => opts.stat_only = true,
                    b"no-stat-only" => opts.stat_only = false,
                    b"no-object-format" => opts.object_format = None,
                    b"object-format" => {
                        let Some(next) = args.get(i + 1) else {
                            let _ =
                                writeln!(stderr, "error: option `object-format' requires a value");
                            return ParseOutcome::Exit(USAGE);
                        };
                        opts.object_format = Some(next.as_encoded_bytes());
                        i += 1;
                    }
                    b"help" => return ParseOutcome::NotImplemented(arg),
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

        for &ch in &arg[1..] {
            match ch {
                b'v' => opts.verbose = true,
                b's' => opts.stat_only = true,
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

    if opts.packs.is_empty() {
        write_usage(stderr);
        return ParseOutcome::Exit(USAGE);
    }

    ParseOutcome::Run(opts)
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git verify-pack [-v | --verbose] [-s | --stat-only] [--] <pack>.idx...

    -v, --[no-]verbose    verbose
    -s, --[no-]stat-only  show statistics only
    --[no-]object-format <hash>
                          specify the hash algorithm to use

"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_idx_pack_and_stem_arguments() {
        assert_eq!(
            normalize_pack_paths(b"a/b/pack-123.idx"),
            (b"a/b/pack-123.pack".to_vec(), b"a/b/pack-123.idx".to_vec())
        );
        assert_eq!(
            normalize_pack_paths(b"a/b/pack-123.pack"),
            (b"a/b/pack-123.pack".to_vec(), b"a/b/pack-123.idx".to_vec())
        );
        assert_eq!(
            normalize_pack_paths(b"a/b/pack-123"),
            (b"a/b/pack-123.pack".to_vec(), b"a/b/pack-123.idx".to_vec())
        );
    }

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
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git verify-pack "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git verify-pack "));
    }
}
