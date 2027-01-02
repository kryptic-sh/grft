//! `git for-each-ref`: iterate over repository references with filtering,
//! sorting, and custom `--format` output.

use std::ffi::OsString;
use std::io::Write;

use grft_core::config::wildmatch::{
    Flags,
    wildmatch,
};
use grft_core::hash::ObjectId;
use grft_core::refs::{
    RefStore,
    RefTarget,
};
use grft_core::repo;

use crate::pretty::Clock;
use crate::ref_format::{
    FieldError,
    Fields,
    ParseError,
    Reader,
    RefInput,
    SortKey,
    Sorted,
    Template,
    Value,
};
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
    ["--format", "--count", "--sort"].into_iter()
}

const DEFAULT_FORMAT: &[u8] = b"%(objectname) %(objecttype)\t%(refname)";

struct Options<'a> {
    format: &'a [u8],
    count: Option<usize>,
    sort_keys: Vec<&'a [u8]>,
    patterns: Vec<&'a [u8]>,
}

struct RefEntry {
    name: Vec<u8>,
    oid: ObjectId,
    symref: Option<Vec<u8>>,
    peeled: Option<ObjectId>,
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
        ParseOutcome::NotImplemented(arg) => return refuse(arg, stderr),
        ParseOutcome::Exit(code) => return code,
    };

    // The format is checked before the sort keys, as git checks them.
    let clock = Clock::from_env(&cx.env);
    let mut fields = Fields::default();
    let (template, sort_keys) = match parse_fields(&mut fields, &opts, clock.local_is_utc) {
        Ok(parsed) => parsed,
        Err(err) => return report_parse_error(&err, stderr),
    };
    if let Some(what) = fields.refused() {
        return refuse(what, stderr);
    }

    let store = match ref_store(&repo) {
        Ok(store) => store,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };
    let odb = if fields.needs_objects() {
        match open_odb(&repo, &cx.env) {
            Ok(odb) => Some(odb),
            Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
        }
    } else {
        None
    };

    let entries = match collect_entries(&store, &opts.patterns, stderr) {
        Ok(entries) => entries,
        Err(code) => return code,
    };

    let listing = Listing {
        reader: Reader {
            store: &store,
            odb: odb.as_ref(),
            abbrev: repo.abbrev(),
            now: clock.now,
        },
        fields: &fields,
        template: &template,
        sort_keys: &sort_keys,
        limit: opts.count.filter(|&n| n > 0).unwrap_or(usize::MAX),
    };
    match listing.write(&entries, stdout) {
        Ok(()) => 0,
        Err(err) => report_field_error(&err, stderr),
    }
}

fn parse_fields(
    fields: &mut Fields,
    opts: &Options<'_>,
    local_is_utc: bool,
) -> Result<(Template, Vec<SortKey>), ParseError> {
    let template = fields.parse_template(opts.format, local_is_utc)?;
    let mut sort_keys = Vec::new();
    for raw in &opts.sort_keys {
        sort_keys.extend(fields.parse_sort_key(raw, local_is_utc)?);
    }
    Ok((template, sort_keys))
}

fn refuse(what: &[u8], stderr: &mut dyn Write) -> u8 {
    not_implemented(stderr, Some(&[b"for-each-ref ", what].concat()))
}

fn report_parse_error(err: &ParseError, stderr: &mut dyn Write) -> u8 {
    match err {
        ParseError::Fatal(message) => fatal_bytes(stderr, message),
        ParseError::Malformed(rest) => {
            let _ = stderr.write_all(b"error: malformed format string ");
            let _ = stderr.write_all(rest);
            let _ = stderr.write_all(b"\n");
            write_usage(stderr);
            USAGE
        }
    }
}

fn report_field_error(err: &FieldError, stderr: &mut dyn Write) -> u8 {
    if let Some(error) = &err.error {
        let _ = stderr.write_all(&repo::report_line("error", error));
    }
    fatal_bytes(stderr, &err.fatal)
}

/// What turns the refs into output.
struct Listing<'a> {
    reader: Reader<'a>,
    fields: &'a Fields,
    template: &'a Template,
    sort_keys: &'a [SortKey],
    limit: usize,
}

