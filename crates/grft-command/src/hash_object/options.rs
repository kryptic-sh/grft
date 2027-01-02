//! `hash-object`'s command line, read as git's option parser reads it:
//! long names may be cut short while they stay unambiguous, and options may
//! follow files.

use std::ffi::OsString;
use std::io::Write;

use crate::USAGE;

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    [
        "-t",
        "-w",
        "--stdin",
        "--stdin-paths",
        "--no-filters",
        "--literally",
        "--path",
    ]
    .into_iter()
}

const USAGE_TEXT: &str = "\
usage: git hash-object [-t <type>] [-w] [--path=<file> | --no-filters]
                       [--stdin [--literally]] [--] <file>...
   or: git hash-object [-t <type>] [-w] --stdin-paths [--no-filters]

    -t <type>             object type
    -w                    write the object into the object database
    --[no-]stdin          read the object from stdin
    --[no-]stdin-paths    read file names from stdin
    --no-filters          store file as is without filters
    --filters             opposite of --no-filters
    --[no-]literally      just hash any random garbage to create corrupt objects for debugging Git
    --[no-]path <file>    process file as it were from this path

";

pub(super) fn write_usage(out: &mut dyn Write) {
    let _ = out.write_all(USAGE_TEXT.as_bytes());
}

/// The parsed command line.
pub(super) struct Options<'a> {
    /// `-t`, which git reads only when it has an object to hash.
    pub kind: &'a [u8],
    pub write: bool,
    /// How often `--stdin` is set.
    pub stdin: u32,
    pub stdin_paths: bool,
    pub no_filters: bool,
    pub literally: bool,
    pub path: Option<&'a [u8]>,
    pub files: Vec<&'a [u8]>,
}

impl Options<'_> {
    /// The path git converts `file`'s content for, and names it by in a
    /// failure: `--path`'s if given, and none with `--no-filters`.
    pub(super) fn vpath<'p>(&self, path: Option<&'p [u8]>, file: &'p [u8]) -> Option<&'p [u8]> {
        (!self.no_filters).then(|| path.unwrap_or(file))
    }

    /// git's message for options that do not go together.
    pub(super) fn conflict(&self) -> Option<&'static str> {
        if self.stdin_paths {
            if self.stdin > 0 {
                Some("Can't use --stdin-paths with --stdin")
            } else if !self.files.is_empty() {
                Some("Can't specify files with --stdin-paths")
            } else if self.path.is_some() {
                Some("Can't use --stdin-paths with --path")
            } else {
                None
            }
        } else if self.path.is_some() && self.no_filters {
            Some("Can't use --path with --no-filters")
        } else if self.stdin > 1 {
            Some("Multiple --stdin arguments are not supported")
        } else {
            None
        }
    }
}

/// Why parsing ends the command.
pub(super) enum Stop<'a> {
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Long {
    Stdin,
    StdinPaths,
    NoFilters,
    Literally,
    Path,
}

/// The long options in the order git lists them, which an ambiguity's
/// message depends on.
const LONG: [(&str, Long); 5] = [
    ("stdin", Long::Stdin),
    ("stdin-paths", Long::StdinPaths),
    ("no-filters", Long::NoFilters),
    ("literally", Long::Literally),
    ("path", Long::Path),
];

/// A long option a name stands for, set or unset.
#[derive(Clone, Copy)]
struct Match {
    long: &'static str,
    option: Long,
    set: bool,
}

impl Match {
    /// The name git's messages give it.
    fn name(self) -> String {
        if self.set {
            self.long.to_owned()
        } else {
            format!("no-{}", self.long)
        }
    }
}

enum Found {
    One(Match),
    None,
    /// git names the last two that fit.
    Ambiguous(Match, Match),
}

/// What the long option `whole` (without its `--`), whose name ends at
/// `name_len`, stands for.
fn find_long(whole: &[u8], name_len: usize) -> Found {
    let name = &whole[..name_len];
    let mut fits = Vec::new();
    for (long, option) in LONG {
        let found = |set| Match { long, option, set };
        // An option whose own name starts `no-` is unset by the rest of it,
        // and that rest is what its abbreviations are taken from.
        let stripped = long.strip_prefix("no-").map(str::as_bytes);
        let plain = stripped.is_none();
        let base = stripped.unwrap_or(long.as_bytes());
        let negated = name.strip_prefix(b"no-");
        if name == long.as_bytes() {
            return Found::One(found(true));
        }
        if negated == Some(long.as_bytes()) || stripped == Some(name) {
            return Found::One(found(false));
        }
        if base.starts_with(name) {
            fits.push(found(plain));
        }
        // A start of `no-` itself, with no value after it, fits every option.
        if b"no-".starts_with(whole) {
            fits.push(found(!plain));
        }
        if let Some(rest) = negated {
            if base.starts_with(rest) {
                fits.push(found(!plain));
            }
            // `no-no-...` unsets an option whose own name starts `no-`.
            if !plain
                && rest
                    .strip_prefix(b"no-")
                    .is_some_and(|rest| base.starts_with(rest))
            {
                fits.push(found(false));
            }
        }
    }
    match fits[..] {
        [] => Found::None,
        [one] => Found::One(one),
        [.., a, b] => Found::Ambiguous(a, b),
    }
}

