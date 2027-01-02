//! The fuzz targets' bodies, one function per target taking the fuzzer's
//! bytes. The `fuzz_targets/` binaries only call them, so they build on
//! stable too, where `tests/replay.rs` runs every seed and regression input
//! through them.
//!
//! Each target checks an invariant where the code has one (a round trip, a
//! name that splits back into its parts), not only that nothing panics.

use std::path::Path;

use grft_config::command_line::{
    command_line as read_command_line,
    push_parameter,
};
use grft_config::{
    ConfigFile,
    Entry,
    ParseError,
    Parser,
    parse_key,
};
use grft_hash::{
    MIN_SHORT_ID_LEN,
    ObjectFormat,
    ObjectId,
    ObjectIdError,
    ShallowError,
    ShortId,
    parse_shallow,
};
use grft_object::{
    AttributesScan,
    CheckError,
    Commit,
    Identity,
    ObjectType,
    Tag,
    Tree,
    check_attributes,
    check_object,
    check_submodule,
    quote_path_c_style,
    scan_attributes,
    unquote_c_style,
};
use grft_odb::alternates::{
    parse_alternate_env_list,
    parse_alternates_file,
};
use grft_odb::pack::{
    PackFile,
    PackIndex,
    apply_delta,
    read_delta_header,
};
use grft_odb::{
    CommitGraph,
    MultiPackIndex,
    OdbError,
    decode_loose_header,
    decode_loose_object,
};
use grft_refs::{
    PackedRefs,
    Reftable,
    ReftableLogValue,
    ReftableRefValue,
    ReftableStack,
    parse_reflog,
    parse_tables_list,
};
use grft_repo::gitfile::{
    GitfileSyntax,
    parse_commondir,
    parse_gitfile,
};
use grft_repo::safe::{
    Interpolation,
    bare_allowed,
    safe_directory_values,
    shell_word,
};
use grft_repo::settings::check_config;
use grft_repo::{
    Discovery,
    Format,
    report_line,
};
use grft_revision::{
    parse_range_spec,
    parse_rev_spec,
};

/// A target's body: the fuzzer's bytes in.
pub type Target = fn(&[u8]);

/// Every target, by name, as `fuzz_targets/` and the replay test know them.
pub const TARGETS: &[(&str, Target)] = &[
    ("config_file", config_file),
    ("object_id_hex", object_id_hex),
    ("gitfile", gitfile),
    ("repository_format", repository_format),
    ("repository_settings", repository_settings),
    ("command_line", command_line),
    ("color", color),
    ("safe_directory", safe_directory),
    ("wildmatch", wildmatch),
    ("object_tree", object_tree),
    ("object_commit", object_commit),
    ("object_tag", object_tag),
    ("loose_object", loose_object),
    ("pack_index", pack_index),
    ("pack_delta", pack_delta),
    ("pack_file", pack_file),
    ("packed_refs", packed_refs),
    ("reflog", reflog),
    ("reftable", reftable),
    ("revision_spec", revision_spec),
    ("midx", midx),
    ("commit_graph", commit_graph),
    ("alternates", alternates),
    ("shallow", shallow),
    ("check_object", object_checks),
    ("dot_blobs", dot_blobs),
    ("attributes", attributes),
    ("unquote", unquote),
];

/// How many entries of one input have their lookups checked: each lookup
/// scans every entry, so checking them all would be quadratic in the input.
const LOOKUPS_CHECKED: usize = 64;

/// A color configuration string: never panics and produces either an SGR
/// sequence starting with `\x1b[` and ending with `m`, or empty string.
pub fn color(data: &[u8]) {
    if let Ok(sgr) = grft_config::parse_color(data) {
        assert!(sgr.is_empty() || (sgr.starts_with("\x1b[") && sgr.ends_with('m')));
    }
}

/// A config file: any bytes parse or are refused with a line number, the
/// parser yielding entries and then at most one error, and the whole-file
/// reading agreeing with it. What parses holds no NUL (git's names and
/// values are C strings), lies on lines that never go back, splits back
/// into its section, subsection and variable name, gives a value or an
/// error for every typed reading, and is found by its own name, which is
/// the name it is stored under, unless a NUL cut it there and left
/// capitals that a lookup lowercases.
pub fn config_file(data: &[u8]) {
    let path = Path::new("fuzz");
    let mut walked = Vec::new();
    let mut error = None;
    for item in Parser::file(data, path) {
        assert!(error.is_none(), "an entry after the error");
        match item {
            Ok(entry) => walked.push(entry),
            Err(err) => error = Some(err),
        }
    }
    let file = match (ConfigFile::parse(data, path), error) {
        (Ok(file), None) => file,
        (Err(err), Some(walked)) => {
            assert_eq!(err, walked);
            let ParseError::BadLine { line, .. } = &err else {
                return;
            };
            assert!(*line >= 1, "{err}");
            let _ = err.to_string();
            return;
        }
        (file, error) => panic!("ConfigFile::parse gave {file:?}, the walk {error:?}"),
    };
    assert_eq!(file.entries(), walked);
    let mut line = 1;
    for (i, entry) in file.entries().iter().enumerate() {
        assert!(entry.line() >= line, "{entry:?}");
        line = entry.line();
        let name = entry.name();
        assert!(!name.contains(&0), "{entry:?}");
        assert!(entry.value().is_none_or(|v| !v.contains(&0)), "{entry:?}");
        if name.contains(&b'.') {
            let mut joined = entry.section().to_vec();
            if let Some(subsection) = entry.subsection() {
                joined.push(b'.');
                joined.extend(subsection);
            }
            joined.push(b'.');
            joined.extend(entry.key());
            assert_eq!(joined, name, "{entry:?}");
        } else {
            assert!(entry.section().is_empty() && entry.subsection().is_none());
            assert_eq!(entry.key(), name, "{entry:?}");
        }
        for err in [entry.bool().err(), entry.int().err(), entry.int64().err()]
            .into_iter()
            .flatten()
        {
            let _ = err.to_string();
        }
        // A name git would refuse as a key (an entry before any section,
        // say) is looked up by nothing; every other is found, and what is
        // found is stored under that same normalised name. Only a name cut
        // at a NUL may differ from its normalised form: it ends in a piece
        // of the subsection, whose case was kept. As in git, looking it up
        // finds what is stored under the lowercased name, if anything. The
        // entry does not say it was cut, so the header that cut it is looked
        // for in the input.
        if i < LOOKUPS_CHECKED
            && let Ok(key) = parse_key(&name)
        {
            let found = file.get(&name);
            if key == name {
                assert_eq!(found.map(Entry::name), Some(name.clone()), "{entry:?}");
            } else {
                assert!(cut_from_header(data, &name), "{entry:?}");
                let stored = file.entries().iter().rfind(|e| e.name() == key);
                assert_eq!(found, stored, "{entry:?}");
            }
        }
    }
}

