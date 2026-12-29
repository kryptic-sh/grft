//! Patterns against git 2.56.1: every text of `TEXTS` against every
//! pattern of `MATCHES`, which lists the texts git matched. Each answer is
//! whether `includeIf "hasconfig:remote.*.url:<pattern>"` took effect
//! with a remote whose URL is the text (`git config --get` of a key from
//! the included file), the condition matching the pattern as written.

use super::*;
const TEXTS: &[&[u8]] = &[
    br#"abc"#,
    br#"ac"#,
    br#"a/c"#,
    br#"a/b/c"#,
    br#"a//c"#,
    br#"x"#,
    br#"*"#,
    br#"a"#,
    br#"a\"#,
    br#"b"#,
    br#"abbc"#,
    br#"a/"#,
    br#"/"#,
    br#"a/b"#,
    br#"bc"#,
    br#"Ac"#,
    br#"-x"#,
    br#"zx"#,
    br#"]x"#,
    br#"1"#,
    br#"Bx"#,
    br#"dx"#,
    br#"ex"#,
    br#"a\b"#,
    br#"a/b/x/c"#,
    br#"x/y"#,
    br#"x/a/y"#,
    br#"x/a/b/y"#,
    br#"\]x"#,
    br#"\x"#,
    br#"cx"#,
    br#"Ax"#,
    br#"ax"#,
];
const MATCHES: &[(&[u8], &[&[u8]])] = &[
    (
        br#"*"#,
        &[
            br#"abc"#, br#"ac"#, br#"x"#, br#"*"#, br#"a"#, br#"a\"#, br#"b"#, br#"abbc"#,
            br#"bc"#, br#"Ac"#, br#"-x"#, br#"zx"#, br#"]x"#, br#"1"#, br#"Bx"#, br#"dx"#,
            br#"ex"#, br#"a\b"#, br#"\]x"#, br#"\x"#, br#"cx"#, br#"Ax"#, br#"ax"#,
        ],
    ),
    (
        br#"**"#,
        &[
            br#"abc"#,
            br#"ac"#,
            br#"a/c"#,
            br#"a/b/c"#,
            br#"a//c"#,
            br#"x"#,
            br#"*"#,
            br#"a"#,
            br#"a\"#,
            br#"b"#,
            br#"abbc"#,
            br#"a/"#,
            br#"/"#,
            br#"a/b"#,
            br#"bc"#,
            br#"Ac"#,
            br#"-x"#,
            br#"zx"#,
            br#"]x"#,
            br#"1"#,
            br#"Bx"#,
            br#"dx"#,
            br#"ex"#,
            br#"a\b"#,
            br#"a/b/x/c"#,
            br#"x/y"#,
            br#"x/a/y"#,
            br#"x/a/b/y"#,
            br#"\]x"#,
            br#"\x"#,
            br#"cx"#,
            br#"Ax"#,
            br#"ax"#,
        ],
    ),
    (
        br#"a*"#,
        &[
            br#"abc"#, br#"ac"#, br#"a"#, br#"a\"#, br#"abbc"#, br#"a\b"#, br#"ax"#,
        ],
    ),
    (br#"*b"#, &[br#"b"#, br#"a\b"#]),
    (br#"a?c"#, &[br#"abc"#]),
    (br#"a/*"#, &[br#"a/c"#, br#"a/"#, br#"a/b"#]),
    (
        br#"a/**"#,
        &[
            br#"a/c"#,
            br#"a/b/c"#,
            br#"a//c"#,
            br#"a/"#,
            br#"a/b"#,
            br#"a/b/x/c"#,
        ],
    ),
    (
        br#"**/c"#,
        &[br#"a/c"#, br#"a/b/c"#, br#"a//c"#, br#"a/b/x/c"#],
    ),
    (
        br#"a/**/c"#,
        &[br#"a/c"#, br#"a/b/c"#, br#"a//c"#, br#"a/b/x/c"#],
    ),
    (br#"a**c"#, &[br#"abc"#, br#"ac"#, br#"abbc"#]),
    (
        br#"a***"#,
        &[
            br#"abc"#, br#"ac"#, br#"a"#, br#"a\"#, br#"abbc"#, br#"a\b"#, br#"ax"#,
        ],
    ),
    (
        br#"**c"#,
        &[br#"abc"#, br#"ac"#, br#"abbc"#, br#"bc"#, br#"Ac"#],
    ),
    (br#"a/b**"#, &[br#"a/b"#]),
    (br#"[ab]c"#, &[br#"ac"#, br#"bc"#]),
    (br#"[!a]c"#, &[br#"bc"#, br#"Ac"#]),
    (br#"[^a]c"#, &[br#"bc"#, br#"Ac"#]),
    (br#"[]]x"#, &[br#"]x"#]),
    (br#"[a-c]x"#, &[br#"cx"#, br#"ax"#]),
    (br#"[c-a]x"#, &[br#"cx"#]),
    (br#"[a\-z]x"#, &[br#"-x"#, br#"zx"#, br#"ax"#]),
    (br#"[-a]x"#, &[br#"-x"#, br#"ax"#]),
    (br#"[a-]x"#, &[br#"-x"#, br#"ax"#]),
    (
        br#"[[:alpha:]]x"#,
        &[
            br#"zx"#, br#"Bx"#, br#"dx"#, br#"ex"#, br#"cx"#, br#"Ax"#, br#"ax"#,
        ],
    ),
    (br#"[[:digit:]]"#, &[br#"1"#]),
    (br#"[[:bogus:]]"#, &[]),
    (br#"[a"#, &[]),
    (br#"\*"#, &[br#"*"#]),
    (br#"a\"#, &[]),
    (br#"\a"#, &[br#"a"#]),
    (br#"a/[b]/c"#, &[br#"a/b/c"#]),
    (br#"[/]"#, &[]),
    (br#"a[/]b"#, &[]),
    (br#"?"#, &[br#"x"#, br#"*"#, br#"a"#, br#"b"#, br#"1"#]),
    (br#"a/?"#, &[br#"a/c"#, br#"a/b"#]),
    (br#"**/"#, &[br#"a/"#, br#"/"#]),
    (br#"/**"#, &[br#"/"#]),
    (br#"a/**/"#, &[br#"a/"#]),
    (br#"x/**/**/y"#, &[br#"x/y"#, br#"x/a/y"#, br#"x/a/b/y"#]),
    (
        br#"**/**"#,
        &[
            br#"abc"#,
            br#"ac"#,
            br#"a/c"#,
            br#"a/b/c"#,
            br#"a//c"#,
            br#"x"#,
            br#"*"#,
            br#"a"#,
            br#"a\"#,
            br#"b"#,
            br#"abbc"#,
            br#"a/"#,
            br#"/"#,
            br#"a/b"#,
            br#"bc"#,
            br#"Ac"#,
            br#"-x"#,
            br#"zx"#,
            br#"]x"#,
            br#"1"#,
            br#"Bx"#,
            br#"dx"#,
            br#"ex"#,
            br#"a\b"#,
            br#"a/b/x/c"#,
            br#"x/y"#,
            br#"x/a/y"#,
            br#"x/a/b/y"#,
            br#"\]x"#,
            br#"\x"#,
            br#"cx"#,
            br#"Ax"#,
            br#"ax"#,
        ],
    ),
    (br#"***/x"#, &[br#"x"#]),
    (br#"a/**b"#, &[br#"a/b"#]),
    (br#"a\/b"#, &[br#"a/b"#]),
    (br#"[\]]x"#, &[br#"]x"#]),
    (
        br#"[!]]x"#,
        &[
            br#"-x"#, br#"zx"#, br#"Bx"#, br#"dx"#, br#"ex"#, br#"\x"#, br#"cx"#, br#"Ax"#,
            br#"ax"#,
        ],
    ),
    (br#"[a-c-e]x"#, &[br#"-x"#, br#"ex"#, br#"cx"#, br#"ax"#]),
    (br#"[[:upper:][:digit:]]"#, &[br#"1"#]),
];

#[test]
fn patterns_match_as_git_matches_them() {
    let mut wrong = Vec::new();
    for &(pattern, matched) in MATCHES {
        for &text in TEXTS {
            let git = matched.contains(&text);
            if wildmatch(pattern, text, Flags::default()) != git {
                wrong.push(format!(
                    "{} against {}: git {git}",
                    String::from_utf8_lossy(pattern),
                    String::from_utf8_lossy(text)
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Folding, as `includeIf "gitdir/i:<dir>/<pattern>"` took a repository
/// at `<dir>/Ab/x`.
#[test]
fn folding_as_git_folds() {
    let i = Flags {
        casefold: true,
        ..Flags::default()
    };
    for (pattern, git) in [
        (&b"ab/x"[..], true),
        (b"[a-b]b/x", true),
        (b"[A-B]B/x", true),
        (b"[[:lower:]]b/x", true),
        (b"[[:upper:]]B/x", true),
        (b"[!a]b/x", false),
        (b"[!A]b/x", true),
        (b"[A]b/x", false),
        (b"[a]b/x", true),
        (b"[AB]b/x", false),
        (b"[B-Z]b/x", false),
        (b"[A-Z]b/x", true),
        (b"?B/x", true),
    ] {
        assert_eq!(
            wildmatch(pattern, b"Ab/x", i),
            git,
            "{}",
            String::from_utf8_lossy(pattern)
        );
    }
    assert!(!wildmatch(b"ab/x", b"Ab/x", Flags::default()));
}

/// Sets with `[:` that is no class, and `**` before an escaped `/`:
/// `includeIf "hasconfig:remote.*.url:<pattern>"` against a remote whose
/// URL is the text, as above.
#[test]
fn sets_and_escapes_as_git_reads_them() {
    let cases: &[(&[u8], &[u8], bool)] = &[
        (br#"a[[:b]"#, br#"ab"#, true),
        (br#"a[[:b]"#, br#"a["#, true),
        (br#"a[[:b]"#, br#"a:"#, true),
        (br#"a[[:b]x:]"#, br#"ab"#, false),
        (br#"a[[:b]x:]"#, br#"abx:]"#, true),
        (br#"[[:alpha:]"#, br#"a"#, false),
        (br#"[[:alpha:]"#, br#"["#, false),
        (br#"[[:]"#, br#"["#, true),
        (br#"[[:]"#, br#":"#, true),
        (br#"[[:]]"#, br#"["#, false),
        (br#"[a[:x]"#, br#"x"#, true),
        (br#"[a[:x]"#, br#":"#, true),
        (br#"[[:x]]"#, br#"x"#, false),
        (br#"x/**\/y"#, br#"x/a/b/y"#, true),
        (br#"x/**\/y"#, br#"x/y"#, false),
        (br#"**\/y"#, br#"a/b/y"#, true),
        (br#"**\/y"#, br#"y"#, false),
        (br#"x\/**"#, br#"x/a/b"#, true),
        (br#"x/\**/y"#, br#"x/a/b/y"#, false),
        (br#"x/*\*/y"#, br#"x/ab/y"#, false),
        (br#"[[:bogus:]]"#, br#"x"#, false),
        (br#"[[:bogus:]x]"#, br#"x"#, false),
        (br#"[[:bogus:]]"#, br#"b]"#, false),
        (br#"[[:bogus:]]"#, br#":]"#, false),
        (br#"[[:bogus:]]"#, br#"]"#, false),
    ];
    for &(pattern, text, git) in cases {
        assert_eq!(
            wildmatch(pattern, text, Flags::default()),
            git,
            "{} against {}",
            String::from_utf8_lossy(pattern),
            String::from_utf8_lossy(text)
        );
    }
}

/// Folding, an escaped character is not folded, the text is: `gitdir/i`
/// with `<dir>/\rb/x/` takes a repository at `<dir>/Rb/x`, `\Rb` does
/// not.
#[test]
fn an_escaped_character_is_not_folded() {
    let i = Flags {
        casefold: true,
        ..Flags::default()
    };
    assert!(wildmatch(br"\rb/x", b"Rb/x", i));
    assert!(!wildmatch(br"\Rb/x", b"Rb/x", i));
    assert!(!wildmatch(br"\Rb/\X", b"Rb/x", i));
    assert!(wildmatch(br"[\r]b/x", b"Rb/x", i));
    assert!(wildmatch(br"\Rb/x", b"Rb/x", Flags::default()));
}

#[test]
fn non_pathname_wildmatch_matches_slashes() {
    let flags = Flags {
        pathname: false,
        ..Flags::default()
    };
    assert!(wildmatch(b"rel*", b"rel/v1.0", flags));
    assert!(wildmatch(b"a?c", b"a/c", flags));
    assert!(wildmatch(b"a[/]c", b"a/c", flags));
    assert!(!wildmatch(b"**/foo", b"foo", flags));
    assert!(wildmatch(b"**/foo", b"a/b/foo", flags));
    assert!(!wildmatch(b"rel*", b"rel/v1.0", Flags::default()));
}
