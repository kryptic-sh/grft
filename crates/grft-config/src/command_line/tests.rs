//! The command line's config against git 2.56.1. Each expected value is
//! what `/usr/bin/git config --show-origin --list` printed with the
//! variables or `-c` arguments named: the `command line:` entries, or the
//! `error:` line before `fatal: unable to parse command-line config`.

use super::*;

/// The entries as git lists them, `name=value` or `name`, or the error.
fn listed(
    count: Option<&str>,
    vars: &[(&str, &str)],
    parameters: Option<&str>,
) -> Result<Vec<String>, String> {
    let var = |name: &str| {
        vars.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_bytes().to_vec())
    };
    command_line(count.map(str::as_bytes), var, parameters.map(str::as_bytes))
        .map(|entries| {
            entries
                .iter()
                .map(|e| {
                    let name = String::from_utf8_lossy(&e.name()).into_owned();
                    match e.value() {
                        Some(v) => format!("{name}={}", String::from_utf8_lossy(v)),
                        None => name,
                    }
                })
                .collect()
        })
        .map_err(|e| e.to_string())
}

fn params(value: &str) -> Result<Vec<String>, String> {
    listed(None, &[], Some(value))
}

#[test]
fn git_config_parameters_as_git_reads_it() {
    let ok = |list: &[&str]| Ok(list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    let bogus = || Err("bogus format in GIT_CONFIG_PARAMETERS".to_owned());
    let cases: &[(&str, Result<Vec<String>, String>)] = &[
        ("", ok(&[])),
        ("'a.b'='c'", ok(&["a.b=c"])),
        ("'a.b'", ok(&["a.b"])),
        ("'a.b='", ok(&["a.b="])),
        ("'a.b=c'", ok(&["a.b=c"])),
        ("'a.b'=''", ok(&["a.b="])),
        ("'a.b'=", ok(&["a.b"])),
        ("'a.b'= ", ok(&["a.b"])),
        ("'a.b'= 'x.y'", ok(&["a.b", "x.y"])),
        ("'a.b'=\t'x.y'", ok(&["a.b", "x.y"])),
        ("'a.b'   'x.y'", ok(&["a.b", "x.y"])),
        ("'a.b'\n'x.y'", ok(&["a.b", "x.y"])),
        ("'a.b'  ", ok(&["a.b"])),
        ("'a.b'='c' 'd.e'='f'", ok(&["a.b=c", "d.e=f"])),
        ("'a.b=c' 'd.e'='f'", ok(&["a.b=c", "d.e=f"])),
        ("'a.b'='c'\\''d'", ok(&["a.b=c'd"])),
        ("'a.b'='c'\\!'d'", ok(&["a.b=c!d"])),
        ("'a.b' 'c.d'", ok(&["a.b", "c.d"])),
        ("'A.B'='x'", ok(&["a.b=x"])),
        ("'a.B.C'='x'", ok(&["a.B.c=x"])),
        ("  'a.b'='c'", bogus()),
        ("\t'a.b'", bogus()),
        ("\n'a.b'", bogus()),
        (" ", bogus()),
        ("'a.b'='c''d.e'='f'", bogus()),
        ("'a.b''x.y'", bogus()),
        ("'a.b'='c'x", bogus()),
        ("'a.b' ='c'", bogus()),
        ("'a.b'=c", bogus()),
        ("'a.b'=='x'", bogus()),
        ("'a.b'='c'='d'", bogus()),
        ("'a.b'=''=''", bogus()),
        ("a.b", bogus()),
        ("bogus", bogus()),
        ("'a.b", bogus()),
        ("'a.b'='c", bogus()),
        ("'a.b'='c\\'d'", bogus()),
        ("'a.b'='c'\\'", bogus()),
        ("'a.b'='c'\\''", bogus()),
        ("'a.b'='c'\\x'd'", bogus()),
        ("'a''.b'='c'", bogus()),
        (
            "'a.b'= 'c'",
            Err("key does not contain a section: c".into()),
        ),
        ("'a.b'\\'''", Err("invalid key: a.b'".into())),
        ("'a.b=c'='d'", Err("invalid key: a.b=c".into())),
        ("'foo'", Err("key does not contain a section: foo".into())),
        (
            "'foo'='x'",
            Err("key does not contain a section: foo".into()),
        ),
        ("''", Err("bogus config parameter: ".into())),
        ("'=x'", Err("bogus config parameter: =x".into())),
        ("''=''", Err("empty config key".into())),
        // git takes each item's key once the item has ended, before it
        // reads on.
        ("'foo' x", Err("key does not contain a section: foo".into())),
        (
            "'foo' 'bad",
            Err("key does not contain a section: foo".into()),
        ),
        ("'a_b.c'='x' 'bad", Err("invalid key: a_b.c".into())),
        ("'a_b.c'='x' x", Err("invalid key: a_b.c".into())),
        ("'a_b.c'= 'bad", Err("invalid key: a_b.c".into())),
        (
            "'a.b'='c' 'a_b.c'='x' 'bad",
            Err("invalid key: a_b.c".into()),
        ),
        ("'' 'bad", Err("bogus config parameter: ".into())),
        ("''='' 'bad", Err("empty config key".into())),
        ("'a_b.c'='x'x", bogus()),
        ("'a_b.c'=x", bogus()),
        ("'foo'x", bogus()),
        ("'a.b'='c' x", bogus()),
        // Only a space, tab, newline or carriage return separates items.
        ("'a.b'='x'\r", ok(&["a.b=x"])),
        ("'a.b'='x'\x0c", bogus()),
        ("'a.b'='x'\x0b", bogus()),
        ("'a.b'\x0c'c.d'", bogus()),
        ("'a.b'=\x0c'c.d'", bogus()),
    ];
    for (value, want) in cases {
        assert_eq!(&params(value), want, "{value:?}");
    }
}

#[test]
fn git_config_count_as_git_reads_it() {
    let pair = [("GIT_CONFIG_KEY_0", "a.b"), ("GIT_CONFIG_VALUE_0", "c")];
    let ok = || Ok(vec!["a.b=c".to_owned()]);
    let none = || Ok(Vec::new());
    let bogus = || Err("bogus count in GIT_CONFIG_COUNT".to_owned());
    let many = || Err("too many entries in GIT_CONFIG_COUNT".to_owned());
    let cases: &[(&str, Result<Vec<String>, String>)] = &[
        ("1", ok()),
        ("0", none()),
        ("", none()),
        ("-0", none()),
        (" 1", ok()),
        ("+1", ok()),
        ("01", ok()),
        ("1 ", bogus()),
        ("  2 ", bogus()),
        (" ", bogus()),
        ("+", bogus()),
        ("-", bogus()),
        ("x", bogus()),
        ("1x", bogus()),
        ("1k", bogus()),
        ("0x1", bogus()),
        ("-1", many()),
        ("2147483648", many()),
        ("99999999999999999999", many()),
        ("18446744073709551615", many()),
        ("18446744073709551616", many()),
        // 64-bit `unsigned long` on LP64 Unix, 32-bit on Windows (LLP64) and
        // 32-bit Unix (ILP32), where `strtoul` wraps at 2^32 instead of 2^64.
        (
            "-18446744073709551615",
            if std::ffi::c_ulong::BITS == 32 {
                many()
            } else {
                ok()
            },
        ),
        (
            "-4294967295",
            if std::ffi::c_ulong::BITS == 32 {
                ok()
            } else {
                many()
            },
        ),
        ("4294967296", many()),
        ("-18446744073709551616", many()),
        ("-99999999999999999999", many()),
        ("2", Err("missing config key GIT_CONFIG_KEY_1".into())),
        (
            "2147483647",
            Err("missing config key GIT_CONFIG_KEY_1".into()),
        ),
    ];
    for (count, want) in cases {
        assert_eq!(&listed(Some(count), &pair, None), want, "{count:?}");
    }
    let one = |vars: &[(&str, &str)]| listed(Some("1"), vars, None);
    assert_eq!(
        one(&[("GIT_CONFIG_KEY_0", "a.b")]),
        Err("missing config value GIT_CONFIG_VALUE_0".into())
    );
    assert_eq!(
        one(&[("GIT_CONFIG_VALUE_0", "c")]),
        Err("missing config key GIT_CONFIG_KEY_0".into())
    );
    assert_eq!(
        one(&[("GIT_CONFIG_KEY_0", "a.b"), ("GIT_CONFIG_VALUE_0", "")]),
        Ok(vec!["a.b=".into()])
    );
    assert_eq!(
        one(&[("GIT_CONFIG_KEY_0", ""), ("GIT_CONFIG_VALUE_0", "x")]),
        Err("empty config key".into())
    );
    assert_eq!(
        one(&[("GIT_CONFIG_KEY_0", "A.B"), ("GIT_CONFIG_VALUE_0", "x")]),
        Ok(vec!["a.b=x".into()])
    );
    // The value is missing before the key is looked at.
    assert_eq!(
        listed(
            Some("2"),
            &[pair[0], pair[1], ("GIT_CONFIG_KEY_1", "foo")],
            None
        ),
        Err("missing config value GIT_CONFIG_VALUE_1".into())
    );
}

/// `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=t.v GIT_CONFIG_VALUE_0=count
/// GIT_CONFIG_PARAMETERS="'t.v'='params'" git -c t.v=dashc config
/// --show-origin --get-all t.v` lists `count`, `params`, `dashc`.
#[test]
fn the_count_pairs_come_first() {
    let mut parameters = b"'t.v'='params'".to_vec();
    parameters = push_parameter(Some(&parameters), b"t.v=dashc");
    let got = listed(
        Some("1"),
        &[("GIT_CONFIG_KEY_0", "t.v"), ("GIT_CONFIG_VALUE_0", "count")],
        Some(std::str::from_utf8(&parameters).unwrap()),
    );
    assert_eq!(
        got,
        Ok(vec![
            "t.v=count".into(),
            "t.v=params".into(),
            "t.v=dashc".into()
        ])
    );
    let entries = command_line(None, |_| None, Some(b"'a.b'")).unwrap();
    assert_eq!(entries[0].origin(), &Origin::CommandLine(None));
    assert_eq!(entries[0].section(), b"a");
    assert_eq!(entries[0].key(), b"b");
}

/// What git puts in `GIT_CONFIG_PARAMETERS` for the programs it runs:
/// `git -c 'alias.p=!printenv GIT_CONFIG_PARAMETERS' -c A.B.C=x -c y.z -c
/// "q.r=it's!" p` prints the first line, and with `GIT_CONFIG_PARAMETERS="'x.y'  "`
/// git adds one space after what was there.
#[test]
fn dash_c_adds_to_the_parameters_as_git_does() {
    let mut p = push_parameter(None, b"alias.p=!printenv GIT_CONFIG_PARAMETERS");
    for arg in [&b"A.B.C=x"[..], b"y.z", b"q.r=it's!"] {
        p = push_parameter(Some(&p), arg);
    }
    assert_eq!(
        String::from_utf8(p).unwrap(),
        r"'alias.p'=''\!'printenv GIT_CONFIG_PARAMETERS' 'A.B.C'='x' 'y.z'= 'q.r'='it'\''s'\!''"
    );
    assert_eq!(push_parameter(Some(b""), b"a.b=c"), b"'a.b'='c'");
    assert_eq!(push_parameter(Some(b"'x.y'  "), b"a"), b"'x.y'   'a'=");
    // And reading it back gives what `-c` said, `=` and all.
    let entries = command_line(None, |_| None, Some(&push_parameter(None, b"a.b=c=d"))).unwrap();
    assert_eq!(entries[0].value(), Some(&b"c=d"[..]));
    let entries = command_line(None, |_| None, Some(&push_parameter(None, b""))).unwrap_err();
    assert_eq!(entries.to_string(), "empty config key");
}
