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

/// A target's body: the fuzzer's bytes in.
pub type Target = fn(&[u8]);

/// Every target, by name, as `fuzz_targets/` and the replay test know them.
pub const TARGETS: &[(&str, Target)] = &[
    ("config_file", config_file),
    ("object_id_hex", object_id_hex),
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
