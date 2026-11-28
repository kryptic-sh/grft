//! The fuzz targets' bodies, one function per target taking the fuzzer's
//! bytes. The `fuzz_targets/` binaries only call them, so they build on
//! stable too, where `tests/replay.rs` runs every seed and regression input
//! through them.
//!
//! Each target checks an invariant where the code has one (a round trip, a
//! name that splits back into its parts), not only that nothing panics.

use std::path::Path;

use grft_config::{ConfigFile, ParseError, Parser};
use grft_hash::{ObjectFormat, ObjectId, ObjectIdError};
use grft_repo::gitfile::{GitfileSyntax, parse_commondir, parse_gitfile};
use grft_repo::settings::check_config;
use grft_repo::{Discovery, Format, report_line};

/// A target's body: the fuzzer's bytes in.
pub type Target = fn(&[u8]);

/// Every target, by name, as `fuzz_targets/` and the replay test know them.
pub const TARGETS: &[(&str, Target)] = &[
    ("config_file", config_file),
    ("object_id_hex", object_id_hex),
    ("gitfile", gitfile),
    ("repository_format", repository_format),
    ("repository_settings", repository_settings),
];

/// How many entries of one input have their lookups checked: each lookup
/// scans every entry, so checking them all would be quadratic in the input.
const LOOKUPS_CHECKED: usize = 64;

/// A config file: any bytes parse or are refused with a line number, the
/// parser yielding entries and then at most one error, and the whole-file
/// reading agreeing with it. What parses holds no NUL (git's names and
/// values are C strings), lies on lines that never go back, splits back
/// into its section, subsection and variable name, gives a value or an
/// error for every typed reading, and is found by its own name, but for
/// case.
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
        if i < LOOKUPS_CHECKED
            && let Some(found) = file.get(&name)
        {
            assert!(found.name().eq_ignore_ascii_case(&name), "{entry:?}");
        }
    }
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
