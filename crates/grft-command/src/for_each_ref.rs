//! `git for-each-ref`: iterate over repository references with filtering,
//! sorting, and custom `--format` output.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::io::Write;

use grft_core::config::wildmatch::{
    Flags,
    wildmatch,
};
use grft_core::hash::ObjectId;
use grft_core::object::ObjectType;
use grft_core::odb::{
    Odb,
    OdbError,
};
use grft_core::refs::{
    RefStore,
    RefTarget,
};
use grft_core::repo;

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
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    ["--format", "--count", "--sort"].into_iter()
}

const DEFAULT_FORMAT: &[u8] = b"%(objectname) %(objecttype)\t%(refname)";

struct Options<'a> {
    format: &'a [u8],
    count: Option<usize>,
    sort_keys: Vec<SortKey>,
    patterns: Vec<&'a [u8]>,
}

#[derive(Clone, Copy)]
enum SortField {
    Refname,
    Objectname,
    Objecttype,
    Objectsize,
    Symref,
    Head,
}

#[derive(Clone, Copy)]
struct SortKey {
    field: SortField,
    descending: bool,
}

enum Atom {
    Refname,
    RefnameShort,
    RefnameStrip(isize),
    Objectname(Option<usize>),
    Objecttype,
    Objectsize,
    Symref,
    SymrefShort,
    Head,
}

enum FormatToken {
    Literal(Vec<u8>),
    Atom(Atom),
}

