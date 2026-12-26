//! Lookups and typed values against git 2.56.1. Each expected value is
//! what `/usr/bin/git` printed for the same file, named per test.

use std::path::Path;

use crate::{
    ConfigFile,
    Entry,
    NumberReason,
    Origin,
    Parser,
    ValueError,
};

fn file(data: &[u8], path: &str) -> ConfigFile {
    ConfigFile::parse(data, Path::new(path)).unwrap()
}

fn values<'a>(file: &'a ConfigFile, key: &[u8]) -> Vec<Option<&'a [u8]>> {
    file.get_all(key).map(Entry::value).collect()
}

const LOOKUPS: &[u8] = b"[Core]\n\tBare = false\n\tbare = true\n[Sec \"Sub\"]\n\tk = 1\n[sec \"sub\"]\n\tk = 2\n[A.B \"C\"]\n\tK = 3\n[Dep.Sub]\n\tk = 4\n[m]\nv = a\nv\nv =\nV = d\n";

#[test]
fn the_last_value_wins_and_names_match_as_git_matches_them() {
    let f = file(LOOKUPS, "f");
    // `git config --file f --get <key>`: the value, or exit 1 with nothing
    // printed where git finds no entry.
    let cases: &[(&[u8], Option<&[u8]>)] = &[
        (b"core.bare", Some(b"true")),
        (b"CORE.BARE", Some(b"true")),
        (b"sec.Sub.k", Some(b"1")),
        (b"SEC.Sub.K", Some(b"1")),
        (b"sec.sub.k", Some(b"2")),
        (b"sec.SUB.k", None),
        (b"a.b.C.k", Some(b"3")),
        // Only the part before the first dot is the section, so the `b` of
        // `[A.B "C"]` matches only in lowercase.
        (b"A.B.C.K", None),
        (b"a.B.C.k", None),
        (b"dep.sub.k", Some(b"4")),
        (b"Dep.sub.K", Some(b"4")),
        (b"dep.Sub.k", None),
        (b"m.v", Some(b"d")),
        (b"m.missing", None),
        // `error: key does not contain a section: nosection`, exit 1.
        (b"nosection", None),
        // `error: invalid key: m.1v`, exit 1.
        (b"m.1v", None),
    ];
    for &(key, git) in cases {
        let ours = f.get(key).map(|e| e.value().unwrap_or_default());
        assert_eq!(ours, git, "{}", String::from_utf8_lossy(key));
    }
}

#[test]
fn a_key_git_refuses_matches_nothing() {
    // `git config --file f --list` of this file prints `a.b.c d=1`,
    // `a.b.1c=2`, `..k=4` and `.k=5`: a NUL in a subsection ends the name,
    // which leaves names git would refuse as keys.
    let f = file(
        b"[a \"b.c d\0\"]\nk = 1\n[a \"b.1c\0\"]\nk = 2\n[.]\nk = 4\n[ \"k\0\"]\nx = 5\n",
        "f",
    );
    // `git config --file f --get <key>`.
    let cases: &[(&[u8], Option<&[u8]>)] = &[
        // `error: invalid key: a.b.c d`, exit 1.
        (b"a.b.c d", None),
        // `error: invalid key: a.b.1c`, exit 1.
        (b"a.b.1c", None),
        (b"..K", Some(b"4")),
        // `error: key does not contain a section: .k`, exit 1.
        (b".k", None),
    ];
    for &(key, git) in cases {
        let ours = f.get(key).map(|e| e.value().unwrap_or_default());
        assert_eq!(ours, git, "{}", String::from_utf8_lossy(key));
    }
}

