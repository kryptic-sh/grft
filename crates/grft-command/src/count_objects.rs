//! `git count-objects`: count unpacked objects and their disk consumption.

use std::ffi::OsString;
use std::io::Write;

use grft_core::odb::count_objects;
use grft_core::repo::{
    self,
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
    ["-v", "--verbose", "-H", "--human-readable"].into_iter()
}

struct Options {
    verbose: bool,
    human_readable: bool,
}

enum ParseOutcome<'a> {
    Run(Options),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git count-objects <args>`.
pub fn run(args: &[OsString], cx: &Context, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    if args.len() == 1 && args[0].as_encoded_bytes() == b"-h" {
        write_usage(stdout);
        return 0;
    }

    let found = match crate::setup(cx, true, stderr) {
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

    let opts = match parse_args(args, stderr) {
        ParseOutcome::Run(opts) => opts,
        ParseOutcome::Help => {
            write_usage(stdout);
            return 0;
        }
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"count-objects ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    let obj_dir = match crate::objects_dir(&repo, &cx.env) {
        Ok(dir) => dir,
        Err(msg) => {
            let _ = stderr.write_all(&repo::report_line("fatal", msg.as_bytes()));
            return FATAL;
        }
    };

    let counts = match count_objects(&obj_dir.fs_path, repo.object_format(), opts.verbose) {
        Ok(counts) => counts,
        Err(err) => {
            let _ = stderr.write_all(&repo::report_line("fatal", err.to_string().as_bytes()));
            return FATAL;
        }
    };

    if opts.verbose {
        for g in &counts.garbage {
            let mut full = obj_dir.display.clone();
            if !full.last().is_some_and(|&b| path::is_dir_sep(b)) {
                full.push(b'/');
            }
            full.extend_from_slice(&g.relative_path);
            let msg = [g.kind.description().as_bytes(), b": ", &full].concat();
            let _ = stderr.write_all(&repo::report_line("warning", &msg));
        }
        for err in &counts.pack_errors {
            let _ = stderr.write_all(&repo::report_line("error", err.as_bytes()));
        }

        let fmt_size = |bytes: u64| -> String {
            if opts.human_readable {
                format_human_bytes(bytes)
            } else {
                format!("{}", bytes / 1024)
            }
        };

        let _ = writeln!(stdout, "count: {}", counts.loose_count);
        let _ = writeln!(stdout, "size: {}", fmt_size(counts.loose_bytes));
        let _ = writeln!(stdout, "in-pack: {}", counts.in_pack_count);
        let _ = writeln!(stdout, "packs: {}", counts.pack_count);
        let _ = writeln!(stdout, "size-pack: {}", fmt_size(counts.pack_bytes));
        let _ = writeln!(stdout, "prune-packable: {}", counts.prune_packable_count);
        let _ = writeln!(stdout, "garbage: {}", counts.garbage.len());
        let _ = writeln!(stdout, "size-garbage: {}", fmt_size(counts.garbage_bytes));
    } else if opts.human_readable {
        let _ = writeln!(
            stdout,
            "{} objects, {}",
            counts.loose_count,
            format_human_bytes(counts.loose_bytes)
        );
    } else {
        let _ = writeln!(
            stdout,
            "{} objects, {} kilobytes",
            counts.loose_count,
            counts.loose_bytes / 1024
        );
    }

    0
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        verbose: false,
        human_readable: false,
    };
    let mut has_positional = false;
    let mut after_double_dash = false;

    for raw in args {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            has_positional = true;
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            has_positional = true;
            continue;
        }
        if let Some(name) = arg.strip_prefix(b"--") {
            match name {
                b"verbose" => opts.verbose = true,
                b"no-verbose" => opts.verbose = false,
                b"human-readable" => opts.human_readable = true,
                b"no-human-readable" => opts.human_readable = false,
                b"help" => return ParseOutcome::NotImplemented(arg),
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
                b'v' => opts.verbose = true,
                b'H' => opts.human_readable = true,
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

    if has_positional {
        write_usage(stderr);
        return ParseOutcome::Exit(USAGE);
    }

    ParseOutcome::Run(opts)
}

/// Formats `bytes` using git's IEC binary unit thresholds and rounding.
fn format_human_bytes(bytes: u64) -> String {
    if bytes > (1 << 30) {
        let whole = bytes >> 30;
        let frac = (bytes & ((1 << 30) - 1)) / 10_737_419;
        format!("{whole}.{frac:02} GiB")
    } else if bytes > (1 << 20) {
        let rounded = bytes + 5243;
        let whole = rounded >> 20;
        let frac = ((rounded & ((1 << 20) - 1)) * 100) >> 20;
        format!("{whole}.{frac:02} MiB")
    } else if bytes > (1 << 10) {
        let rounded = bytes + 5;
        let whole = rounded >> 10;
        let frac = ((rounded & ((1 << 10) - 1)) * 100) >> 10;
        format!("{whole}.{frac:02} KiB")
    } else if bytes == 1 {
        "1 byte".to_owned()
    } else {
        format!("{bytes} bytes")
    }
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git count-objects [-v] [-H | --human-readable]

    -v, --[no-]verbose    be verbose
    -H, --[no-]human-readable
                          print sizes in human readable format

"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_bytes_matches_git_thresholds_and_rounding() {
        assert_eq!(format_human_bytes(0), "0 bytes");
        assert_eq!(format_human_bytes(1), "1 byte");
        assert_eq!(format_human_bytes(2), "2 bytes");
        assert_eq!(format_human_bytes(1024), "1024 bytes");
        assert_eq!(format_human_bytes(1025), "1.00 KiB");
        assert_eq!(format_human_bytes(2151), "2.10 KiB");
        assert_eq!(format_human_bytes(12288), "12.00 KiB");
        assert_eq!(format_human_bytes(1 << 20), "1024.00 KiB");
        assert_eq!(format_human_bytes((1 << 20) + 1), "1.00 MiB");
        assert_eq!(format_human_bytes(1 << 30), "1024.00 MiB");
        assert_eq!(format_human_bytes((1 << 30) + 1), "1.00 GiB");
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_unknown_option_preserves_raw_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let args = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&args, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git count-objects "));
    }
}