struct RefEntry {
    name: Vec<u8>,
    short_name: Option<Vec<u8>>,
    oid: ObjectId,
    object_type: Option<ObjectType>,
    object_size: Option<u64>,
    symref: Option<Vec<u8>>,
    short_symref: Option<Vec<u8>>,
    is_head: bool,
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git for-each-ref <args>`.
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
            let what = [b"for-each-ref ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    let tokens = match parse_format(opts.format, stderr) {
        Ok(tokens) => tokens,
        Err(code) => return code,
    };

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    let needs_header = tokens
        .iter()
        .any(|t| matches!(t, FormatToken::Atom(Atom::Objecttype | Atom::Objectsize)))
        || opts
            .sort_keys
            .iter()
            .any(|k| matches!(k.field, SortField::Objecttype | SortField::Objectsize));
    let needs_refname_short = tokens
        .iter()
        .any(|t| matches!(t, FormatToken::Atom(Atom::RefnameShort)));
    let needs_symref_short = tokens
        .iter()
        .any(|t| matches!(t, FormatToken::Atom(Atom::SymrefShort)));

    let odb = if needs_header {
        match open_odb(&repo, &cx.env) {
            Ok(odb) => Some(odb),
            Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
        }
    } else {
        None
    };

    let mut entries = match collect_entries(
        &store,
        odb.as_ref(),
        &opts.patterns,
        needs_refname_short,
        needs_symref_short,
        stderr,
    ) {
        Ok(entries) => entries,
        Err(code) => return code,
    };

    for key in &opts.sort_keys {
        entries.sort_by(|a, b| compare_entries(a, b, *key));
    }

    if let Some(limit) = opts.count
        && limit > 0
    {
        entries.truncate(limit);
    }

    for entry in &entries {
        write_formatted(&tokens, entry, stdout);
    }

    0
}

fn collect_entries(
    store: &RefStore,
    odb: Option<&Odb>,
    patterns: &[&[u8]],
    needs_refname_short: bool,
    needs_symref_short: bool,
    stderr: &mut dyn Write,
) -> Result<Vec<RefEntry>, u8> {
    let head_branch = match store.resolve(b"HEAD") {
        Ok(Some(resolved)) if !resolved.symref_chain.is_empty() => Some(resolved.name),
        Ok(_) => None,
        Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
    };

    let refs = store
        .iter_refs()
        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;

    let mut entries = Vec::new();
    for reference in refs {
        if !patterns.is_empty()
            && !patterns
                .iter()
                .any(|pat| matches_pattern(pat, &reference.name))
        {
            continue;
        }

        let (oid, symref) = match reference.target {
            RefTarget::Direct(oid) => (oid, None),
            RefTarget::Symbolic(_) => match store.resolve(&reference.name) {
                Ok(Some(resolved)) => (resolved.oid, Some(resolved.name)),
                Ok(None) => continue,
                Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
            },
        };

        if oid.is_null() {
            let msg = [b"ignoring broken ref ", reference.name.as_slice()].concat();
            let _ = stderr.write_all(&repo::report_line("warning", &msg));
            continue;
        }

        let (object_type, object_size) = if let Some(odb) = odb {
            match odb.read_header(&oid) {
                Ok(hdr) => (Some(hdr.kind), Some(hdr.size)),
                Err(OdbError::NotFound(_)) => {
                    let hex = oid.to_string();
                    let msg = [
                        b"missing object ",
                        hex.as_bytes(),
                        b" for ",
                        reference.name.as_slice(),
                    ]
                    .concat();
                    return Err(fatal_bytes(stderr, &msg));
                }
                Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
            }
        } else {
            (None, None)
        };

        let short_name = if needs_refname_short {
            Some(
                store
                    .shorten_ref(&reference.name, true)
                    .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?,
            )
        } else {
            None
        };

        let short_symref = if needs_symref_short {
            match symref.as_deref() {
                Some(target) => Some(
                    store
                        .shorten_ref(target, true)
                        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?,
                ),
                None => None,
            }
        } else {
            None
        };

        let is_head = head_branch.as_deref() == Some(reference.name.as_slice());

        entries.push(RefEntry {
            name: reference.name,
            short_name,
            oid,
            object_type,
            object_size,
            symref,
            short_symref,
            is_head,
        });
    }

    Ok(entries)
}

fn compare_entries(a: &RefEntry, b: &RefEntry, key: SortKey) -> Ordering {
    let ord = match key.field {
        SortField::Refname => a.name.cmp(&b.name),
        SortField::Objectname => a.oid.cmp(&b.oid),
        SortField::Objecttype => {
            let ta = a.object_type.map_or("", ObjectType::as_str);
            let tb = b.object_type.map_or("", ObjectType::as_str);
            ta.cmp(tb)
        }
        SortField::Objectsize => a.object_size.cmp(&b.object_size),
        SortField::Symref => a
            .symref
            .as_deref()
            .unwrap_or_default()
            .cmp(b.symref.as_deref().unwrap_or_default()),
        SortField::Head => {
            let ha = if a.is_head { b'*' } else { b' ' };
            let hb = if b.is_head { b'*' } else { b' ' };
            ha.cmp(&hb)
        }
    };
    if key.descending { ord.reverse() } else { ord }
}

fn write_formatted(tokens: &[FormatToken], entry: &RefEntry, stdout: &mut dyn Write) {
    for token in tokens {
        match token {
            FormatToken::Literal(bytes) => {
                let _ = stdout.write_all(bytes);
            }
            FormatToken::Atom(atom) => match atom {
                Atom::Refname => {
                    let _ = stdout.write_all(&entry.name);
                }
                Atom::RefnameShort => {
                    let short = entry.short_name.as_deref().unwrap_or(&entry.name);
                    let _ = stdout.write_all(short);
                }
                Atom::RefnameStrip(count) => {
                    let _ = stdout.write_all(strip_components(&entry.name, *count));
                }
                Atom::Objectname(abbrev) => {
                    let hex = format_oid(&entry.oid, *abbrev);
                    let _ = stdout.write_all(hex.as_bytes());
                }
                Atom::Objecttype => {
                    if let Some(kind) = entry.object_type {
                        let _ = stdout.write_all(kind.as_bytes());
                    }
                }
                Atom::Objectsize => {
                    if let Some(size) = entry.object_size {
                        let _ = write!(stdout, "{size}");
                    }
                }
                Atom::Symref => {
                    if let Some(sym) = &entry.symref {
                        let _ = stdout.write_all(sym);
                    }
                }
                Atom::SymrefShort => {
                    if let Some(sym) = &entry.short_symref {
                        let _ = stdout.write_all(sym);
                    }
                }
                Atom::Head => {
                    let _ = stdout.write_all(if entry.is_head { b"*" } else { b" " });
                }
            },
        }
    }
    let _ = stdout.write_all(b"\n");
}

fn strip_components(mut name: &[u8], count: isize) -> &[u8] {
    if count >= 0 {
        for _ in 0..count.cast_unsigned() {
            if let Some(pos) = name.iter().position(|&b| b == b'/') {
                name = &name[pos + 1..];
            } else {
                return b"";
            }
        }
        return name;
    }

    let keep = count.unsigned_abs();
    let mut seen = 0usize;
    for (idx, &b) in name.iter().enumerate().rev() {
        if b == b'/' {
            seen += 1;
            if seen == keep {
                return &name[idx + 1..];
            }
        }
    }
    name
}

/// Matches a `for-each-ref` pattern: pathname wildmatch when glob metacharacters
/// are present, otherwise component-aligned prefix match.
fn matches_pattern(pat: &[u8], refname: &[u8]) -> bool {
    if pat.is_empty() {
        return false;
    }
    if pat.iter().any(|&b| matches!(b, b'*' | b'?' | b'[' | b'\\')) {
        wildmatch(pat, refname, Flags::default())
    } else if pat.ends_with(b"/") {
        refname.starts_with(pat)
    } else {
        refname == pat
            || (refname.len() > pat.len() && refname.starts_with(pat) && refname[pat.len()] == b'/')
    }
}

fn parse_format(fmt: &[u8], stderr: &mut dyn Write) -> Result<Vec<FormatToken>, u8> {
    let mut tokens = Vec::new();
    let mut lit = Vec::new();
    let mut i = 0usize;

    while i < fmt.len() {
        if fmt[i] != b'%' {
            lit.push(fmt[i]);
            i += 1;
            continue;
        }
        if i + 1 >= fmt.len() {
            lit.push(b'%');
            i += 1;
            continue;
        }
        match fmt[i + 1] {
            b'%' => {
                lit.push(b'%');
                i += 2;
            }
            b'(' => {
                let start = i + 2;
                let Some(rel_end) = fmt[start..].iter().position(|&b| b == b')') else {
                    let _ = stderr.write_all(b"error: malformed format string ");
                    let _ = stderr.write_all(&fmt[i..]);
                    let _ = stderr.write_all(b"\n");
                    write_usage(stderr);
                    return Err(USAGE);
                };
                if !lit.is_empty() {
                    tokens.push(FormatToken::Literal(std::mem::take(&mut lit)));
                }
                let atom_bytes = &fmt[start..start + rel_end];
                let atom = parse_atom(atom_bytes, stderr)?;
                tokens.push(FormatToken::Atom(atom));
                i = start + rel_end + 1;
            }
            _ => {
                if i + 2 < fmt.len()
                    && let (Some(hi), Some(lo)) = (hex_nibble(fmt[i + 1]), hex_nibble(fmt[i + 2]))
                {
                    lit.push((hi << 4) | lo);
                    i += 3;
                } else {
                    lit.push(b'%');
                    i += 1;
                }
            }
        }
    }

    if !lit.is_empty() {
        tokens.push(FormatToken::Literal(lit));
    }
    Ok(tokens)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_atom(raw: &[u8], stderr: &mut dyn Write) -> Result<Atom, u8> {
    match raw {
        b"refname" => Ok(Atom::Refname),
        b"refname:short" => Ok(Atom::RefnameShort),
        b"objectname" => Ok(Atom::Objectname(None)),
        b"objectname:short" => Ok(Atom::Objectname(Some(DEFAULT_ABBREV_LEN))),
        b"objecttype" => Ok(Atom::Objecttype),
        b"objectsize" => Ok(Atom::Objectsize),
        b"symref" => Ok(Atom::Symref),
        b"symref:short" => Ok(Atom::SymrefShort),
        b"HEAD" => Ok(Atom::Head),
        _ => {
            if let Some(val) = raw.strip_prefix(b"objectname:short=") {
                let parsed = std::str::from_utf8(val)
                    .ok()
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|&n| n > 0);
                let Some(n) = parsed else {
                    let msg = [
                        b"positive value expected '",
                        val,
                        b"' in %(objectname:short=",
                        val,
                        b")",
                    ]
                    .concat();
                    return Err(fatal_bytes(stderr, &msg));
                };
                return Ok(Atom::Objectname(Some(n.max(MIN_ABBREV_LEN))));
            }
            if let Some(val) = raw
                .strip_prefix(b"refname:lstrip=")
                .or_else(|| raw.strip_prefix(b"refname:strip="))
            {
                let Ok(n) = std::str::from_utf8(val)
                    .map_err(|_| ())
                    .and_then(|s| s.parse::<isize>().map_err(|_| ()))
                else {
                    let msg = [b"Integer value expected refname:lstrip=", val].concat();
                    return Err(fatal_bytes(stderr, &msg));
                };
                return Ok(Atom::RefnameStrip(n));
            }
            let msg = [b"unknown field name: ", raw].concat();
            Err(fatal_bytes(stderr, &msg))
        }
    }
}

fn parse_sort_key(raw: &[u8], stderr: &mut dyn Write) -> Result<SortKey, u8> {
    let (descending, name) = match raw.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let field = match name {
        b"refname" => SortField::Refname,
        b"objectname" => SortField::Objectname,
        b"objecttype" => SortField::Objecttype,
        b"objectsize" => SortField::Objectsize,
        b"symref" => SortField::Symref,
        b"HEAD" => SortField::Head,
        _ => {
            let msg = [b"unknown field name: ", name].concat();
            return Err(fatal_bytes(stderr, &msg));
        }
    };
    Ok(SortKey { field, descending })
}

fn parse_count_value(raw: &[u8], stderr: &mut dyn Write) -> Result<usize, u8> {
    let negative = raw.starts_with(b"-");
    let mag = raw.strip_prefix(b"-").unwrap_or(raw);
    let Some(val) = parse_scaled_usize(mag) else {
        let _ = writeln!(
            stderr,
            "error: option `count' expects an integer value with an optional k/m/g suffix"
        );
        return Err(USAGE);
    };
    if negative {
        let _ = stderr.write_all(b"error: invalid --count argument: `");
        let _ = stderr.write_all(raw);
        let _ = stderr.write_all(b"'\n");
        write_usage(stderr);
        return Err(USAGE);
    }
    Ok(val)
}

