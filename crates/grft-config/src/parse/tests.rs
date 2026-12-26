//! The parser against git 2.56.1. Each case's expected value is what
//! `/usr/bin/git config --file f --null --list` printed for the input
//! written to `f`: its stdout, and for a rejected file also the line number
//! of its `fatal: bad config line <N> in file f` (exit code 128). git
//! prints the entries before a bad line, so they are pinned too.

use std::path::Path;

use super::READ_LIMIT;
use crate::{
    ConfigFile,
    Origin,
    ParseError,
    Parser,
};

/// What git prints for the entries: each as `name\nvalue\0`, or `name\0`
/// for a variable with no `=`.
fn null_list<'a>(entries: impl IntoIterator<Item = &'a crate::Entry>) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        out.extend(entry.name());
        if let Some(value) = entry.value() {
            out.push(b'\n');
            out.extend(value);
        }
        out.push(0);
    }
    out
}

/// The entries `parser` yields before it stops, and the line of its error
/// if it stopped at one.
fn walk(parser: Parser) -> (Vec<u8>, Option<usize>) {
    let mut entries = Vec::new();
    for item in parser {
        match item {
            Ok(entry) => entries.push(entry),
            Err(ParseError::BadLine { line, .. }) => return (null_list(&entries), Some(line)),
        }
    }
    (null_list(&entries), None)
}

