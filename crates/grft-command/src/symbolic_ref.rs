//! `git symbolic-ref` (reading): print the target of a symbolic reference.

use std::ffi::OsString;
use std::io::Write;

use grft_core::refs::{
    MAX_SYMREF_DEPTH,
    RefError,
    RefStore,
    RefTarget,
};

use crate::{
    Context,
    FATAL,
    USAGE,
    fatal_bytes,
    not_implemented,
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    ["-q", "--quiet", "--short", "--recurse"].into_iter()
}

struct Options<'a> {
    quiet: bool,
    short: bool,
    recurse: bool,
    positional: Vec<&'a [u8]>,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git symbolic-ref <args>`.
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
            let what = [b"symbolic-ref ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    let name = match opts.positional.as_slice() {
        [name] => *name,
        [_, _] => return not_implemented(stderr, Some(b"symbolic-ref <name> <ref>")),
        _ => {
            write_usage(stderr);
            return USAGE;
        }
    };

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    let target = match read_symref(&store, name, opts.recurse) {
        Ok(Some(target)) => target,
        Ok(None) => {
            if opts.quiet {
                return 1;
            }
            let msg = [b"ref ", name, b" is not a symbolic ref"].concat();
            return fatal_bytes(stderr, &msg);
        }
        Err(RefError::InvalidRefname { .. }) => {
            let msg = [b"No such ref: ", name].concat();
            return fatal_bytes(stderr, &msg);
        }
        Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
    };

    let output = if opts.short {
        match store.shorten_ref(&target, false) {
            Ok(short) => short,
            Err(err) => return fatal_bytes(stderr, err.to_string().as_bytes()),
        }
    } else {
        target
    };

    let _ = stdout.write_all(&output);
    let _ = stdout.write_all(b"\n");
    0
}

fn read_symref(store: &RefStore, name: &[u8], recurse: bool) -> Result<Option<Vec<u8>>, RefError> {
    let Some(first) = store.read_raw(name)? else {
        return Ok(None);
    };
    let RefTarget::Symbolic(mut target) = first.target else {
        return Ok(None);
    };
    if !recurse {
        return Ok(Some(target));
    }

    for _ in 1..MAX_SYMREF_DEPTH {
        match store.read_raw(&target) {
            Ok(Some(next)) => match next.target {
                RefTarget::Symbolic(next_target) => target = next_target,
                RefTarget::Direct(_) => return Ok(Some(target)),
            },
            Ok(None) | Err(RefError::InvalidRefname { .. }) => return Ok(Some(target)),
            Err(err) => return Err(err),
        }
    }

    Err(RefError::SymrefLoop {
        name: name.to_vec(),
        depth: MAX_SYMREF_DEPTH,
    })
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        quiet: false,
        short: false,
        recurse: true,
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
            match name {
                b"quiet" => opts.quiet = true,
                b"no-quiet" => opts.quiet = false,
                b"short" => opts.short = true,
                b"no-short" => opts.short = false,
                b"recurse" => opts.recurse = true,
                b"no-recurse" => opts.recurse = false,
                b"delete" | b"no-delete" | b"help" => return ParseOutcome::NotImplemented(arg),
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
                b'q' => opts.quiet = true,
                b'd' | b'm' => return ParseOutcome::NotImplemented(arg),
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
usage: git symbolic-ref [-m <reason>] <name> <ref>
   or: git symbolic-ref [-q] [--short] [--no-recurse] <name>
   or: git symbolic-ref --delete [-q] <name>

    -q, --[no-]quiet      suppress error message for non-symbolic (detached) refs
    -d, --[no-]delete     delete symbolic ref
    --[no-]short          shorten ref output
    --[no-]recurse        recursively dereference (default)
    -m <reason>           reason of the update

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
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git symbolic-ref "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git symbolic-ref "));
    }
}
