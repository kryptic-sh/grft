//! `git ls-tree`: list the contents of a tree object with pathspec filtering,
//! recursion, object size/type/mode formatting, and path abbreviation.

use std::ffi::OsString;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::object::{
    Commit,
    EntryMode,
    ObjectType,
    Tag,
    Tree,
    TreeEntry,
    quote_path_c_style,
};
use grft_core::odb::{
    Odb,
    OdbError,
};
use grft_core::refs::RefStore;
use grft_core::repo::{
    Repository,
    path,
};

use crate::rev_diag::{
    format_odb_oid,
    format_path_outside_worktree,
    parse_abbrev_value,
    resolve_object_arg,
};
use crate::{
    Context,
    FATAL,
    MAX_TAG_PEEL_DEPTH,
    USAGE,
    fatal_bytes,
    not_implemented,
    open_odb,
    ref_store,
};

/// Maximum directory nesting depth before `ls-tree` stops recursing.
const MAX_TREE_DEPTH: usize = 2048;

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    [
        "-d",
        "-r",
        "-t",
        "-z",
        "-l",
        "--long",
        "--name-only",
        "--name-status",
        "--object-only",
        "--full-name",
        "--full-tree",
        "--format",
        "--abbrev",
    ]
    .into_iter()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DisplayMode {
    Default,
    Long(&'static str),
    NameOnly(&'static str),
    NameStatus(&'static str),
    ObjectOnly(&'static str),
}

impl DisplayMode {
    const fn flag_name(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Long(name)
            | Self::NameOnly(name)
            | Self::NameStatus(name)
            | Self::ObjectOnly(name) => Some(name),
        }
    }
}

struct Options<'a> {
    only_trees: bool,
    recursive: bool,
    show_trees: bool,
    nul_terminated: bool,
    mode: DisplayMode,
    full_name: bool,
    full_tree: bool,
    format: Option<&'a [u8]>,
    abbrev: Option<usize>,
    tree_ish: &'a [u8],
    pathspecs: Vec<&'a [u8]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FormatAtom {
    ObjectMode,
    ObjectType,
    ObjectName,
    ObjectSize { padded: bool },
    Path,
}

enum FormatToken {
    Literal(Vec<u8>),
    Atom(FormatAtom),
}

struct Pathspec {
    comps: Vec<Vec<u8>>,
    dir_contents: bool,
}

enum PathFilter {
    All,
    Specs(Vec<Pathspec>),
}

enum ParseOutcome<'a> {
    Run(Options<'a>),
    Help,
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git ls-tree <args>`.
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

    let opts = match parse_args(args, repo.abbrev(), stderr) {
        ParseOutcome::Run(opts) => opts,
        ParseOutcome::Help => {
            write_usage(stdout);
            return 0;
        }
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"ls-tree ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    let tokens = match opts.format {
        Some(fmt) => match parse_format(fmt, stderr) {
            Ok(tokens) => Some(tokens),
            Err(code) => return code,
        },
        None => None,
    };

    let odb = match open_odb(&repo, &cx.env) {
        Ok(odb) => odb,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };
    let refs = match ref_store(&repo) {
        Ok(refs) => refs,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };

    let tree_oid = match resolve_tree_ish(&odb, &refs, &repo, opts.tree_ish, stderr) {
        Ok(oid) => oid,
        Err(code) => return code,
    };

    let prefix = if opts.full_tree {
        b"".as_slice()
    } else {
        repo.prefix().unwrap_or_default()
    };
    let filter = match build_path_filter(&repo, prefix, &opts.pathspecs, stderr) {
        Ok(filter) => filter,
        Err(code) => return code,
    };

    let mut dir_comps = Vec::new();
    if let Err(code) = walk_tree(
        &odb,
        &repo,
        &opts,
        tokens.as_deref(),
        &filter,
        prefix,
        tree_oid,
        &mut dir_comps,
        stdout,
        stderr,
    ) {
        return code;
    }

    0
}

fn resolve_tree_ish(
    odb: &Odb,
    refs: &RefStore,
    repo: &Repository,
    tree_ish: &[u8],
    stderr: &mut dyn Write,
) -> Result<ObjectId, u8> {
    let oid = resolve_object_arg(odb, refs, repo, tree_ish, stderr)?;
    peel_to_tree(odb, repo, oid, stderr)
}

fn peel_to_tree(
    odb: &Odb,
    repo: &Repository,
    start: ObjectId,
    stderr: &mut dyn Write,
) -> Result<ObjectId, u8> {
    let mut current = start;
    for _ in 0..=MAX_TAG_PEEL_DEPTH {
        let obj = match odb.read_object(&current) {
            Ok(obj) => obj,
            Err(OdbError::NotFound(_)) => return Err(fatal_bytes(stderr, b"not a tree object")),
            Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
        };
        match obj.kind {
            ObjectType::Tree => return Ok(current),
            ObjectType::Commit => {
                let commit = Commit::parse(repo.object_format(), &obj.data)
                    .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
                return Ok(commit.tree);
            }
            ObjectType::Tag => {
                let tag = Tag::parse(repo.object_format(), &obj.data)
                    .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
                current = tag.object;
            }
            ObjectType::Blob => return Err(fatal_bytes(stderr, b"not a tree object")),
        }
    }
    Err(fatal_bytes(stderr, b"tag peel depth exceeded"))
}

fn build_path_filter(
    repo: &Repository,
    prefix: &[u8],
    raw_specs: &[&[u8]],
    stderr: &mut dyn Write,
) -> Result<PathFilter, u8> {
    let prefix_comps: Vec<Vec<u8>> = prefix
        .split(|&b| b == b'/')
        .filter(|c| !c.is_empty() && *c != b".")
        .map(<[u8]>::to_vec)
        .collect();

    if raw_specs.is_empty() {
        if prefix_comps.is_empty() {
            return Ok(PathFilter::All);
        }
        return Ok(PathFilter::Specs(vec![Pathspec {
            comps: prefix_comps,
            dir_contents: true,
        }]));
    }

    let mut specs = Vec::with_capacity(raw_specs.len());
    for &raw in raw_specs {
        if raw.is_empty() {
            return Err(fatal_bytes(
                stderr,
                b"empty string is not a valid pathspec. please use . instead if you meant to match all paths",
            ));
        }
        let mut stack = prefix_comps.clone();
        let mut dir_contents = raw.ends_with(b"/");
        for comp in raw.split(|&b| b == b'/') {
            match comp {
                b"" | b"." => dir_contents = true,
                b".." => {
                    if stack.pop().is_none() {
                        let outside = format_path_outside_worktree(repo, raw);
                        let msg = [raw, b": ", outside.as_slice()].concat();
                        return Err(fatal_bytes(stderr, &msg));
                    }
                    dir_contents = true;
                }
                _ => {
                    stack.push(comp.to_vec());
                    dir_contents = false;
                }
            }
        }
        if raw.ends_with(b"/") || stack.is_empty() {
            dir_contents = true;
        }
        specs.push(Pathspec {
            comps: stack,
            dir_contents,
        });
    }
    Ok(PathFilter::Specs(specs))
}

struct OwnedTreeEntry {
    mode: EntryMode,
    name: Vec<u8>,
    oid: ObjectId,
}

struct TreeFrame {
    entries: Vec<OwnedTreeEntry>,
    next_idx: usize,
    pop_comp: bool,
}

fn read_tree_entries(
    odb: &Odb,
    repo: &Repository,
    tree_oid: ObjectId,
    stderr: &mut dyn Write,
) -> Result<Vec<OwnedTreeEntry>, u8> {
    let obj = match odb.read_object(&tree_oid) {
        Ok(obj) => obj,
        Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
    };
    if obj.kind != ObjectType::Tree {
        return Err(fatal_bytes(stderr, b"not a tree object"));
    }
    let tree = Tree::parse(repo.object_format(), &obj.data)
        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
    Ok(tree
        .entries()
        .iter()
        .map(|entry| OwnedTreeEntry {
            mode: entry.mode,
            name: entry.name.to_vec(),
            oid: entry.oid,
        })
        .collect())
}

#[expect(
    clippy::too_many_arguments,
    reason = "iterative tree walk shares command state and output writers"
)]
fn walk_tree(
    odb: &Odb,
    repo: &Repository,
    opts: &Options<'_>,
    tokens: Option<&[FormatToken]>,
    filter: &PathFilter,
    prefix: &[u8],
    tree_oid: ObjectId,
    dir_comps: &mut Vec<Vec<u8>>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    if dir_comps.len() > MAX_TREE_DEPTH {
        return Err(fatal_bytes(stderr, b"exceeded maximum tree depth"));
    }
    let root_entries = read_tree_entries(odb, repo, tree_oid, stderr)?;
    let mut stack = vec![TreeFrame {
        entries: root_entries,
        next_idx: 0,
        pop_comp: false,
    }];

    while let Some(frame) = stack.last_mut() {
        if frame.next_idx >= frame.entries.len() {
            let pop_comp = frame.pop_comp;
            stack.pop();
            if pop_comp {
                dir_comps.pop();
            }
            continue;
        }
        let idx = frame.next_idx;
        frame.next_idx += 1;
        let mode = frame.entries[idx].mode;
        let oid = frame.entries[idx].oid;
        let name = frame.entries[idx].name.clone();

        dir_comps.push(name);
        let is_tree = mode.object_type() == ObjectType::Tree;
        let (matches, descend) = eval_filter(filter, dir_comps, is_tree, opts.recursive);

        let emit_self = if is_tree {
            if descend {
                matches && (opts.show_trees || (opts.only_trees && opts.recursive))
            } else {
                matches
            }
        } else {
            !opts.only_trees && matches
        };

        if emit_self {
            let borrowed_name = dir_comps.last().map_or(&[][..], Vec::as_slice);
            let entry = TreeEntry {
                mode,
                name: borrowed_name,
                oid,
            };
            emit_entry(
                odb, repo, opts, tokens, prefix, dir_comps, &entry, stdout, stderr,
            )?;
        }

        if descend {
            if dir_comps.len() > MAX_TREE_DEPTH {
                return Err(fatal_bytes(stderr, b"exceeded maximum tree depth"));
            }
            let child_entries = read_tree_entries(odb, repo, oid, stderr)?;
            stack.push(TreeFrame {
                entries: child_entries,
                next_idx: 0,
                pop_comp: true,
            });
        } else {
            dir_comps.pop();
        }
    }

    Ok(())
}

fn eval_filter(
    filter: &PathFilter,
    entry_comps: &[Vec<u8>],
    is_tree: bool,
    recursive: bool,
) -> (bool, bool) {
    match filter {
        PathFilter::All => (true, is_tree && recursive),
        PathFilter::Specs(specs) => {
            let mut matches = false;
            let mut descend = false;
            for spec in specs {
                let (m, d) = match_spec(spec, entry_comps, is_tree, recursive);
                matches |= m;
                descend |= d;
            }
            (matches, descend)
        }
    }
}

fn match_spec(
    spec: &Pathspec,
    entry_comps: &[Vec<u8>],
    is_tree: bool,
    recursive: bool,
) -> (bool, bool) {
    if spec.comps.is_empty() {
        return (true, is_tree && recursive);
    }
    if entry_comps.len() < spec.comps.len() {
        let descend = is_tree && spec.comps.starts_with(entry_comps);
        return (false, descend);
    }
    if entry_comps.len() == spec.comps.len() {
        if entry_comps != spec.comps.as_slice() {
            return (false, false);
        }
        if spec.dir_contents {
            return if is_tree {
                (true, true)
            } else {
                (false, false)
            };
        }
        return (true, is_tree && recursive);
    }
    if entry_comps.starts_with(&spec.comps) {
        return (true, is_tree && recursive);
    }
    (false, false)
}

#[expect(
    clippy::too_many_arguments,
    reason = "entry formatting uses command options, prefix, ODB, and output streams"
)]
fn emit_entry(
    odb: &Odb,
    repo: &Repository,
    opts: &Options<'_>,
    tokens: Option<&[FormatToken]>,
    prefix: &[u8],
    entry_comps: &[Vec<u8>],
    entry: &TreeEntry<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    let repo_path = entry_comps.join(&b'/');
    let display_path = if opts.full_name || prefix.is_empty() {
        repo_path
    } else {
        path::relative_path(&repo_path, prefix)
    };
    let term = if opts.nul_terminated { b'\0' } else { b'\n' };

    if let Some(tokens) = tokens {
        let mut line = Vec::new();
        for token in tokens {
            match token {
                FormatToken::Literal(bytes) => line.extend_from_slice(bytes),
                FormatToken::Atom(atom) => match atom {
                    FormatAtom::ObjectMode => {
                        let _ = write!(line, "{}", entry.mode);
                    }
                    FormatAtom::ObjectType => {
                        line.extend_from_slice(entry.mode.object_type().as_bytes());
                    }
                    FormatAtom::ObjectName => {
                        let oid_str = format_odb_oid(odb, &entry.oid, opts.abbrev)
                            .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
                        line.extend_from_slice(oid_str.as_bytes());
                    }
                    FormatAtom::ObjectSize { padded } => {
                        let size_str = object_size_str(odb, entry, stderr)?;
                        if *padded {
                            let _ = write!(line, "{size_str:>7}");
                        } else {
                            line.extend_from_slice(size_str.as_bytes());
                        }
                    }
                    FormatAtom::Path => {
                        let _ = quote_path_c_style(&display_path, repo.quote_path(), &mut line);
                    }
                },
            }
        }
        line.push(term);
        let _ = stdout.write_all(&line);
        return Ok(());
    }

    let mut line = Vec::new();
    match opts.mode {
        DisplayMode::Default => {
            let oid_str = format_odb_oid(odb, &entry.oid, opts.abbrev)
                .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
            let _ = write!(
                line,
                "{} {} {oid_str}\t",
                entry.mode,
                entry.mode.object_type()
            );
            write_display_path(
                &display_path,
                opts.nul_terminated,
                repo.quote_path(),
                &mut line,
            );
        }
        DisplayMode::Long(_) => {
            let oid_str = format_odb_oid(odb, &entry.oid, opts.abbrev)
                .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
            let size_str = object_size_str(odb, entry, stderr)?;
            let _ = write!(
                line,
                "{} {} {oid_str} {size_str:>7}\t",
                entry.mode,
                entry.mode.object_type()
            );
            write_display_path(
                &display_path,
                opts.nul_terminated,
                repo.quote_path(),
                &mut line,
            );
        }
        DisplayMode::NameOnly(_) | DisplayMode::NameStatus(_) => {
            write_display_path(
                &display_path,
                opts.nul_terminated,
                repo.quote_path(),
                &mut line,
            );
        }
        DisplayMode::ObjectOnly(_) => {
            let oid_str = format_odb_oid(odb, &entry.oid, opts.abbrev)
                .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
            line.extend_from_slice(oid_str.as_bytes());
        }
    }
    line.push(term);
    let _ = stdout.write_all(&line);
    Ok(())
}

fn write_display_path(
    display_path: &[u8],
    nul_terminated: bool,
    quote_non_ascii: bool,
    out: &mut Vec<u8>,
) {
    if nul_terminated {
        out.extend_from_slice(display_path);
    } else {
        let _ = quote_path_c_style(display_path, quote_non_ascii, out);
    }
}

fn object_size_str(odb: &Odb, entry: &TreeEntry<'_>, stderr: &mut dyn Write) -> Result<String, u8> {
    if entry.mode.object_type() != ObjectType::Blob {
        return Ok("-".to_owned());
    }
    match odb.read_header(&entry.oid) {
        Ok(hdr) => Ok(hdr.size.to_string()),
        Err(err) => Err(fatal_bytes(stderr, err.to_string().as_bytes())),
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
        let rest = &fmt[i + 1..];
        match rest.first().copied() {
            Some(b'%') => {
                lit.push(b'%');
                i += 2;
            }
            Some(b'x') if rest.len() >= 3 => {
                if let (Some(hi), Some(lo)) = (hex_nibble(rest[1]), hex_nibble(rest[2])) {
                    lit.push((hi << 4) | lo);
                    i += 4;
                } else {
                    let msg = [
                        b"bad ls-tree format: element '",
                        rest,
                        b"' does not start with '('",
                    ]
                    .concat();
                    return Err(fatal_bytes(stderr, &msg));
                }
            }
            Some(b'(') => {
                let start = i + 2;
                let Some(rel_end) = fmt[start..].iter().position(|&b| b == b')') else {
                    let msg = [
                        b"bad ls-tree format: element '",
                        rest,
                        b"' does not end in ')'",
                    ]
                    .concat();
                    return Err(fatal_bytes(stderr, &msg));
                };
                if !lit.is_empty() {
                    tokens.push(FormatToken::Literal(std::mem::take(&mut lit)));
                }
                let raw_atom = &fmt[start..start + rel_end];
                let atom = parse_atom(raw_atom, stderr)?;
                tokens.push(FormatToken::Atom(atom));
                i = start + rel_end + 1;
            }
            _ => {
                let msg = [
                    b"bad ls-tree format: element '",
                    rest,
                    b"' does not start with '('",
                ]
                .concat();
                return Err(fatal_bytes(stderr, &msg));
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

fn parse_atom(raw: &[u8], stderr: &mut dyn Write) -> Result<FormatAtom, u8> {
    match raw {
        b"objectmode" => Ok(FormatAtom::ObjectMode),
        b"objecttype" => Ok(FormatAtom::ObjectType),
        b"objectname" => Ok(FormatAtom::ObjectName),
        b"objectsize" => Ok(FormatAtom::ObjectSize { padded: false }),
        b"objectsize:padded" => Ok(FormatAtom::ObjectSize { padded: true }),
        b"path" => Ok(FormatAtom::Path),
        _ => {
            let msg = [b"bad ls-tree format: %(", raw, b")"].concat();
            Err(fatal_bytes(stderr, &msg))
        }
    }
}

fn parse_args<'a>(
    args: &'a [OsString],
    default_abbrev: Option<usize>,
    stderr: &mut dyn Write,
) -> ParseOutcome<'a> {
    let mut only_trees = false;
    let mut recursive = false;
    let mut show_trees = false;
    let mut nul_terminated = false;
    let mut mode = DisplayMode::Default;
    let mut full_name = false;
    let mut full_tree = false;
    let mut format: Option<&'a [u8]> = None;
    let mut abbrev: Option<usize> = None;
    let mut positional: Vec<&'a [u8]> = Vec::new();
    let mut after_double_dash = false;
    let mut i = 0usize;

    let set_mode =
        |current: &mut DisplayMode, next: DisplayMode, stderr: &mut dyn Write| -> Result<(), u8> {
            if let Some(prev_name) = current.flag_name()
                && std::mem::discriminant(current) != std::mem::discriminant(&next)
            {
                let next_name = next.flag_name().expect("non-default mode has flag name");
                let _ = writeln!(
                    stderr,
                    "error: options '{next_name}' and '{prev_name}' cannot be used together"
                );
                return Err(USAGE);
            }
            *current = next;
            Ok(())
        };

    while let Some(raw) = args.get(i) {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            positional.push(arg);
            i += 1;
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            positional.push(arg);
            i += 1;
            continue;
        }

        if let Some(name) = arg.strip_prefix(b"--") {
            if let Some(val) = name.strip_prefix(b"format=") {
                format = Some(val);
            } else if let Some(val) = name.strip_prefix(b"abbrev=") {
                match parse_abbrev_value(val) {
                    Some(parsed) => abbrev = parsed,
                    None => {
                        let _ =
                            writeln!(stderr, "error: option `abbrev' expects a numerical value");
                        return ParseOutcome::Exit(USAGE);
                    }
                }
            } else if name == b"help" {
                return ParseOutcome::NotImplemented(arg);
            } else {
                match name {
                    b"long" => {
                        if let Err(code) = set_mode(&mut mode, DisplayMode::Long("--long"), stderr)
                        {
                            return ParseOutcome::Exit(code);
                        }
                    }
                    b"no-long" => {
                        if matches!(mode, DisplayMode::Long(_)) {
                            mode = DisplayMode::Default;
                        }
                    }
                    b"name-only" => {
                        if let Err(code) =
                            set_mode(&mut mode, DisplayMode::NameOnly("--name-only"), stderr)
                        {
                            return ParseOutcome::Exit(code);
                        }
                    }
                    b"no-name-only" => {
                        if matches!(mode, DisplayMode::NameOnly(_)) {
                            mode = DisplayMode::Default;
                        }
                    }
                    b"name-status" => {
                        if let Err(code) =
                            set_mode(&mut mode, DisplayMode::NameStatus("--name-status"), stderr)
                        {
                            return ParseOutcome::Exit(code);
                        }
                    }
                    b"no-name-status" => {
                        if matches!(mode, DisplayMode::NameStatus(_)) {
                            mode = DisplayMode::Default;
                        }
                    }
                    b"object-only" => {
                        if let Err(code) =
                            set_mode(&mut mode, DisplayMode::ObjectOnly("--object-only"), stderr)
                        {
                            return ParseOutcome::Exit(code);
                        }
                    }
                    b"no-object-only" => {
                        if matches!(mode, DisplayMode::ObjectOnly(_)) {
                            mode = DisplayMode::Default;
                        }
                    }
                    b"full-name" => full_name = true,
                    b"no-full-name" => full_name = false,
                    b"full-tree" => full_tree = true,
                    b"no-full-tree" => full_tree = false,
                    b"abbrev" => abbrev = default_abbrev,
                    b"no-abbrev" => abbrev = None,
                    b"format" => {
                        let Some(next) = args.get(i + 1) else {
                            let _ = writeln!(stderr, "error: option `format' requires a value");
                            return ParseOutcome::Exit(USAGE);
                        };
                        format = Some(next.as_encoded_bytes());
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

        for &ch in &arg[1..] {
            match ch {
                b'd' => only_trees = true,
                b'r' => recursive = true,
                b't' => show_trees = true,
                b'z' => nul_terminated = true,
                b'l' => {
                    if let Err(code) = set_mode(&mut mode, DisplayMode::Long("-l"), stderr) {
                        return ParseOutcome::Exit(code);
                    }
                }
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

    if format.is_some() && mode != DisplayMode::Default {
        let _ = writeln!(
            stderr,
            "fatal: --format can't be combined with other format-altering options\n"
        );
        write_usage(stderr);
        return ParseOutcome::Exit(USAGE);
    }

    let Some((&tree_ish, rest)) = positional.split_first() else {
        write_usage(stderr);
        return ParseOutcome::Exit(USAGE);
    };

    ParseOutcome::Run(Options {
        only_trees,
        recursive,
        show_trees,
        nul_terminated,
        mode,
        full_name,
        full_tree,
        format,
        abbrev,
        tree_ish,
        pathspecs: rest.to_vec(),
    })
}

fn write_usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "\
usage: git ls-tree [<options>] <tree-ish> [<path>...]

    -d                    only show trees
    -r                    recurse into subtrees
    -t                    show trees when recursing
    -z                    terminate entries with NUL byte
    -l, --long            include object size
    --name-only           list only filenames
    --name-status         list only filenames
    --object-only         list only objects
    --[no-]full-name      use full path names
    --[no-]full-tree      list entire tree; not just current directory (implies --full-name)
    --format <format>     format to use for the output
    --[no-]abbrev[=<n>]   use <n> digits to display object names

"
    );
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{
        Path,
        PathBuf,
    };
    use std::sync::atomic::{
        AtomicU64,
        Ordering,
    };

    use grft_core::hash::ObjectFormat;
    use grft_core::repo::Environment;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("grft-lstree-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn zlib_stored(raw: &[u8]) -> Vec<u8> {
        let len = u16::try_from(raw.len()).unwrap();
        let nlen = !len;
        let mut out = vec![0x78, 0x01, 0x01];
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(raw);

        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &b in raw {
            s1 = (s1 + u32::from(b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        let adler = (s2 << 16) | s1;
        out.extend_from_slice(&adler.to_be_bytes());
        out
    }

    fn write_loose_object(objects_dir: &Path, kind: ObjectType, data: &[u8]) -> ObjectId {
        let oid = grft_core::object::hash_object(ObjectFormat::Sha1, kind, data).unwrap();
        let mut raw = format!("{kind} {}\0", data.len()).into_bytes();
        raw.extend_from_slice(data);
        let compressed = zlib_stored(&raw);
        let hex = oid.to_string();
        let (fanout, rest) = hex.split_at(2);
        let path = objects_dir.join(fanout).join(rest);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, compressed).unwrap();
        oid
    }

    #[test]
    fn deep_tree_exceeding_max_depth_returns_fatal_error() {
        let tmp = TempDir::new();
        let repo_dir = tmp.path().join("repo");
        let git_dir = repo_dir.join(".git");
        let objects_dir = git_dir.join("objects");
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::create_dir_all(&objects_dir).unwrap();
        fs::write(git_dir.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
        fs::write(
            git_dir.join("config"),
            b"[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n",
        )
        .unwrap();

        let blob_oid = write_loose_object(&objects_dir, ObjectType::Blob, b"x\n");
        let mut tree_payload = Vec::new();
        tree_payload.extend_from_slice(b"100644 f\0");
        tree_payload.extend_from_slice(blob_oid.as_bytes());
        let mut current_tree = write_loose_object(&objects_dir, ObjectType::Tree, &tree_payload);

        for _ in 0..=MAX_TREE_DEPTH {
            let mut payload = Vec::new();
            payload.extend_from_slice(b"40000 d\0");
            payload.extend_from_slice(current_tree.as_bytes());
            current_tree = write_loose_object(&objects_dir, ObjectType::Tree, &payload);
        }

        let env = Environment::new(
            [
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_GLOBAL", ""),
                ("GIT_CEILING_DIRECTORIES", tmp.path().to_str().unwrap()),
            ]
            .map(|(k, v)| (k.into(), v.into())),
            Ok(repo_dir),
        );
        let tree_hex = current_tree.to_string();
        let argv = ["grft", "ls-tree", "-r", &tree_hex].map(OsString::from);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::run(argv, &env, &mut out, &mut err);
        assert_eq!(code, FATAL);
        assert!(
            err.ends_with(b"fatal: exceeded maximum tree depth\n"),
            "{}",
            String::from_utf8_lossy(&err)
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_unknown_option_and_switch_preserve_raw_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let opt = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&opt, Some(7), &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git ls-tree "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, Some(7), &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git ls-tree "));
    }
}