/// Whether `data` holds a subsection header that a NUL cuts to `name`:
/// `[`, the section, whitespace, `"`, and the subsection up to the NUL,
/// backslashes aside (a subsection's escapes are dropped as it is read).
/// One written inside a value or a comment counts too.
fn cut_from_header(data: &[u8], name: &[u8]) -> bool {
    let unescaped =
        |bytes: &[u8]| -> Vec<u8> { bytes.iter().copied().filter(|&b| b != b'\\').collect() };
    let (data, name) = (unescaped(data), unescaped(name));
    let mut pieces = data.split(|&b| b == 0);
    // No NUL follows the last piece.
    pieces.next_back();
    pieces.any(|piece| {
        (0..piece.len())
            .filter(|&quote| piece[quote] == b'"')
            .any(|quote| {
                let before = piece[..quote].trim_ascii_end();
                let section = name
                    .strip_suffix(&piece[quote + 1..])
                    .and_then(|rest| rest.strip_suffix(b"."));
                before.len() < quote
                    && section.is_some_and(|section| {
                        before.len().checked_sub(section.len()).is_some_and(|at| {
                            before[..at].ends_with(b"[")
                                && before[at..].to_ascii_lowercase() == section
                        })
                    })
            })
    })
}

/// Object IDs from hex and from raw bytes, in both formats: what parses
/// prints as the input in lowercase and round-trips through its raw bytes;
/// what does not is refused for the reason the input shows.
pub fn object_id_hex(data: &[u8]) {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match ObjectId::from_hex(format, data) {
            Ok(id) => {
                assert_eq!(id.format(), format);
                assert_eq!(id.to_string().into_bytes(), data.to_ascii_lowercase());
                assert_eq!(ObjectId::from_bytes(format, id.as_bytes()), Ok(id));
            }
            Err(ObjectIdError::HexLength { len, .. }) => {
                assert_eq!(len, data.len());
                assert_ne!(len, format.hex_len());
            }
            Err(ObjectIdError::InvalidHex { index, .. }) => {
                assert_eq!(data.len(), format.hex_len());
                assert!(!data[index].is_ascii_hexdigit());
                assert!(data[..index].iter().all(u8::is_ascii_hexdigit));
            }
            Err(err @ ObjectIdError::RawLength { .. }) => panic!("from_hex: {err}"),
        }
        match ObjectId::from_bytes(format, data) {
            Ok(id) => assert_eq!(id.as_bytes(), data),
            Err(err) => assert_ne!(data.len(), format.raw_len(), "{err}"),
        }
    }
}

/// A gitfile's and a `commondir` file's contents: the path either names is
/// part of the input, after `gitdir: ` for a gitfile, holds no NUL (git
/// reads it as a C string) and keeps no line ending at its end unless a
/// NUL came after it; a gitfile is refused only for its prefix or for
/// naming nothing.
pub fn gitfile(data: &[u8]) {
    match parse_gitfile(data) {
        Ok(path) => {
            let rest = &data[b"gitdir: ".len()..];
            assert!(rest.starts_with(path), "{path:?}");
            assert!(!path.contains(&0));
            if !data.contains(&0) {
                assert!(!path.ends_with(b"\n") && !path.ends_with(b"\r"), "{path:?}");
            }
        }
        Err(GitfileSyntax::InvalidFormat) => assert!(!data.starts_with(b"gitdir: ")),
        Err(GitfileSyntax::NoPath) => {
            let rest = &data[b"gitdir: ".len()..];
            assert!(rest.iter().all(|&b| b == b'\n' || b == b'\r'), "{rest:?}");
        }
        Err(err) => panic!("a refusal the target does not know: {err}"),
    }
    let path = parse_commondir(data);
    assert!(data.starts_with(path));
    assert!(!path.contains(&0));
    if !data.contains(&0) {
        assert!(!path.ends_with(b"\n") && !path.ends_with(b"\r"));
    }
}