/// A file, a key, and the name of the entry git finds for it.
type Case = (&'static [u8], &'static [u8], Option<&'static [u8]>);

#[test]
fn a_name_cut_at_a_nul_is_looked_up_like_any_other_key() {
    // `git config --file f --get <key>`: exit 0 where git finds the entry,
    // exit 1 where it does not. A lookup lowercases the last part of its
    // key, which in a cut name is a piece of the subsection.
    let cases: &[Case] = &[
        (b"[c \"S\0\"]y", b"c.S", None),
        (b"[c \"S\0\"]y", b"c.s", None),
        (b"[c \"s\0\"]y", b"c.s", Some(b"c.s")),
        (b"[c \"s\0\"]y", b"c.S", Some(b"c.s")),
    ];
    for &(data, key, git) in cases {
        let f = file(data, "f");
        let ours = f.get(key).map(Entry::name);
        assert_eq!(
            ours.as_deref(),
            git,
            "{} in {}",
            String::from_utf8_lossy(key),
            String::from_utf8_lossy(data)
        );
    }
}

#[test]
fn every_value_of_a_multi_valued_key_in_order() {
    let f = file(LOOKUPS, "f");
    // `git config --file f --null --get-all core.bare` prints
    // `false\0true\0`, and for `m.v` `a\0\0\0d\0`: the bare `v` and the
    // empty `v =` both print as empty, which is why they are told apart
    // here by `value()` rather than by git's output.
    assert_eq!(
        values(&f, b"core.bare"),
        [Some(&b"false"[..]), Some(b"true")]
    );
    assert_eq!(
        values(&f, b"M.V"),
        [Some(&b"a"[..]), None, Some(b""), Some(b"d")]
    );
    assert_eq!(values(&f, b"m.nothing"), Vec::<Option<&[u8]>>::new());
}

/// An entry's name, section, subsection and variable name.
type Parts<'a> = (Vec<u8>, &'a [u8], Option<&'a [u8]>, &'a [u8]);

fn parts(e: &Entry) -> Parts<'_> {
    (e.name(), e.section(), e.subsection(), e.key())
}

#[test]
fn names_split_into_section_subsection_and_key() {
    // `git config --file f --list` prints these names.
    let f = file(
        b"[Core]\nBare\n[Sec \"Sub.X\"]\nk\n[A.B]\nk\n[a \"\"]\nk\nkey\n",
        "f",
    );
    let got: Vec<_> = f.entries().iter().map(parts).collect();
    let want: Vec<Parts> = vec![
        (b"core.bare".to_vec(), b"core", None, b"bare"),
        (b"sec.Sub.X.k".to_vec(), b"sec", Some(b"Sub.X"), b"k"),
        (b"a.b.k".to_vec(), b"a", Some(b"b"), b"k"),
        (b"a..k".to_vec(), b"a", Some(b""), b"k"),
        (b"a..key".to_vec(), b"a", Some(b""), b"key"),
    ];
    assert_eq!(got, want);
    // `[a "b\0c"]` then `k = 1` lists as `a.b=1`: the name ends at the NUL,
    // and `--get A.B` prints 1.
    let f = file(b"[a \"b\0c\"]\nk = 1\n", "f");
    assert_eq!(
        parts(&f.entries()[0]),
        (b"a.b".to_vec(), &b"a"[..], None, &b"b"[..])
    );
    assert_eq!(f.get(b"A.B").and_then(Entry::value), Some(&b"1"[..]));
    // `key = v` before any header lists as `key=v`, and `--get key` is
    // `error: key does not contain a section: key`.
    let f = file(b"key = v\n", "f");
    assert_eq!(
        parts(&f.entries()[0]),
        (b"key".to_vec(), &b""[..], None, &b"key"[..])
    );
    assert!(f.get(b"key").is_none());
}

/// The line declaring `name` with `value`, quoted so any value survives, or
/// bare for no value.
fn declare(section: &str, name: &str, value: Option<&[u8]>) -> Vec<u8> {
    let mut out = format!("[{section}]\n\t{name}").into_bytes();
    if let Some(value) = value {
        out.extend(b" = \"");
        for &c in value {
            match c {
                b'\\' => out.extend(b"\\\\"),
                b'"' => out.extend(b"\\\""),
                b'\t' => out.extend(b"\\t"),
                c => out.push(c),
            }
        }
        out.push(b'"');
    }
    out.push(b'\n');
    out
}

type Expected<T> = (Option<&'static [u8]>, Result<T, &'static [u8]>);

