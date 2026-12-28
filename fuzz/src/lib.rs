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
    ObjectFormat,
    ObjectId,
    ObjectIdError,
};
use grft_object::{
    Commit,
    Identity,
    Tag,
    Tree,
};
use grft_odb::{
    OdbError,
    decode_loose_header,
    decode_loose_object,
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
    ("safe_directory", safe_directory),
    ("wildmatch", wildmatch),
    ("object_tree", object_tree),
    ("object_commit", object_commit),
    ("object_tag", object_tag),
    ("loose_object", loose_object),
];

/// How many entries of one input have their lookups checked: each lookup
/// scans every entry, so checking them all would be quadratic in the input.
const LOOKUPS_CHECKED: usize = 64;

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
    let folded = wildmatch(pattern, text, Flags { casefold: true });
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

/// Cap uncompressed loose-object reads during fuzzing so zlib bombs cannot OOM.
const LOOSE_OBJECT_FUZZ_MAX_BYTES: usize = 256 * 1024;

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