/// A repository's config read for its format: any bytes give a format or
/// an error with a message, and a format is consistent: no version means
/// nothing else was kept, every extension is either known or unknown, and
/// checking it gives an answer.
pub fn repository_format(data: &[u8]) {
    match Format::read(data, Path::new(".git/config")) {
        Ok(format) => {
            if format.version.is_none() {
                assert_eq!(format, Format::default());
            }
            for ext in &format.unknown_extensions {
                assert!(!format.v1_only_extensions.contains(ext), "{ext:?}");
            }
            if let Err(err) = format.verify() {
                let _ = err.to_string();
            }
        }
        Err(err) => {
            let _ = err.to_string();
        }
    }
}

/// A repository's config checked as git checks it after setup: any bytes
/// give warnings and at most one refusal, each with a message; the check
/// for a command that uses the repository reads the same file and adds
/// only to it, so it gives the same warnings first and fails wherever the
/// shorter check does, with the same message.
pub fn repository_settings(data: &[u8]) {
    let (warnings, result) = check_config(data, b".git/config", false);
    let (more_warnings, more_result) = check_config(data, b".git/config", true);
    assert!(
        more_warnings.starts_with(&warnings),
        "{warnings:?} {more_warnings:?}"
    );
    if let Err(err) = &result {
        let more = more_result.as_ref().expect_err("the longer check passed");
        assert_eq!(err.to_string(), more.to_string());
        assert_eq!(more_warnings, warnings);
    }
    // Every line git prints ends with a newline, and none holds a control
    // character but a tab.
    let printed = match more_result {
        Err(err) => Discovery {
            warnings: more_warnings,
            result: Err(err),
        }
        .report(),
        Ok(()) => more_warnings
            .iter()
            .flat_map(|warning| report_line("warning", warning.to_string().as_bytes()))
            .collect(),
    };
    assert!(printed.is_empty() || printed.ends_with(b"\n"));
    let plain = |b: u8| (b >= 0x20 && b != 0x7f) || b == b'\t' || b == b'\n';
    assert!(printed.iter().all(|&b| plain(b)), "{printed:?}");
}

/// The command line's config: the input's first line is
/// `GIT_CONFIG_COUNT`, with `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`
/// the lines after it in pairs, and the rest, after an empty line (or the
/// whole input without one), `GIT_CONFIG_PARAMETERS`. What reads gives
/// names that are already as `parse_key` gives them, no more pairs than
/// the input has, and the same entries again when they are written back
/// with `-c`'s quoting and read once more.
pub fn command_line(data: &[u8]) {
    let (head, parameters) = match data.windows(2).position(|w| w == b"\n\n") {
        Some(i) => (&data[..i], &data[i + 2..]),
        None => (&b""[..], data),
    };
    let mut lines = head.split(|&b| b == b'\n');
    let count = lines.next().filter(|_| !head.is_empty());
    let pairs: Vec<&[u8]> = lines.collect();
    let var = |name: &str| {
        let (index, value) = if let Some(n) = name.strip_prefix("GIT_CONFIG_KEY_") {
            (n.parse::<usize>().ok()?, false)
        } else {
            (
                name.strip_prefix("GIT_CONFIG_VALUE_")?
                    .parse::<usize>()
                    .ok()?,
                true,
            )
        };
        pairs
            .get(2 * index + usize::from(value))
            .map(|v| v.to_vec())
    };
    let Ok(entries) = read_command_line(count, var, Some(parameters)) else {
        return;
    };
    assert!(entries.len() <= pairs.len() / 2 + parameters.len());
    let mut written: Option<Vec<u8>> = None;
    for entry in &entries {
        let name = entry.name();
        assert_eq!(parse_key(&name).as_ref(), Ok(&name), "{entry:?}");
        let mut arg = name.clone();
        if let Some(value) = entry.value() {
            arg.push(b'=');
            arg.extend_from_slice(value);
        }
        written = Some(push_parameter(written.as_deref(), &arg));
    }
    // `-c` splits its argument at the first `=`, so a name holding one (in
    // its subsection) cannot be written back by it, as in git.
    if entries.iter().any(|e| e.name().contains(&b'=')) {
        return;
    }
    let again = read_command_line(None, |_| None, written.as_deref()).expect("written back");
    let pairs_of = |list: &[grft_config::Entry]| -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        list.iter()
            .map(|e| (e.name(), e.value().map(<[u8]>::to_vec)))
            .collect()
    };
    assert_eq!(pairs_of(&again), pairs_of(&entries));
}