/// `git config --file f --type=bool --get a.v` of `declare("a", "v", value)`:
/// what it printed, or its `fatal:` message (exit code 128).
const BOOLS: &[Expected<bool>] = &[
    (None, Ok(true)),
    (Some(b""), Ok(false)),
    (Some(b"true"), Ok(true)),
    (Some(b"TRUE"), Ok(true)),
    (Some(b"Yes"), Ok(true)),
    (Some(b"on"), Ok(true)),
    (Some(b"1"), Ok(true)),
    (Some(b"false"), Ok(false)),
    (Some(b"No"), Ok(false)),
    (Some(b"OFF"), Ok(false)),
    (Some(b"0"), Ok(false)),
    (Some(b"2"), Ok(true)),
    (Some(b"-1"), Ok(true)),
    (Some(b"1k"), Ok(true)),
    (Some(b"0k"), Ok(false)),
    (Some(b"0x0"), Ok(false)),
    (Some(b"0x10"), Ok(true)),
    (Some(b"010"), Ok(true)),
    (Some(b" 1"), Ok(true)),
    (Some(b"\t5"), Ok(true)),
    (
        Some(b"4294967296"),
        Err(b"bad boolean config value '4294967296' for 'a.v'"),
    ),
    (Some(b"2147483647"), Ok(true)),
    (
        Some(b"2147483648"),
        Err(b"bad boolean config value '2147483648' for 'a.v'"),
    ),
    (Some(b"-2147483648"), Ok(true)),
    (
        Some(b"-2147483649"),
        Err(b"bad boolean config value '-2147483649' for 'a.v'"),
    ),
    (
        Some(b"maybe"),
        Err(b"bad boolean config value 'maybe' for 'a.v'"),
    ),
    (
        Some(b"tru"),
        Err(b"bad boolean config value 'tru' for 'a.v'"),
    ),
    (
        Some(b"true "),
        Err(b"bad boolean config value 'true ' for 'a.v'"),
    ),
    (
        Some(b"yes!"),
        Err(b"bad boolean config value 'yes!' for 'a.v'"),
    ),
    (
        Some(b"0.5"),
        Err(b"bad boolean config value '0.5' for 'a.v'"),
    ),
    (Some(b"42"), Ok(true)),
    (Some(b"-42"), Ok(true)),
    (Some(b"+7"), Ok(true)),
    (Some(b"1K"), Ok(true)),
    (Some(b"2m"), Ok(true)),
    (Some(b"3G"), Err(b"bad boolean config value '3G' for 'a.v'")),
    (
        Some(b"1kb"),
        Err(b"bad boolean config value '1kb' for 'a.v'"),
    ),
    (Some(b"1t"), Err(b"bad boolean config value '1t' for 'a.v'")),
    (Some(b"0x1f"), Ok(true)),
    (Some(b"0X1F"), Ok(true)),
    (Some(b"017"), Ok(true)),
    (Some(b"08"), Err(b"bad boolean config value '08' for 'a.v'")),
    (Some(b"0x"), Err(b"bad boolean config value '0x' for 'a.v'")),
    (Some(b"0x1g"), Ok(true)),
    (Some(b"5 "), Err(b"bad boolean config value '5 ' for 'a.v'")),
    (
        Some(b"abc"),
        Err(b"bad boolean config value 'abc' for 'a.v'"),
    ),
    (
        Some(b"9223372036854775807"),
        Err(b"bad boolean config value '9223372036854775807' for 'a.v'"),
    ),
    (
        Some(b"9223372036854775808"),
        Err(b"bad boolean config value '9223372036854775808' for 'a.v'"),
    ),
    (
        Some(b"-9223372036854775808"),
        Err(b"bad boolean config value '-9223372036854775808' for 'a.v'"),
    ),
    (
        Some(b"-9223372036854775809"),
        Err(b"bad boolean config value '-9223372036854775809' for 'a.v'"),
    ),
    (
        Some(b"8589934591g"),
        Err(b"bad boolean config value '8589934591g' for 'a.v'"),
    ),
    (
        Some(b"8589934592g"),
        Err(b"bad boolean config value '8589934592g' for 'a.v'"),
    ),
    (
        Some(b"-8589934592g"),
        Err(b"bad boolean config value '-8589934592g' for 'a.v'"),
    ),
    (
        Some(b"-8589934593g"),
        Err(b"bad boolean config value '-8589934593g' for 'a.v'"),
    ),
    (
        Some(b"99999999999999999999x"),
        Err(b"bad boolean config value '99999999999999999999x' for 'a.v'"),
    ),
    (Some(b"-"), Err(b"bad boolean config value '-' for 'a.v'")),
    (Some(b"+"), Err(b"bad boolean config value '+' for 'a.v'")),
    (
        Some(b"1.5"),
        Err(b"bad boolean config value '1.5' for 'a.v'"),
    ),
    (
        Some(b"1 k"),
        Err(b"bad boolean config value '1 k' for 'a.v'"),
    ),
    (Some(b"2097151k"), Ok(true)),
    (
        Some(b"2097152k"),
        Err(b"bad boolean config value '2097152k' for 'a.v'"),
    ),
    (Some(b"-2097152k"), Ok(true)),
    (
        Some(b"-2097153k"),
        Err(b"bad boolean config value '-2097153k' for 'a.v'"),
    ),
    (Some(b"\x0b7"), Ok(true)),
    (
        Some(b"--1"),
        Err(b"bad boolean config value '--1' for 'a.v'"),
    ),
    (
        Some(b"0x-1"),
        Err(b"bad boolean config value '0x-1' for 'a.v'"),
    ),
    (Some(b"-0x10"), Ok(true)),
];