type Case = (&'static [u8], Result<&'static [u8], (&'static [u8], usize)>);

const CASES: &[Case] = &[
    // sections and keys
    (
        b"[core]\n\tbare = true\n\tKey\n\tE =\n",
        Ok(b"core.bare\ntrue\0core.key\0core.e\n\0"),
    ),
    // a key before any section
    (b"key = v\n", Ok(b"key\nv\0")),
    // a key at the end with no newline
    (b"[a]\nk", Ok(b"a.k\0")),
    // an empty value at the end with no newline
    (b"[a]\nk =", Ok(b"a.k\n\0")),
    // section and key names are lowercased
    (b"[CoRe]\nBaRe = 1\n", Ok(b"core.bare\n1\0")),
    // a quoted subsection keeps its case
    (b"[Sec \"SuB\"]\nK = 1\n", Ok(b"sec.SuB.k\n1\0")),
    // subsection escapes
    (b"[a \"b\\\"c\\\\d\\x\"]\nk = 1\n", Ok(b"a.b\"c\\dx.k\n1\0")),
    // the deprecated subsection form is lowercased
    (b"[A.B]\nK = 1\n", Ok(b"a.b.k\n1\0")),
    // a dotted section with a subsection
    (b"[A.B \"C\"]\nK = 1\n", Ok(b"a.b.C.k\n1\0")),
    // an empty subsection
    (b"[a \"\"]\nk = 1\n", Ok(b"a..k\n1\0")),
    // a header of just a dot
    (b"[.]\nk = 1\n", Ok(b"..k\n1\0")),
    // a header ending in a dot
    (b"[a.]\nk=1\n", Ok(b"a..k\n1\0")),
    // a header starting with a dot
    (b"[.a]\nk=1\n", Ok(b".a.k\n1\0")),
    // two dots in a header
    (b"[a..B]\nk=1\n", Ok(b"a..b.k\n1\0")),
    // no section name before the subsection
    (b"[ \"b\"]\nk=1\n", Ok(b".b.k\n1\0")),
    // spaces and tabs before the subsection
    (b"[a  \t\"b\"]\nk=1\n", Ok(b"a.b.k\n1\0")),
    // a lone CR before the subsection
    (b"[a\r\"b\"]\nk=1\n", Ok(b"a.b.k\n1\0")),
    // a dash in a section
    (b"[a-b]\nk = 1\n", Ok(b"a-b.k\n1\0")),
    // UTF-8 in a subsection
    (b"[a \"\xc3\xa9\"]\nk=1\n", Ok(b"a.\xc3\xa9.k\n1\0")),
    // entries on the header's line
    (b"[a]k=1\n[b]   l=2 [c] m\n", Ok(b"a.k\n1\0b.l\n2 [c] m\0")),
    // a repeated section
    (b"[a]\nk = 1\n[a]\nk = 2\n", Ok(b"a.k\n1\0a.k\n2\0")),
    // a dash and digits in a key
    (b"[a]\nk-1 = 1\nK2=2\n", Ok(b"a.k-1\n1\0a.k2\n2\0")),
    // internal whitespace is kept
    (
        b"[a]\nk = x   y  \nl = x\t\ty\t\n",
        Ok(b"a.k\nx   y\0a.l\nx\t\ty\0"),
    ),
    // leading whitespace on the line
    (b"[a]\n  \t k = 1\n", Ok(b"a.k\n1\0")),
    // whitespace around =
    (b"[a]\nk\t =\t1\n", Ok(b"a.k\n1\0")),
    // quotes keep whitespace
    (b"[a]\nk = \" x \" y \"\" \n", Ok(b"a.k\n x  y \0")),
    // an empty quoted value after text
    (b"[a]\nk = x \"\" \n", Ok(b"a.k\nx \0")),
    // an empty quoted value
    (b"[a]\nk = \"\"", Ok(b"a.k\n\0")),
    // comments after values
    (
        b"[a]\nk = a#b\nl = \"a#b\"\nm = a;b\nn = 1 # c\n",
        Ok(b"a.k\na\0a.l\na#b\0a.m\na\0a.n\n1\0"),
    ),
    // comments after headers and quotes in comments
    (b"[a] # c\nk = 1 ; \"c\n", Ok(b"a.k\n1\0")),
    // a quoted comment character mid-value
    (b"[a]\nk = 1 \"#\" 2\n", Ok(b"a.k\n1 # 2\0")),
    // comment lines
    (b"\n\n  ; c\n# [b]\n[a] ; c\n  k = 1\n", Ok(b"a.k\n1\0")),
    // a comment line before any section
    (b"# [a]\nk=1\n", Ok(b"k\n1\0")),
    // the escapes
    (
        b"[a]\nk = a\\\\b\\\"c\\td\\ne\\bf\n",
        Ok(b"a.k\na\\b\"c\td\ne\x08f\0"),
    ),
    // an escaped quote outside quotes
    (b"[a]\nk = \\\" x\n", Ok(b"a.k\n\" x\0")),
    // an escaped backslash at the end
    (b"[a]\nk = \\\\\n", Ok(b"a.k\n\\\0")),
    // a continuation
    (b"[a]\nk = a\\\n  b\n", Ok(b"a.k\na  b\0")),
    // a continuation inside quotes
    (b"[a]\nk = \"a\\\nb\"\n", Ok(b"a.k\nab\0")),
    // a continuation keeps the space before it
    (b"[a]\nk = a \\\n\n", Ok(b"a.k\na \0")),
    // a continuation at the end of the input
    (b"[a]\nk = \\", Ok(b"a.k\n\0")),
    // a continuation then an empty line
    (b"[a]\nk = \\\n", Ok(b"a.k\n\0")),
    // a CRLF continuation
    (b"[a]\r\nk = 1 \\\r\n 2\r\n", Ok(b"a.k\n1  2\0")),
    // a continuation of a backslash before CRLF
    (b"[a]\nk = a\\\r\nb\n", Ok(b"a.k\nab\0")),
    // CRLF line endings
    (b"[a]\r\nk = 1\r\nl\r\n", Ok(b"a.k\n1\0a.l\0")),
    // a lone CR at the end of a value
    (b"[a]\nk = v\r", Ok(b"a.k\nv\0")),
    // a lone CR inside a value
    (b"[a]\nk = 1\r2\r\n", Ok(b"a.k\n1\r2\0")),
    // a lone CR before trailing space
    (b"[a]\nk = 1\r \n", Ok(b"a.k\n1\0")),
    // a lone CR between lines
    (b"[a]\r[b]\nk=1\n", Ok(b"b.k\n1\0")),
    // VT and FF are not whitespace
    (
        b"[a]\nk =\x0b1\x0b\nl = 1\x0c\n",
        Ok(b"a.k\n\x0b1\x0b\0a.l\n1\x0c\0"),
    ),
    // a UTF-8 BOM
    (b"\xef\xbb\xbf[a]\nk=1\n", Ok(b"a.k\n1\0")),
    // UTF-8 in a value
    (b"[a]\nk = \xc3\xa9\n", Ok(b"a.k\n\xc3\xa9\0")),
    // a NUL ends a value
    (b"[a]\nk = x\0y\nl = 2\n", Ok(b"a.k\nx\0a.l\n2\0")),
    // a NUL in a subsection ends the name
    (b"[a \"b\0c\"]\nk = 1\n", Ok(b"a.b\n1\0")),
    // a name cut at a NUL keeps the subsection's case in its last part
    (b"[c \"S\0\"]y", Ok(b"c.S\0")),
    (b"[c \"s\0\"]y", Ok(b"c.s\0")),
    // an empty file
    (b"", Ok(b"")),
    // only a newline
    (b"\n", Ok(b"")),
    // a comment after a bare key
    (b"[a]\nkey # c\n", Err((b"", 2))),
    // a semicolon comment after a bare key
    (b"[a]\nkey ; c\n", Err((b"", 2))),
    // a key starting with a digit
    (b"[a]\n1k = 1\n", Err((b"", 2))),
    // an underscore in a key
    (b"[a]\nk_1 = 1\n", Err((b"", 2))),
    // UTF-8 in a key
    (b"[a]\n\xc3\xa9=1\n", Err((b"", 2))),
    // a key with two words
    (b"[a]\nk v\n", Err((b"", 2))),
    // VT after a key
    (b"[a]\nk\x0b= 1\n", Err((b"", 2))),
    // a lone CR after a key
    (b"[a]\nk\r", Err((b"", 2))),
    // an underscore in a section
    (b"[a-b_c]\nk = 1\n", Err((b"", 1))),
    // a NUL in a section
    (b"[c\0d]\nk = v\n", Err((b"", 1))),
    // a NUL in a key
    (b"[c]\nk\0y = v\n", Err((b"", 2))),
    // UTF-8 in a section
    (b"[\xc3\xa9]\nk=1\n", Err((b"", 1))),
    // an empty section
    (b"[]\nk = 1\n", Err((b"", 1))),
    // a bad first character
    (b"!\n", Err((b"", 1))),
    // a bad line after good ones
    (
        b"\n\n  ; c\n# c\n[a] ; c\n  k = 1\n!",
        Err((b"a.k\n1\0", 7)),
    ),
    // a backslash line
    (b"[a]\n\\\n", Err((b"", 2))),
    // an unterminated quote
    (b"[a]\nk = \"x\n", Err((b"", 2))),
    // an unterminated quote at the end
    (b"[a]\nk = \"x", Err((b"", 2))),
    // an unterminated quote on a continued line
    (b"[a]\nk = \"x\\\ny\\\nz\n", Err((b"", 4))),
    // a continuation into the end inside quotes
    (b"[a]\nk = \"x\\", Err((b"", 3))),
    // a lone quote at the end
    (b"[a]\nk = \"", Err((b"", 2))),
    // an unterminated quote in CRLF
    (b"[a]\r\nk = 1\r\nl = \"x\r\n", Err((b"a.k\n1\0", 3))),
    // an invalid escape
    (b"[a]\nk = a\\qb\n", Err((b"", 2))),
    // an invalid escape on a continued line
    (b"[a]\nk = x\\\ny\\\nz\\q\n", Err((b"", 4))),
    // an escaped lone CR
    (b"[a]\nk = a\\\rb\n", Err((b"", 2))),
    // an unclosed header
    (b"[a\n", Err((b"", 1))),
    // an unclosed header at the end
    (b"[a", Err((b"", 2))),
    // a lone bracket at the end
    (b"[", Err((b"", 2))),
    // an unclosed header after a space
    (b"[a \n", Err((b"", 1))),
    // an unclosed header after a space at the end
    (b"[a ", Err((b"", 1))),
    // a header broken by CRLF
    (b"[a\r\n\"b\"]\nk=1\n", Err((b"", 1))),
    // an unclosed subsection
    (b"[a \"b\n", Err((b"", 1))),
    // an unclosed subsection at the end
    (b"[a \"b\\", Err((b"", 1))),
    // a continued subsection
    (b"[a \"b\\\nc\"]\n", Err((b"", 1))),
    // no bracket after the subsection
    (b"[a \"b\"\n", Err((b"", 2))),
    // no bracket after the subsection at the end
    (b"[a \"b\"", Err((b"", 2))),
    // text after the subsection
    (b"[a \"b\"x\n", Err((b"", 1))),
    // a space after the subsection
    (b"[a \"b\" ]\nk=1\n", Err((b"", 1))),
    // an unquoted subsection
    (b"[a x]\n", Err((b"", 1))),
    // a section after a blank line, unclosed at the end
    (b"[a]\nk = 1\n\n[b", Err((b"a.k\n1\0", 5))),
    // a partial BOM
    (b"\xef\xbb[a]\nk=1\n", Err((b"", 1))),
    // a lone BOM byte
    (b"\xef", Err((b"", 2))),
    // a lone BOM byte and a newline
    (b"\xef\n", Err((b"", 2))),
    // two BOMs
    (b"\xef\xbb\xbf\xef\xbb\xbf[a]\nk=1\n", Err((b"", 1))),
    // a BOM after a space
    (b" \xef\xbb\xbf[a]\nk=1\n", Err((b"", 1))),
];

#[test]
fn every_case_reads_as_git_reads_it() {
    let mut failures = Vec::new();
    for &(input, git) in CASES {
        let git = match git {
            Ok(list) => (list, None),
            Err((list, line)) => (list, Some(line)),
        };
        let ours = walk(Parser::file(input, Path::new("f")));
        if (ours.0.as_slice(), ours.1) != git {
            failures.push(format!(
                "{:?}: git {:?} {:?}, ours {:?} {:?}",
                String::from_utf8_lossy(input),
                String::from_utf8_lossy(git.0),
                git.1,
                String::from_utf8_lossy(&ours.0),
                ours.1,
            ));
        }
        // The whole-file reading agrees with the walk.
        let file = ConfigFile::parse(input, Path::new("f"));
        match (&file, git.1) {
            (Ok(file), None) => assert_eq!(null_list(file.entries()), git.0),
            (Err(ParseError::BadLine { line, .. }), Some(git)) => assert_eq!(*line, git),
            _ => failures.push(format!("{input:?}: ConfigFile::parse gave {file:?}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_bad_line_is_git_s_message_with_the_caller_s_path() {
    // `git config --file .git/config --list` of this file prints
    // `fatal: bad config line 3 in file .git/config`.
    let err = ConfigFile::parse(b"[core]\n\tbare\n!\n", Path::new(".git/config")).unwrap_err();
    assert_eq!(err.to_string(), "bad config line 3 in file .git/config");
    assert_eq!(
        err,
        ParseError::BadLine {
            line: 3,
            origin: Origin::File(".git/config".into()),
        }
    );
}

#[test]
fn entries_come_before_the_bad_line_that_follows_them() {
    // `git rev-parse --git-dir` in a repository with this `.git/config`
    // fails with `fatal: bad numeric config value 'x' for
    // 'core.repositoryformatversion' in file .git/config: invalid unit`,
    // not with the bad line 4: it reads each entry as it is parsed.
    let data = b"[core]\n\trepositoryformatversion = x\n\tbare = false\n!\n";
    let mut parser = Parser::file(data, Path::new(".git/config"));
    let first = parser.next().unwrap().unwrap();
    assert_eq!(
        first.int().unwrap_err().to_string(),
        "bad numeric config value 'x' for 'core.repositoryformatversion' in file .git/config: invalid unit"
    );
    assert_eq!(parser.next().unwrap().unwrap().name(), b"core.bare");
    assert_eq!(
        parser.next().unwrap().unwrap_err().to_string(),
        "bad config line 4 in file .git/config"
    );
    assert!(parser.next().is_none());
}

/// The lines after `[core]\n\trepositoryformatversion = 1\n[extensions]\n`
/// in a repository's `.git/config`, and the line of
/// `fatal: bad config line <N> in file .git/config` that `git rev-parse
/// --git-dir` gives after refusing `extensions.objectformat` (its first
/// line is the `error:` named in each comment).
const ENTRY_LINES: &[(&[u8], usize)] = &[
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = bogus\n", 4),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = bo\\\ngu\\\ns\n", 6),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = \"bo\\\ngus\" # c\n\n", 5),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = bogus", 4),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = bogus\\", 5),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = bogus\\\n", 5),
    // error: missing value for 'extensions.objectformat'
    (b"\tobjectformat\n", 4),
    // error: missing value for 'extensions.objectformat'
    (b"\tobjectformat", 4),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = bo\\\r\ngus\r\n", 5),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\n\n\tobjectformat = bogus ; c\n[x]\n", 6),
    // error: invalid value for 'extensions.objectformat': 'bogus'
    (b"\tobjectformat = \\\n\\\n\\\nbogus\n", 7),
];

#[test]
fn an_entry_s_line_is_the_one_git_names() {
    for &(body, git) in ENTRY_LINES {
        let data = [
            b"[core]\n\trepositoryformatversion = 1\n[extensions]\n",
            body,
        ]
        .concat();
        let file = ConfigFile::parse(&data, Path::new(".git/config")).unwrap();
        let entry = file.get(b"extensions.objectformat").unwrap();
        assert_eq!(entry.line(), git, "{:?}", String::from_utf8_lossy(body));
    }
    // The first entries of `.git/config` as `git init` writes it, one per
    // line after the header.
    let file = ConfigFile::parse(b"[core]\n\tbare = false\n\tfilemode\n", Path::new("f")).unwrap();
    let lines: Vec<_> = file.entries().iter().map(crate::Entry::line).collect();
    assert_eq!(lines, [2, 3]);
}

#[test]
fn each_origin_is_named_as_git_names_it() {
    let bad = |origin| {
        Parser::new(b"[a]\n\tn = x\n!\n", origin, READ_LIMIT)
            .find_map(Result::err)
            .unwrap()
            .to_string()
    };
    // `git config --blob <id> --list` of that file: `error: bad config line
    // 3 in blob <id>`.
    assert_eq!(
        bad(Origin::Blob(
            b"8441d6d8f9829c54470562e1ef8331dfa77f3cbd".to_vec()
        )),
        "bad config line 3 in blob 8441d6d8f9829c54470562e1ef8331dfa77f3cbd"
    );
    // `git config --file - --list` with it on stdin: `fatal: bad config
    // line 3 in standard input`.
    assert_eq!(bad(Origin::Stdin), "bad config line 3 in standard input");
    // git has no way to make these reachable from a command; the wording
    // is config.c's `bad config line %d in submodule-blob %s`, `... in
    // command line %s` and `... in %s`.
    assert_eq!(
        bad(Origin::SubmoduleBlob(b"HEAD:.gitmodules".to_vec())),
        "bad config line 3 in submodule-blob HEAD:.gitmodules"
    );
    assert_eq!(
        bad(Origin::CommandLine(Some(b"x".to_vec()))),
        "bad config line 3 in command line x"
    );
    assert_eq!(bad(Origin::Other(b"y".to_vec())), "bad config line 3 in y");
}

/// What a read with `limit` makes of `data`: as [`walk`].
fn capped(data: &[u8], limit: usize) -> (Vec<u8>, Option<usize>) {
    walk(Parser::new(data, Origin::File("f".into()), limit))
}

/// git stops reading a source at its `READ_LIMIT`th character
/// (`get_next_char` in config.c, which counts a CRLF once): every later
/// character, newlines included, reads as a NUL. These are what that rule
/// gives with the limit lowered; git itself cannot be run on the 2 GiB a
/// real test would need, so they are read off config.c, not pinned.
#[test]
fn reading_stops_at_the_limit() {
    // A value is cut short at the limit and the rest is read as part of it.
    let data = b"[a]\nk = abcdef\nl = 2\n";
    assert_eq!(capped(data, 10), (b"a.k\nab\0".to_vec(), None));
    assert_eq!(capped(data, 8), (b"a.k\n\0".to_vec(), None));
    assert_eq!(
        capped(data, data.len()),
        (b"a.k\nabcdef\0a.l\n2\0".to_vec(), None)
    );
    // A line starting past the limit starts with a NUL, a bad line.
    let data = b"[a]\nk = 1\n[b]\nl = 2\n";
    assert_eq!(capped(data, 10), (b"a.k\n1\0".to_vec(), Some(3)));
    // A CRLF is one character.
    assert_eq!(capped(b"[a]\r\nk=12\r\n", 7), (b"a.k\n1\0".to_vec(), None));
    // A comment runs to the end of the input.
    assert_eq!(capped(b"# c\n[a]\nk = 1\n", 3), (Vec::new(), None));
    // A header cut short is bad on its own line, not the next as at the
    // end of the input.
    assert_eq!(capped(b"[abc]\n", 2), (Vec::new(), Some(1)));
    // An open quote never closes.
    assert_eq!(capped(b"[a]\nk = \"xyz\"\n", 10), (Vec::new(), Some(2)));
    // A backslash before the limit escapes a NUL, which is no escape.
    assert_eq!(capped(b"[a]\nk = \\n\n", 9), (Vec::new(), Some(2)));
    assert_eq!(READ_LIMIT, 2_147_483_647);
}