/// `safe.directory` and the paths around it: the input's first line is the
/// repository's directory (made absolute), the rest one value per line, a
/// line of one `\x01` standing for an entry with no `=`. The answer is
/// `true` only when a `*` or an absolute (or `.`) value comes after the
/// last value that empties the list, and every relative value up to an
/// expansion error is warned about once. The advice's quoting and the bare
/// repository rule take any path.
pub fn safe_directory(data: &[u8]) {
    let mut lines = data.split(|&b| b == b'\n');
    let dir = [&b"/"[..], lines.next().unwrap_or_default()].concat();
    let values: Vec<Option<&[u8]>> = lines
        .map(|line| (line != b"\x01").then_some(line))
        .collect();
    let interpolation = Interpolation {
        home: Some(b"/home/fuzz".to_vec()),
        runtime_prefix: Some(b"/usr/".to_vec()),
    };
    let mut warnings = Vec::new();
    let result = safe_directory_values(
        &dir,
        b"/",
        values.iter().copied(),
        &interpolation,
        &mut warnings,
    );
    if let Ok(safe) = result {
        let after_reset = values
            .iter()
            .rposition(|v| v.is_none_or(<[u8]>::is_empty))
            .map_or(0, |i| i + 1);
        let tail = &values[after_reset..];
        if safe {
            let taking = |v: &[u8]| {
                v == b"*"
                    || v.first() == Some(&b'/')
                    || v.starts_with(b"~")
                    || v.starts_with(b"%(prefix)/")
                    || v == b"."
            };
            assert!(
                tail.iter().flatten().any(|v| taking(v)
                    || v.strip_prefix(b":(optional)")
                        .is_some_and(|v| v != b"*" && taking(v))),
                "{values:?}"
            );
        }
        // `:(optional)` values may be skipped without a word, so they bound
        // the count from above only.
        let relative = |v: &&[u8]| {
            !v.is_empty()
                && *v != b"*"
                && *v != b"."
                && !v.starts_with(b"/")
                && !v.starts_with(b"~")
                && !v.starts_with(b"%(prefix)/")
        };
        let plain = values
            .iter()
            .flatten()
            .filter(|v| !v.starts_with(b":(optional)") && relative(v))
            .count();
        let optional = values
            .iter()
            .flatten()
            .filter(|v| v.starts_with(b":(optional)"))
            .count();
        assert!(
            (plain..=plain + optional).contains(&warnings.len()),
            "{values:?} {warnings:?}"
        );
    }
    for warning in &warnings {
        let _ = warning.to_string();
    }
    let word = shell_word(&dir);
    if word != dir {
        assert!(word.starts_with(b"'") && word.ends_with(b"'"), "{word:?}");
    }
    let _ = bare_allowed(&dir);
}

/// Glob patterns against paths: the input is a pattern, a NUL, and a text.
/// Matching takes time bounded by the two lengths (checked against
/// [`WILDMATCH_TIME_LIMIT`]), a pattern with no special character matches
/// exactly itself, folding case only adds matches where there is no set or
/// escape, and `<dir>/**` takes what is below `<dir>/`.
pub fn wildmatch(data: &[u8]) {
    use grft_config::wildmatch::{
        Flags,
        wildmatch,
    };
    let started = std::time::Instant::now();
    let (pattern, text) = match data.iter().position(|&b| b == 0) {
        Some(i) => (&data[..i], &data[i + 1..]),
        None => (data, &b""[..]),
    };
    let exact = wildmatch(pattern, text, Flags::default());
    let folded = wildmatch(
        pattern,
        text,
        Flags {
            casefold: true,
            ..Flags::default()
        },
    );
    let plain = !pattern.iter().any(|b| b"*?[\\".contains(b));
    // Folding lowers the text but not a set's characters or an escaped
    // one, so `[A]` and `\A` stop matching `A` (as in git); outside sets
    // and escapes it only adds matches.
    if !pattern.iter().any(|b| b"[\\".contains(b)) {
        assert!(!exact || folded, "folding lost a match");
    }
    if plain {
        assert_eq!(exact, pattern == text);
        assert_eq!(folded, pattern.eq_ignore_ascii_case(text));
    }
    if plain && pattern.ends_with(b"/") {
        let dir = [pattern, b"**"].concat();
        let below = [pattern, b"x/y"].concat();
        assert!(wildmatch(&dir, &below, Flags::default()));
    }
    assert!(
        started.elapsed() < WILDMATCH_TIME_LIMIT,
        "matching took {:?}",
        started.elapsed()
    );
}