/// `git config --file f --type=int --get a.v`, which reads an `int64`, as
/// [`BOOLS`].
const INT64S: &[Expected<i64>] = &[
    (
        None,
        Err(b"bad numeric config value '' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b""),
        Err(b"bad numeric config value '' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"true"),
        Err(b"bad numeric config value 'true' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"TRUE"),
        Err(b"bad numeric config value 'TRUE' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"Yes"),
        Err(b"bad numeric config value 'Yes' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"on"),
        Err(b"bad numeric config value 'on' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"1"), Ok(1)),
    (
        Some(b"false"),
        Err(b"bad numeric config value 'false' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"No"),
        Err(b"bad numeric config value 'No' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"OFF"),
        Err(b"bad numeric config value 'OFF' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"0"), Ok(0)),
    (Some(b"2"), Ok(2)),
    (Some(b"-1"), Ok(-1)),
    (Some(b"1k"), Ok(1024)),
    (Some(b"0k"), Ok(0)),
    (Some(b"0x0"), Ok(0)),
    (Some(b"0x10"), Ok(16)),
    (Some(b"010"), Ok(8)),
    (Some(b" 1"), Ok(1)),
    (Some(b"\t5"), Ok(5)),
    (Some(b"4294967296"), Ok(4294967296)),
    (Some(b"2147483647"), Ok(2147483647)),
    (Some(b"2147483648"), Ok(2147483648)),
    (Some(b"-2147483648"), Ok(-2147483648)),
    (Some(b"-2147483649"), Ok(-2147483649)),
    (
        Some(b"maybe"),
        Err(b"bad numeric config value 'maybe' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"tru"),
        Err(b"bad numeric config value 'tru' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"true "),
        Err(b"bad numeric config value 'true ' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"yes!"),
        Err(b"bad numeric config value 'yes!' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"0.5"),
        Err(b"bad numeric config value '0.5' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"42"), Ok(42)),
    (Some(b"-42"), Ok(-42)),
    (Some(b"+7"), Ok(7)),
    (Some(b"1K"), Ok(1024)),
    (Some(b"2m"), Ok(2097152)),
    (Some(b"3G"), Ok(3221225472)),
    (
        Some(b"1kb"),
        Err(b"bad numeric config value '1kb' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"1t"),
        Err(b"bad numeric config value '1t' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"0x1f"), Ok(31)),
    (Some(b"0X1F"), Ok(31)),
    (Some(b"017"), Ok(15)),
    (
        Some(b"08"),
        Err(b"bad numeric config value '08' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"0x"),
        Err(b"bad numeric config value '0x' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"0x1g"), Ok(1073741824)),
    (
        Some(b"5 "),
        Err(b"bad numeric config value '5 ' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"abc"),
        Err(b"bad numeric config value 'abc' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"9223372036854775807"), Ok(9223372036854775807)),
    (
        Some(b"9223372036854775808"),
        Err(b"bad numeric config value '9223372036854775808' for 'a.v' in file f: out of range"),
    ),
    (Some(b"-9223372036854775808"), Ok(-9223372036854775808)),
    (
        Some(b"-9223372036854775809"),
        Err(b"bad numeric config value '-9223372036854775809' for 'a.v' in file f: out of range"),
    ),
    (Some(b"8589934591g"), Ok(9223372035781033984)),
    (
        Some(b"8589934592g"),
        Err(b"bad numeric config value '8589934592g' for 'a.v' in file f: out of range"),
    ),
    (Some(b"-8589934592g"), Ok(-9223372036854775808)),
    (
        Some(b"-8589934593g"),
        Err(b"bad numeric config value '-8589934593g' for 'a.v' in file f: out of range"),
    ),
    (
        Some(b"99999999999999999999x"),
        Err(b"bad numeric config value '99999999999999999999x' for 'a.v' in file f: out of range"),
    ),
    (
        Some(b"-"),
        Err(b"bad numeric config value '-' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"+"),
        Err(b"bad numeric config value '+' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"1.5"),
        Err(b"bad numeric config value '1.5' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"1 k"),
        Err(b"bad numeric config value '1 k' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"2097151k"), Ok(2147482624)),
    (Some(b"2097152k"), Ok(2147483648)),
    (Some(b"-2097152k"), Ok(-2147483648)),
    (Some(b"-2097153k"), Ok(-2147484672)),
    (Some(b"\x0b7"), Ok(7)),
    (
        Some(b"--1"),
        Err(b"bad numeric config value '--1' for 'a.v' in file f: invalid unit"),
    ),
    (
        Some(b"0x-1"),
        Err(b"bad numeric config value '0x-1' for 'a.v' in file f: invalid unit"),
    ),
    (Some(b"-0x10"), Ok(-16)),
];

/// What `int` (an `i32`) git 2.56.1 read `declare("core", <name>, value)`
/// as in a repository's `.git/config`, from `git rev-parse --git-dir`: the
/// number from `core.repositoryformatversion`'s `fatal: Expected git repo
/// version <= 1, found <N>`, else from `core.compression`'s `fatal: bad
/// zlib compression level <N>`, else from `core.abbrev`'s `error: abbrev
/// length out of range: <N>` (every value the first two accept is -1, 0
/// or 1, which the third refuses by name); or the `fatal:` message
/// reading `core.repositoryformatversion` gave (exit code 128).
const INTS: &[Expected<i32>] = &[
    (None, Err(b"bad numeric config value '' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b""), Err(b"bad numeric config value '' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"true"), Err(b"bad numeric config value 'true' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"TRUE"), Err(b"bad numeric config value 'TRUE' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"Yes"), Err(b"bad numeric config value 'Yes' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"on"), Err(b"bad numeric config value 'on' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"1"), Ok(1)),
    (Some(b"false"), Err(b"bad numeric config value 'false' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"No"), Err(b"bad numeric config value 'No' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"OFF"), Err(b"bad numeric config value 'OFF' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"0"), Ok(0)),
    (Some(b"2"), Ok(2)),
    (Some(b"-1"), Ok(-1)),
    (Some(b"1k"), Ok(1024)),
    (Some(b"0k"), Ok(0)),
    (Some(b"0x0"), Ok(0)),
    (Some(b"0x10"), Ok(16)),
    (Some(b"010"), Ok(8)),
    (Some(b" 1"), Ok(1)),
    (Some(b"\t5"), Ok(5)),
    (Some(b"4294967296"), Err(b"bad numeric config value '4294967296' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"2147483647"), Ok(2147483647)),
    (Some(b"2147483648"), Err(b"bad numeric config value '2147483648' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"-2147483648"), Ok(-2147483648)),
    (Some(b"-2147483649"), Err(b"bad numeric config value '-2147483649' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"maybe"), Err(b"bad numeric config value 'maybe' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"tru"), Err(b"bad numeric config value 'tru' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"true "), Err(b"bad numeric config value 'true ' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"yes!"), Err(b"bad numeric config value 'yes!' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"0.5"), Err(b"bad numeric config value '0.5' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"42"), Ok(42)),
    (Some(b"-42"), Ok(-42)),
    (Some(b"+7"), Ok(7)),
    (Some(b"1K"), Ok(1024)),
    (Some(b"2m"), Ok(2097152)),
    (Some(b"3G"), Err(b"bad numeric config value '3G' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"1kb"), Err(b"bad numeric config value '1kb' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"1t"), Err(b"bad numeric config value '1t' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"0x1f"), Ok(31)),
    (Some(b"0X1F"), Ok(31)),
    (Some(b"017"), Ok(15)),
    (Some(b"08"), Err(b"bad numeric config value '08' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"0x"), Err(b"bad numeric config value '0x' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"0x1g"), Ok(1073741824)),
    (Some(b"5 "), Err(b"bad numeric config value '5 ' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"abc"), Err(b"bad numeric config value 'abc' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"9223372036854775807"), Err(b"bad numeric config value '9223372036854775807' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"9223372036854775808"), Err(b"bad numeric config value '9223372036854775808' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"-9223372036854775808"), Err(b"bad numeric config value '-9223372036854775808' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"-9223372036854775809"), Err(b"bad numeric config value '-9223372036854775809' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"8589934591g"), Err(b"bad numeric config value '8589934591g' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"8589934592g"), Err(b"bad numeric config value '8589934592g' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"-8589934592g"), Err(b"bad numeric config value '-8589934592g' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"-8589934593g"), Err(b"bad numeric config value '-8589934593g' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"99999999999999999999x"), Err(b"bad numeric config value '99999999999999999999x' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"-"), Err(b"bad numeric config value '-' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"+"), Err(b"bad numeric config value '+' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"1.5"), Err(b"bad numeric config value '1.5' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"1 k"), Err(b"bad numeric config value '1 k' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"2097151k"), Ok(2147482624)),
    (Some(b"2097152k"), Err(b"bad numeric config value '2097152k' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"-2097152k"), Ok(-2147483648)),
    (Some(b"-2097153k"), Err(b"bad numeric config value '-2097153k' for 'core.repositoryformatversion' in file .git/config: out of range")),
    (Some(b"\x0b7"), Ok(7)),
    (Some(b"--1"), Err(b"bad numeric config value '--1' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"0x-1"), Err(b"bad numeric config value '0x-1' for 'core.repositoryformatversion' in file .git/config: invalid unit")),
    (Some(b"-0x10"), Ok(-16)),
];

fn message(err: &ValueError) -> Vec<u8> {
    err.to_string().into_bytes()
}

#[test]
fn booleans_read_as_git_reads_them() {
    for &(value, git) in BOOLS {
        let f = file(&declare("a", "v", value), "f");
        let ours = f.get_bool(b"a.v").map(Option::unwrap);
        assert_eq!(
            ours.map_err(|e| message(&e)),
            git.map_err(<[u8]>::to_vec),
            "{value:?}"
        );
    }
}

#[test]
fn int64s_read_as_git_reads_them() {
    for &(value, git) in INT64S {
        let f = file(&declare("a", "v", value), "f");
        let ours = f.get_int64(b"a.v").map(Option::unwrap);
        assert_eq!(
            ours.map_err(|e| message(&e)),
            git.map_err(<[u8]>::to_vec),
            "{value:?}"
        );
    }
}

#[test]
fn ints_read_as_git_reads_them() {
    for &(value, git) in INTS {
        let f = file(
            &declare("core", "repositoryformatversion", value),
            ".git/config",
        );
        let ours = f
            .get_int(b"core.repositoryformatversion")
            .map(Option::unwrap);
        assert_eq!(
            ours.map_err(|e| message(&e)),
            git.map_err(<[u8]>::to_vec),
            "{value:?}"
        );
    }
}

#[test]
fn value_errors_are_typed() {
    // `git config --file ./f --type=int --get a.n`: `fatal: bad numeric
    // config value '99999999999999999999' for 'a.n' in file ./f: out of
    // range`; `--type=bool --get a.b`: `fatal: bad boolean config value
    // 'maybe' for 'a.b'`; `--type=bool --get a.missing`: exit 1, nothing
    // printed.
    let f = file(b"[A]\nN = 99999999999999999999\nb = maybe\n", "./f");
    let err = f.get_int64(b"a.n").unwrap_err();
    assert_eq!(
        err.to_string(),
        "bad numeric config value '99999999999999999999' for 'a.n' in file ./f: out of range"
    );
    assert_eq!(
        err,
        ValueError::Number {
            name: b"a.n".to_vec(),
            value: b"99999999999999999999".to_vec(),
            origin: Origin::File("./f".into()),
            reason: NumberReason::OutOfRange,
        }
    );
    assert_eq!(
        f.get_bool(b"a.b"),
        Err(ValueError::Bool {
            name: b"a.b".to_vec(),
            value: b"maybe".to_vec(),
        })
    );
    assert_eq!(f.get_bool(b"a.missing"), Ok(None));
}

#[test]
fn a_bad_number_names_its_origin_as_git_does() {
    let bad = |origin| {
        Parser::new(b"[a]\n\tn = x\n", origin, usize::MAX)
            .next()
            .unwrap()
            .unwrap()
            .int()
            .unwrap_err()
            .to_string()
    };
    // `git config --blob <id> --type=int --get a.n`.
    assert_eq!(
        bad(Origin::Blob(
            b"ec2dd9b9741272b98e340e69c8b730fbfe22fd7c".to_vec()
        )),
        "bad numeric config value 'x' for 'a.n' in blob ec2dd9b9741272b98e340e69c8b730fbfe22fd7c: invalid unit"
    );
    // `git config --file - --type=int --get a.n`, the file on stdin.
    assert_eq!(
        bad(Origin::Stdin),
        "bad numeric config value 'x' for 'a.n' in standard input: invalid unit"
    );
    // `git -c a.n=x config --type=int --get a.n`.
    assert_eq!(
        bad(Origin::CommandLine(None)),
        "bad numeric config value 'x' for 'a.n': invalid unit"
    );
    // Not reachable from a command; config.c's wording.
    assert_eq!(
        bad(Origin::SubmoduleBlob(b"s".to_vec())),
        "bad numeric config value 'x' for 'a.n' in submodule-blob s: invalid unit"
    );
    assert_eq!(
        bad(Origin::CommandLine(Some(b"c".to_vec()))),
        "bad numeric config value 'x' for 'a.n' in command line c: invalid unit"
    );
    assert_eq!(
        bad(Origin::Other(b"o".to_vec())),
        "bad numeric config value 'x' for 'a.n' in o: invalid unit"
    );
}

#[test]
fn a_lookup_reads_only_the_last_value() {
    // `git status` in a repository with `index.skipHash = maybe` then
    // `= true` exits 0, and with the two the other way round fails with
    // `fatal: bad boolean config value 'maybe' for 'index.skiphash'`.
    let f = file(
        b"[index]\n\tskipHash = maybe\n\tskipHash = true\n",
        ".git/config",
    );
    assert_eq!(f.get_bool(b"index.skipHash"), Ok(Some(true)));
    let f = file(
        b"[index]\n\tskipHash = true\n\tskipHash = maybe\n",
        ".git/config",
    );
    assert_eq!(
        f.get_bool(b"index.skipHash").unwrap_err().to_string(),
        "bad boolean config value 'maybe' for 'index.skiphash'"
    );
    // `git status` with `index.version = x` then `= 2` exits 0, and the
    // other way round fails with `fatal: bad numeric config value 'x' for
    // 'index.version' in file .git/config: invalid unit`.
    let f = file(b"[index]\n\tversion = x\n\tversion = 2\n", ".git/config");
    assert_eq!(f.get_int(b"index.version"), Ok(Some(2)));
    let f = file(b"[index]\n\tversion = 2\n\tversion = x\n", ".git/config");
    assert_eq!(
        f.get_int(b"index.version").unwrap_err().to_string(),
        "bad numeric config value 'x' for 'index.version' in file .git/config: invalid unit"
    );
}

#[test]
fn a_reader_of_every_entry_stops_at_the_first_bad_one() {
    // `git rev-parse --git-dir` with `repositoryformatversion = x` then
    // `= 0`: `fatal: bad numeric config value 'x' for
    // 'core.repositoryformatversion' in file .git/config: invalid unit`.
    // It reads each entry in turn, as a walk of the entries does.
    let f = file(
        b"[core]\n\trepositoryformatversion = x\n\trepositoryformatversion = 0\n",
        ".git/config",
    );
    let first_error = f
        .entries()
        .iter()
        .filter(|e| e.name() == b"core.repositoryformatversion")
        .find_map(|e| e.int().err());
    assert_eq!(
        first_error.unwrap().to_string(),
        "bad numeric config value 'x' for 'core.repositoryformatversion' in file .git/config: invalid unit"
    );
    assert_eq!(f.get_int(b"core.repositoryformatversion"), Ok(Some(0)));
    // `git config --file f --type=int --get a.n` of `n = 1` then `n = 2k`
    // prints 2048.
    let f = file(b"[a]\nn = 1\nn = 2k\n", "f");
    assert_eq!(f.get_int64(b"a.n"), Ok(Some(2048)));
}