impl Listing<'_> {
    fn values(&self, entry: &RefEntry) -> Result<Vec<Value>, FieldError> {
        let input = RefInput {
            name: &entry.name,
            oid: entry.oid,
            symref: entry.symref.as_deref(),
            peeled: entry.peeled,
            is_head: entry.is_head,
        };
        self.reader.values(self.fields, &input)
    }

    fn line(&self, values: &[Value], stdout: &mut dyn Write) {
        let mut line = Vec::new();
        self.template.write(values, &mut line);
        line.push(b'\n');
        let _ = stdout.write_all(&line);
    }

    /// A ref is read when a comparison needs it, or when its line holds
    /// something of it: a ref that neither needs is never read.
    fn write(&self, entries: &[RefEntry], stdout: &mut dyn Write) -> Result<(), FieldError> {
        let mut sorted = if self.sort_keys.is_empty() {
            Sorted {
                order: (0..entries.len()).collect(),
                values: Vec::new(),
            }
        } else {
            self.fields.sort(self.sort_keys, entries.len(), |index| {
                self.values(&entries[index])
            })?
        };
        for &index in sorted.order.iter().take(self.limit) {
            let read = sorted.values.get_mut(index).and_then(Option::take);
            let values = match read {
                Some(values) => values,
                None if self.template.has_fields() => self.values(&entries[index])?,
                None => Vec::new(),
            };
            self.line(&values, stdout);
        }
        Ok(())
    }
}

fn collect_entries(
    store: &RefStore,
    patterns: &[&[u8]],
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

        // git uses the packed peeled ID only for the ref that records it, and
        // takes an all-zero one for none.
        let (oid, symref, peeled) = match reference.target {
            RefTarget::Direct(oid) => (
                oid,
                None,
                reference.peeled.filter(|peeled| !peeled.is_null()),
            ),
            RefTarget::Symbolic(_) => match store.resolve(&reference.name) {
                Ok(Some(resolved)) => (resolved.oid, Some(resolved.name), None),
                Ok(None) => continue,
                Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
            },
        };

        if oid.is_null() {
            let msg = [b"ignoring broken ref ", reference.name.as_slice()].concat();
            let _ = stderr.write_all(&repo::report_line("warning", &msg));
            continue;
        }

        let is_head = head_branch.as_deref() == Some(reference.name.as_slice());

        entries.push(RefEntry {
            name: reference.name,
            oid,
            symref,
            peeled,
            is_head,
        });
    }

    Ok(entries)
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
                opts.sort_keys.push(val);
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
                        opts.sort_keys.push(next.as_encoded_bytes());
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
    use std::fs;

    use grft_core::repo::Environment;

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

    /// `for-each-ref <arg>` in a repository whose one ref names an object
    /// that is not there.
    fn run_beside_a_ghost(test: &str, arg: &str) -> (u8, Vec<u8>, String) {
        let name = format!("grft-ref-{test}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let git_dir = dir.join(".git");
        fs::create_dir_all(git_dir.join("objects")).unwrap();
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::write(git_dir.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
        fs::write(
            git_dir.join("config"),
            b"[core]\n\trepositoryformatversion = 0\n",
        )
        .unwrap();
        let oid = "2".repeat(40);
        fs::write(git_dir.join("refs/heads/ghost"), format!("{oid}\n")).unwrap();

        let env = Environment::new(
            [("GIT_CONFIG_NOSYSTEM".into(), "1".into())],
            Ok(dir.clone()),
        );
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv = ["grft", "for-each-ref", arg].map(OsString::from);
        let code = crate::run(argv, &env, &mut out, &mut err);
        fs::remove_dir_all(&dir).unwrap();
        (code, out, String::from_utf8(err).unwrap())
    }

    // git 2.56.1 crashes here (a double free), so no corpus case can hold it.
    #[test]
    fn a_starred_field_of_a_ref_to_a_missing_object_is_fatal() {
        let got = run_beside_a_ghost("ghost", "--format=%(*refname)");
        let expected = format!(
            "fatal: missing object {} for refs/heads/ghost\n",
            "2".repeat(40)
        );
        assert_eq!(got, (FATAL, Vec::new(), expected));
    }

    #[test]
    fn a_field_grft_lacks_is_refused_before_anything_is_printed() {
        let got = run_beside_a_ghost("refused", "--format=%(refname) %(upstream)");
        let expected = "grft: 'for-each-ref --format=%(upstream)' is not implemented yet\n";
        assert_eq!(got, (1, Vec::new(), expected.to_owned()));
    }
}