/// What one [`wildmatch`] run may take.
const WILDMATCH_TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Git tree objects in both SHA-1 and SHA-256: any bytes parse or yield an
/// error with a message, every parsed entry has a non-empty NUL-free name and
/// an OID matching the format, and `format_pretty` succeeds in both quoting
/// modes with one line per entry and only printable ASCII when quoting
/// non-ASCII bytes.
pub fn object_tree(data: &[u8]) {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match Tree::parse(format, data) {
            Ok(tree) => {
                for entry in tree.entries() {
                    assert!(!entry.name.is_empty());
                    assert!(!entry.name.contains(&0));
                    assert_eq!(entry.oid.format(), format);
                }
                let mut quoted = Vec::new();
                tree.format_pretty(true, &mut quoted).unwrap();
                assert_eq!(
                    quoted.iter().filter(|&&b| b == b'\n').count(),
                    tree.entries().len()
                );
                assert!(
                    quoted
                        .iter()
                        .all(|&b| (0x20..=0x7e).contains(&b) || b == b'\t' || b == b'\n')
                );

                let mut unquoted = Vec::new();
                tree.format_pretty(false, &mut unquoted).unwrap();
                assert_eq!(
                    unquoted.iter().filter(|&&b| b == b'\n').count(),
                    tree.entries().len()
                );
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

fn check_identity(ident: &Identity<'_>) {
    assert!(!ident.name.contains(&b'\n'));
    assert!(!ident.name.contains(&b'<'));
    assert!(!ident.name.contains(&b'>'));
    assert!(!ident.email.contains(&b'\n'));
    assert!(!ident.email.contains(&b'<'));
    assert!(!ident.email.contains(&b'>'));
    assert_eq!(ident.tz_offset.len(), 5);
    assert!(matches!(ident.tz_offset[0], b'+' | b'-'));
    assert!(ident.tz_offset[1..].iter().all(u8::is_ascii_digit));
}

/// Git commit objects in both SHA-1 and SHA-256: any bytes parse or yield an
/// error with a message, and parsed commits preserve format-matching OIDs and
/// well-formed author/committer identities.
#[expect(
    clippy::disallowed_methods,
    reason = "fuzzes the object's parser itself"
)]
pub fn object_commit(data: &[u8]) {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match Commit::parse(format, data) {
            Ok(commit) => {
                assert_eq!(commit.tree.format(), format);
                assert!(commit.parents.iter().all(|p| p.format() == format));
                check_identity(&commit.author);
                check_identity(&commit.committer);
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git annotated tag objects in both SHA-1 and SHA-256: any bytes parse or
/// yield an error with a message, and parsed tags preserve format-matching
/// OIDs, non-empty newline-free tag names, and well-formed optional tagger
/// identities.
pub fn object_tag(data: &[u8]) {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match Tag::parse(format, data) {
            Ok(tag) => {
                assert_eq!(tag.object.format(), format);
                assert!(!tag.name.is_empty());
                assert!(!tag.name.contains(&b'\n'));
                if let Some(tagger) = &tag.tagger {
                    check_identity(tagger);
                }
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Cap uncompressed loose-object and pack reads during fuzzing so zlib bombs
/// and huge tables cannot OOM.
const LOOSE_OBJECT_FUZZ_MAX_BYTES: usize = 256 * 1024;
const PACK_FUZZ_MAX_BYTES: usize = 256 * 1024;

/// Loose git objects in both SHA-1 and SHA-256: any bytes decode cleanly or
/// yield a formatted error, header decoding agrees with full object decoding,
/// and decoded objects re-hash to the returned object ID.
pub fn loose_object(data: &[u8]) {
    let header_res = decode_loose_header(data);
    if let Err(err) = &header_res {
        let _ = err.to_string();
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match decode_loose_object(format, data, LOOSE_OBJECT_FUZZ_MAX_BYTES) {
            Ok((oid, obj)) => {
                assert_eq!(oid.format(), format);
                let header = header_res
                    .as_ref()
                    .expect("decode_loose_object succeeded when decode_loose_header failed");
                assert_eq!(obj.kind, header.kind);
                assert_eq!(obj.data.len() as u64, header.size);
                assert!(obj.data.len() <= LOOSE_OBJECT_FUZZ_MAX_BYTES);
                if let Ok(rehashed) = grft_object::hash_object(format, obj.kind, &obj.data) {
                    assert_eq!(oid, rehashed);
                }
            }
            Err(OdbError::TooLarge { size, max }) => {
                assert_eq!(max, LOOSE_OBJECT_FUZZ_MAX_BYTES);
                assert!(size > LOOSE_OBJECT_FUZZ_MAX_BYTES as u64);
                assert_eq!(header_res.as_ref().ok().map(|h| h.size), Some(size));
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git pack indexes (`.idx` v1 and v2) in both SHA-1 and SHA-256: any bytes
/// parse or fail cleanly, and parsed indexes maintain strictly sorted entries,
/// valid fanout buckets, and working lookups.
pub fn pack_index(data: &[u8]) {
    if data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match PackIndex::parse(format, data) {
            Ok(idx) => {
                assert_eq!(idx.format(), format);
                assert!(matches!(idx.version(), 1 | 2));
                if format == ObjectFormat::Sha256 {
                    assert_eq!(idx.version(), 2);
                }
                assert_eq!(idx.pack_checksum().format(), format);
                assert_eq!(idx.index_checksum().format(), format);

                let mut prev = None;
                let mut count = 0usize;
                for (i, entry) in idx.entries().enumerate() {
                    count += 1;
                    assert_eq!(entry.oid.format(), format);
                    if idx.version() == 1 {
                        assert!(entry.crc32.is_none());
                    } else {
                        assert!(entry.crc32.is_some());
                    }
                    if let Some(p) = prev {
                        assert!(p < entry.oid);
                    }
                    prev = Some(entry.oid);
                    if i < LOOKUPS_CHECKED {
                        assert_eq!(idx.lookup(&entry.oid), Some(entry));
                    }
                }
                assert_eq!(count, idx.len());
                assert_eq!(idx.is_empty(), count == 0);
                let _ = idx.lookup(&format.null_id());
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git pack deltas: split `data` into `(base, delta)` using the leading
/// two-byte little-endian length prefix, then run `apply_delta` and verify
/// size bounds and header agreement.
pub fn pack_delta(data: &[u8]) {
    if data.len() < 2 || data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }
    let rest = &data[2..];
    let split = usize::from(u16::from_le_bytes([data[0], data[1]])) % (rest.len() + 1);
    let (base, delta) = rest.split_at(split);

    let header_res = read_delta_header(delta);
    if let Err(err) = &header_res {
        let _ = err.to_string();
    }

    match apply_delta(base, delta, PACK_FUZZ_MAX_BYTES) {
        Ok(out) => {
            assert!(out.len() <= PACK_FUZZ_MAX_BYTES);
            let (base_size, result_size) = header_res.expect("header succeeded with apply_delta");
            assert_eq!(base_size, base.len() as u64);
            assert_eq!(result_size, out.len() as u64);
        }
        Err(err) => {
            let _ = err.to_string();
        }
    }
}

/// Git packfiles (`.pack`) in both SHA-1 and SHA-256: parse the header, verify
/// checksum, walk entry spans, and inspect headers/objects cleanly without OOM
/// or panics.
pub fn pack_file(data: &[u8]) {
    if data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match PackFile::parse(format, data) {
            Ok(pack) => {
                assert_eq!(pack.format(), format);
                assert_eq!(pack.version(), 2);
                assert_eq!(pack.pack_checksum().format(), format);
                let _ = pack.verify_checksum();

                let mut offset = 12u64;
                let max_entries = pack.object_count().min(LOOKUPS_CHECKED as u32);
                for _ in 0..max_entries {
                    if offset >= pack.data_end() as u64 {
                        break;
                    }
                    let hdr_res = pack.read_header_at(offset, &mut |base_oid, _| {
                        Err(OdbError::NotFound(*base_oid))
                    });
                    let obj_res =
                        pack.read_object_at(offset, PACK_FUZZ_MAX_BYTES, &mut |base_oid, _| {
                            Err(OdbError::NotFound(*base_oid))
                        });
                    if let Ok(obj) = &obj_res {
                        let hdr = hdr_res
                            .as_ref()
                            .expect("read_object_at succeeded when read_header_at failed");
                        assert_eq!(obj.kind, hdr.kind);
                        assert_eq!(obj.data.len() as u64, hdr.size);
                        assert!(obj.data.len() <= PACK_FUZZ_MAX_BYTES);
                    }
                    match pack.entry_span_at(offset, PACK_FUZZ_MAX_BYTES) {
                        Ok((_, next)) if next > offset => offset = next,
                        _ => break,
                    }
                }
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git `packed-refs` files in both SHA-1 and SHA-256: any bytes parse or
/// fail cleanly, and parsed tables maintain strictly sorted names,
/// format-matching OIDs, and consistent lookups.
pub fn packed_refs(data: &[u8]) {
    if data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match PackedRefs::parse(format, data) {
            Ok(packed) => {
                let mut prev: Option<&[u8]> = None;
                let mut count = 0usize;
                for (name, oid, peeled) in packed.iter() {
                    count += 1;
                    assert!(!name.is_empty());
                    assert_eq!(oid.format(), format);
                    if let Some(p) = peeled {
                        assert_eq!(p.format(), format);
                    }
                    if let Some(prev_name) = prev {
                        assert!(prev_name < name);
                    }
                    prev = Some(name);
                    if count <= LOOKUPS_CHECKED {
                        assert_eq!(packed.get(name), Some((oid, peeled)));
                    }
                }
                assert_eq!(count, packed.len());
                assert_eq!(packed.is_empty(), count == 0);
                let _ = packed.is_fully_peeled();
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git reflog files (`logs/<ref>`) in both SHA-1 and SHA-256: any bytes
/// parse or fail cleanly, and parsed entries carry format-matching OIDs,
/// well-formed identities, and newline-free messages.
pub fn reflog(data: &[u8]) {
    if data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match parse_reflog(format, data) {
            Ok(entries) => {
                for entry in &entries {
                    assert_eq!(entry.old_oid.format(), format);
                    assert_eq!(entry.new_oid.format(), format);
                    assert!(!entry.identity.name.contains(&b'\n'));
                    assert!(!entry.identity.name.contains(&b'<'));
                    assert!(!entry.identity.name.contains(&b'>'));
                    assert!(!entry.identity.email.contains(&b'\n'));
                    assert!(!entry.identity.email.contains(&b'<'));
                    assert!(!entry.identity.email.contains(&b'>'));
                    assert_eq!(entry.identity.tz_offset.len(), 5);
                    assert!(matches!(entry.identity.tz_offset[0], b'+' | b'-'));
                    assert!(entry.identity.tz_offset[1..].iter().all(u8::is_ascii_digit));
                    assert!(!entry.message.contains(&b'\n'));
                }
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Reftable files (`REFT` v1/v2) and `tables.list` stacks in both SHA-1 and
/// SHA-256: any bytes parse or fail cleanly, and parsed tables maintain
/// sorted ref/log keys, format-matching OIDs, and consistent ref & reflog
/// lookups.
pub fn reftable(data: &[u8]) {
    if data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }

    match parse_tables_list(data) {
        Ok(names) => {
            for name in &names {
                assert!(!name.is_empty());
                assert_ne!(name.as_slice(), b".");
                assert!(!name.windows(2).any(|w| w == b".."));
                assert!(!name.contains(&b'/'));
                assert!(!name.contains(&b'\\'));
                assert!(!name.contains(&0));
            }
        }
        Err(err) => {
            let _ = err.to_string();
        }
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match Reftable::parse(format, data) {
            Ok(table) => {
                assert_eq!(table.format(), format);
                let version = table.header().version;
                assert!(matches!(version, 1 | 2));
                if format == ObjectFormat::Sha256 {
                    assert_eq!(version, 2);
                }
                assert!(table.header().min_update_index <= table.header().max_update_index);

                let refs = match table.iter_refs() {
                    Ok(refs) => refs,
                    Err(err) => {
                        let _ = err.to_string();
                        Vec::new()
                    }
                };
                let check_ref_value = |value: &ReftableRefValue| match value {
                    ReftableRefValue::Deletion => {}
                    ReftableRefValue::Direct(oid) => assert_eq!(oid.format(), format),
                    ReftableRefValue::Peeled { oid, peeled } => {
                        assert_eq!(oid.format(), format);
                        assert_eq!(peeled.format(), format);
                    }
                    ReftableRefValue::Symbolic(target) => assert!(!target.is_empty()),
                };
                let mut prev_ref: Option<&[u8]> = None;
                for (i, rec) in refs.iter().enumerate() {
                    assert!(!rec.name.is_empty());
                    if let Some(prev) = prev_ref {
                        assert!(prev < rec.name.as_slice());
                    }
                    prev_ref = Some(&rec.name);
                    check_ref_value(&rec.value);
                    if i < LOOKUPS_CHECKED {
                        match table.lookup_ref(&rec.name) {
                            Ok(Some(found)) => {
                                assert_eq!(found.name, rec.name);
                                check_ref_value(&found.value);
                            }
                            Ok(None) => {}
                            Err(err) => {
                                let _ = err.to_string();
                            }
                        }
                    }
                }
                let _ = table.lookup_ref(b"HEAD");

                let logs = match table.iter_logs() {
                    Ok(logs) => logs,
                    Err(err) => {
                        let _ = err.to_string();
                        Vec::new()
                    }
                };
                let mut prev_log_key: Option<(Vec<u8>, u64)> = None;
                for rec in &logs {
                    assert!(!rec.ref_name.is_empty());
                    assert!(!rec.ref_name.contains(&0));
                    let rev = u64::MAX - rec.update_index;
                    if let Some((prev_name, prev_rev)) = &prev_log_key {
                        assert!((prev_name.as_slice(), *prev_rev) < (rec.ref_name.as_slice(), rev));
                    }
                    prev_log_key = Some((rec.ref_name.clone(), rev));
                    if let ReftableLogValue::Update {
                        old_oid, new_oid, ..
                    } = &rec.value
                    {
                        assert_eq!(old_oid.format(), format);
                        assert_eq!(new_oid.format(), format);
                    }
                }

                let first_log_ref = logs.first().map(|r| r.ref_name.clone());
                let stack = ReftableStack::from_tables(vec![table]);
                if let Some(ref_name) = first_log_ref
                    && let Ok(entries) = stack.read_reflog(&ref_name)
                {
                    for entry in &entries {
                        assert_eq!(entry.identity.tz_offset.len(), 5);
                        assert!(matches!(entry.identity.tz_offset[0], b'+' | b'-'));
                        assert!(entry.identity.tz_offset[1..].iter().all(u8::is_ascii_digit));
                    }
                }
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git revision syntax (`parse_rev_spec` and `parse_range_spec`) and
/// `ShortId::from_hex` in both SHA-1 and SHA-256: any byte slice parses or
/// fails cleanly with zero panics, and valid short IDs satisfy length,
/// formatting, and round-trip invariants.
pub fn revision_spec(data: &[u8]) {
    if let Err(err) = parse_rev_spec(data) {
        let _ = err.to_string();
    }
    if let Err(err) = parse_range_spec(data) {
        let _ = err.to_string();
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match ShortId::from_hex(format, data) {
            Ok(short) => {
                assert_eq!(short.format(), format);
                assert!((MIN_SHORT_ID_LEN..=format.hex_len()).contains(&short.hex_len()));
                let rendered = short.to_string();
                assert_eq!(rendered.len(), short.hex_len());
                assert_eq!(short.is_full(), short.to_full().is_some());
                if let Some(full) = short.to_full() {
                    assert!(short.matches(&full));
                }
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git `multi-pack-index` (`MIDX`) files in both SHA-1 and SHA-256: any bytes
/// parse or fail cleanly, and parsed indexes preserve format-matching entries,
/// strictly sorted OIDs, bounded pack indices, and working lookups.
pub fn midx(data: &[u8]) {
    if data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match MultiPackIndex::parse(format, data) {
            Ok(midx) => {
                assert_eq!(midx.format(), format);
                assert!(matches!(midx.version(), 1 | 2));
                assert_eq!(midx.checksum().format(), format);
                let pack_count = midx.pack_names().len() as u32;
                let mut prev = None;
                let mut count = 0usize;
                for (i, entry) in midx.entries().enumerate() {
                    count += 1;
                    assert_eq!(entry.oid.format(), format);
                    assert!(entry.pack_index < pack_count);
                    if let Some(p) = prev {
                        assert!(p < entry.oid);
                    }
                    prev = Some(entry.oid);
                    if i < LOOKUPS_CHECKED {
                        assert_eq!(midx.lookup(&entry.oid), Some(entry));
                    }
                }
                assert_eq!(count, midx.len());
                assert_eq!(midx.is_empty(), count == 0);
                let _ = midx.lookup(&format.null_id());
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Git `commit-graph` (`CGPH`) files in both SHA-1 and SHA-256: any bytes
/// parse or fail cleanly, and parsed graphs preserve format-matching OIDs,
/// sorted commit lists, and consistent lookups when standalone.
pub fn commit_graph(data: &[u8]) {
    if data.len() > PACK_FUZZ_MAX_BYTES {
        return;
    }

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match CommitGraph::parse(format, data) {
            Ok(cg) => {
                assert_eq!(cg.format(), format);
                assert_eq!(cg.checksum().format(), format);
                assert_eq!(cg.layer_count(), 1);
                let mut prev = None;
                let mut count = 0usize;
                for (i, oid) in cg.commit_oids().enumerate() {
                    count += 1;
                    assert_eq!(oid.format(), format);
                    if let Some(p) = prev {
                        assert!(p < oid);
                    }
                    prev = Some(oid);
                    if i < LOOKUPS_CHECKED
                        && let Some(entry) = cg.lookup(&oid)
                    {
                        assert_eq!(entry.oid, oid);
                        assert_eq!(entry.tree_oid.format(), format);
                        assert!(entry.parents.iter().all(|p| p.format() == format));
                    }
                }
                assert_eq!(count, cg.len());
                assert_eq!(cg.is_empty(), count == 0);
                let _ = cg.lookup(&format.null_id());
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Alternate object database (`info/alternates` and
/// `GIT_ALTERNATE_OBJECT_DIRECTORIES`) parsers: any bytes parse into non-empty
/// path entries or fail cleanly with zero panics.
pub fn alternates(data: &[u8]) {
    match parse_alternates_file(data) {
        Ok(paths) => {
            for path in &paths {
                assert!(!path.is_empty());
            }
        }
        Err(err) => {
            let _ = err.to_string();
        }
    }

    match parse_alternate_env_list(data) {
        Ok(paths) => {
            for path in &paths {
                assert!(!path.is_empty());
            }
        }
        Err(err) => {
            let _ = err.to_string();
        }
    }
}

/// The shallow file in both formats: any bytes give IDs of the format, no more
/// than the lines and pieces there are, or a refused piece no longer than one.
pub fn shallow(data: &[u8]) {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        match parse_shallow(format, data) {
            Ok(ids) => {
                assert!(ids.iter().all(|id| id.format() == format));
                assert!(ids.len() <= data.len() / format.hex_len());
            }
            Err(ShallowError::BadLine(piece)) => {
                assert!(piece.len() as u64 <= grft_hash::SHALLOW_PIECE_MAX);
                assert!(!piece.contains(&0));
            }
            Err(err) => {
                let _ = err.to_string();
            }
        }
    }
}

/// Fails if what began at `started` took longer than an input of `len`
/// bytes may: a floor for a loaded machine, and then time in proportion.
fn within_time(started: std::time::Instant, len: usize) {
    let kibibytes = u32::try_from(len / 1024).unwrap_or(u32::MAX);
    let limit = CHECK_TIME_FLOOR.saturating_add(CHECK_TIME_PER_KIB.saturating_mul(kibibytes));
    let took = started.elapsed();
    assert!(took < limit, "{len} bytes took {took:?}");
}

const CHECK_TIME_FLOOR: std::time::Duration = std::time::Duration::from_secs(2);

const CHECK_TIME_PER_KIB: std::time::Duration = std::time::Duration::from_millis(20);

/// The checks of a tree, commit and tag before one is hashed, in both
/// formats: never a panic, a refusal says why, and time in proportion to
/// the input.
pub fn object_checks(data: &[u8]) {
    let started = std::time::Instant::now();
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        for kind in [ObjectType::Tree, ObjectType::Commit, ObjectType::Tag] {
            match check_object(format, kind, data, &|name| !name.contains(&b' ')) {
                Ok(checked) => assert!(
                    checked
                        .modules
                        .iter()
                        .chain(&checked.attributes)
                        .all(|oid| oid.format() == format)
                ),
                Err(CheckError::Malformed(lines)) => assert!(!lines.is_empty()),
            }
        }
    }
    within_time(started, data.len());
}

/// The blobs a tree's `.gitmodules` and `.gitattributes` entries name.
pub fn dot_blobs(data: &[u8]) {
    let started = std::time::Instant::now();
    let _ = check_attributes(data);
    for entry in Parser::blob(data, b"fuzz").map_while(Result::ok) {
        let _ = check_submodule(&entry.name(), entry.value());
    }
    within_time(started, data.len());
}

/// An attributes file: a scan that finds it inert where macros are allowed
/// finds no line converting where they are not.
pub fn attributes(data: &[u8]) {
    let started = std::time::Instant::now();
    let allowed = scan_attributes(data, true);
    let below = scan_attributes(data, false);
    if allowed == AttributesScan::Inert {
        assert_ne!(below, AttributesScan::Converts);
    }
    within_time(started, data.len());
}

/// A C-quoted path: what is read is no longer than what held it, and any
/// bytes quoted read back as they were.
pub fn unquote(data: &[u8]) {
    let started = std::time::Instant::now();
    if let Some((path, rest)) = unquote_c_style(data) {
        assert!(path.len() + rest.len() + 2 <= data.len());
    }
    for quote_non_ascii in [false, true] {
        let mut quoted = Vec::new();
        quote_path_c_style(data, quote_non_ascii, &mut quoted).expect("a Vec takes all");
        // A name with nothing to escape is written bare.
        if quoted != data {
            let read = unquote_c_style(&quoted).map(|(path, rest)| (path, rest.len()));
            assert_eq!(read, Some((data.to_vec(), 0)));
        }
    }
    within_time(started, data.len());
}