fn usage_error<'a>(stderr: &mut dyn Write, message: &[u8]) -> Stop<'a> {
    let _ = stderr.write_all(&[b"error: ", message, b"\n"].concat());
    write_usage(stderr);
    Stop::Exit(USAGE)
}

/// An error git prints without the usage.
fn error<'a>(stderr: &mut dyn Write, message: &str) -> Stop<'a> {
    let _ = writeln!(stderr, "error: {message}");
    Stop::Exit(USAGE)
}

pub(super) fn parse<'a>(
    args: &'a [OsString],
    stderr: &mut dyn Write,
) -> Result<Options<'a>, Stop<'a>> {
    let mut options = Options {
        kind: b"blob",
        write: false,
        stdin: 0,
        stdin_paths: false,
        no_filters: false,
        literally: false,
        path: None,
        files: Vec::new(),
    };
    let mut args = args.iter().map(|a| a.as_encoded_bytes());
    while let Some(arg) = args.next() {
        if arg == b"--" || arg == b"--end-of-options" {
            options.files.extend(args);
            break;
        }
        if arg == b"--help-all" {
            return Err(Stop::Help);
        }
        if arg == b"--help" || arg.starts_with(b"--git-completion-helper") {
            return Err(Stop::NotImplemented(arg));
        }
        if let Some(whole) = arg.strip_prefix(b"--") {
            let equals = whole.iter().position(|&b| b == b'=');
            let value = equals.map(|i| &whole[i + 1..]);
            let found = match find_long(whole, equals.unwrap_or(whole.len())) {
                Found::One(found) => found,
                Found::None => {
                    let message = [b"unknown option `", whole, b"'"].concat();
                    return Err(usage_error(stderr, &message));
                }
                Found::Ambiguous(a, b) => {
                    let mut message = b"ambiguous option: ".to_vec();
                    message.extend_from_slice(whole);
                    let _ = write!(message, " (could be --{} or --{})", a.name(), b.name());
                    return Err(usage_error(stderr, &message));
                }
            };
            if value.is_some() && !(found.option == Long::Path && found.set) {
                let message = format!("option `{}' takes no value", found.name());
                return Err(error(stderr, &message));
            }
            match found.option {
                Long::Stdin if found.set => options.stdin = options.stdin.saturating_add(1),
                Long::Stdin => options.stdin = 0,
                Long::StdinPaths => options.stdin_paths = found.set,
                Long::NoFilters => options.no_filters = found.set,
                Long::Literally => options.literally = found.set,
                Long::Path if !found.set => options.path = None,
                Long::Path => {
                    let Some(value) = value.or_else(|| args.next()) else {
                        return Err(error(stderr, "option `path' requires a value"));
                    };
                    options.path = Some(value);
                }
            }
            continue;
        }
        let Some(switches) = arg.strip_prefix(b"-").filter(|s| !s.is_empty()) else {
            options.files.push(arg);
            continue;
        };
        for (i, &switch) in switches.iter().enumerate() {
            match switch {
                b'w' => options.write = true,
                b'h' => return Err(Stop::Help),
                b't' => {
                    let attached = Some(&switches[i + 1..]).filter(|v| !v.is_empty());
                    let Some(value) = attached.or_else(|| args.next()) else {
                        return Err(error(stderr, "switch `t' requires a value"));
                    };
                    options.kind = value;
                    break;
                }
                // git reads a `-` among the switches as the start of a long
                // name, and knows none there.
                b'-' => {
                    let message = [b"unknown option `", &switches[i + 1..], b"'"].concat();
                    return Err(usage_error(stderr, &message));
                }
                _ if switch.is_ascii() => {
                    let message = [b"unknown switch `", &[switch][..], b"'"].concat();
                    return Err(usage_error(stderr, &message));
                }
                _ => {
                    let message = [b"unknown non-ascii option in string: `", arg, b"'"].concat();
                    return Err(usage_error(stderr, &message));
                }
            }
        }
    }
    Ok(options)
}