fn parse_scaled_usize(raw: &[u8]) -> Option<usize> {
    if raw.is_empty() {
        return None;
    }
    let (digits, mult) = match raw.last().copied() {
        Some(b'k' | b'K') => (&raw[..raw.len() - 1], 1024usize),
        Some(b'm' | b'M') => (&raw[..raw.len() - 1], 1024 * 1024),
        Some(b'g' | b'G') => (&raw[..raw.len() - 1], 1024 * 1024 * 1024),
        _ => (raw, 1usize),
    };
    let text = std::str::from_utf8(digits).ok()?;
    let base: usize = text.parse().ok()?;
    base.checked_mul(mult)
}

fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options {
        format: DEFAULT_FORMAT,
        count: None,
        sort_keys: Vec::new(),
        patterns: Vec::new(),
    };
    let mut after_double_dash = false;
    let mut i = 0usize;

    while let Some(raw) = args.get(i) {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            opts.patterns.push(arg);
            i += 1;
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            opts.patterns.push(arg);
            i += 1;
            continue;
        }

        if let Some(name) = arg.strip_prefix(b"--") {
            if let Some(val) = name.strip_prefix(b"format=") {
                opts.format = val;
            } else if let Some(val) = name.strip_prefix(b"count=") {
                match parse_count_value(val, stderr) {
                    Ok(n) => opts.count = Some(n),
                    Err(code) => return ParseOutcome::Exit(code),
                }
            } else if let Some(val) = name.strip_prefix(b"sort=") {
                match parse_sort_key(val, stderr) {
                    Ok(key) => opts.sort_keys.push(key),
                    Err(code) => return ParseOutcome::Exit(code),
                }
            } else if is_unimplemented_long(name) {
                return ParseOutcome::NotImplemented(arg);
            } else {
                match name {
                    b"no-format" => opts.format = DEFAULT_FORMAT,
                    b"format" => {
                        let Some(next) = args.get(i + 1) else {
                            let _ = writeln!(stderr, "error: option `format' requires a value");
                            write_usage(stderr);
                            return ParseOutcome::Exit(USAGE);
                        };
                        opts.format = next.as_encoded_bytes();
                        i += 1;
                    }
                    b"no-count" => opts.count = None,
                    b"count" => {
                        let Some(next) = args.get(i + 1) else {
                            let _ = writeln!(stderr, "error: option `count' requires a value");
                            write_usage(stderr);
                            return ParseOutcome::Exit(USAGE);
                        };
                        match parse_count_value(next.as_encoded_bytes(), stderr) {
                            Ok(n) => opts.count = Some(n),
                            Err(code) => return ParseOutcome::Exit(code),
                        }
                        i += 1;
                    }
                    b"no-sort" => opts.sort_keys.clear(),
                    b"sort" => {
                        let Some(next) = args.get(i + 1) else {
                            let _ = writeln!(stderr, "error: option `sort' requires a value");
                            write_usage(stderr);
                            return ParseOutcome::Exit(USAGE);
                        };
                        match parse_sort_key(next.as_encoded_bytes(), stderr) {
                            Ok(key) => opts.sort_keys.push(key),
                            Err(code) => return ParseOutcome::Exit(code),
                        }
                        i += 1;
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
                b's' | b'p' => return ParseOutcome::NotImplemented(arg),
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

fn is_unimplemented_long(name: &[u8]) -> bool {
    const EXACT: &[&[u8]] = &[
        b"shell",
        b"no-shell",
        b"perl",
        b"no-perl",
        b"python",
        b"no-python",
        b"tcl",
        b"no-tcl",
        b"omit-empty",
        b"no-omit-empty",
        b"start-after",
        b"no-start-after",
        b"color",
        b"no-color",
        b"exclude",
        b"no-exclude",
        b"points-at",
        b"no-points-at",
        b"merged",
        b"no-merged",
        b"contains",
        b"no-contains",
        b"ignore-case",
        b"no-ignore-case",
        b"stdin",
        b"no-stdin",
        b"include-root-refs",
        b"no-include-root-refs",
        b"help",
    ];
    const PREFIXES: &[&[u8]] = &[
        b"start-after=",
        b"color=",
        b"exclude=",
        b"points-at=",
        b"merged=",
        b"no-merged=",
        b"contains=",
        b"no-contains=",
    ];
    EXACT.contains(&name) || PREFIXES.iter().any(|p| name.starts_with(p))
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git for-each-ref [--count=<count>] [--shell|--perl|--python|--tcl]
                                [(--sort=<key>)...] [--format=<format>]
                                [--include-root-refs] [--points-at=<object>]
                                [--merged[=<object>]] [--no-merged[=<object>]]
                                [--contains[=<object>]] [--no-contains[=<object>]]
                                [(--exclude=<pattern>)...] [--start-after=<marker>]
                                [ --stdin | (<pattern>...)]

    -s, --[no-]shell      quote placeholders suitably for shells
    -p, --[no-]perl       quote placeholders suitably for perl
    --[no-]python         quote placeholders suitably for python
    --[no-]tcl            quote placeholders suitably for Tcl
    --[no-]omit-empty     do not output a newline after empty formatted refs

    --[no-]count <n>      show only <n> matched refs
    --[no-]format <format>
                          format to use for the output
    --[no-]start-after <marker>
                          start iteration after the provided marker
    --[no-]color[=<when>] respect format colors
    --[no-]exclude <pattern>
                          exclude refs which match pattern
    --[no-]sort <key>     field name to sort on
    --[no-]points-at <object>
                          print only refs which points at the given object
    --merged <commit>     print only refs that are merged
    --no-merged <commit>  print only refs that are not merged
    --contains <commit>   print only refs which contain the commit
    --no-contains <commit>
                          print only refs which don't contain the commit
    --[no-]ignore-case    sorting and filtering are case insensitive
    --[no-]stdin          read reference patterns from stdin
    --[no-]include-root-refs
                          also include HEAD ref and pseudorefs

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
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git for-each-ref "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git for-each-ref "));
    }
}
