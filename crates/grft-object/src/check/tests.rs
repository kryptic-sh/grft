//! What git 2.56.1 said for each object piped to
//! `git hash-object -t <type> --stdin`.

use grft_hash::ObjectFormat::Sha1;

use super::{
    CheckError,
    check_attributes,
    check_object,
    check_submodule,
};
use crate::ObjectType;

const ID: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// The `error:` lines for `data`, without the `object fails fsck: ` before
/// most.
fn said(kind: ObjectType, data: &[u8]) -> Vec<String> {
    match check_object(Sha1, kind, data, &|name| !name.contains(&b' ')) {
        Ok(checked) => names(&checked.said),
        Err(CheckError::Malformed(lines)) => names(&lines),
    }
}

/// The name of each line's check.
fn names(lines: &[Vec<u8>]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let line = String::from_utf8_lossy(line);
            let short = line.strip_prefix("object fails fsck: ").unwrap_or(&line);
            short.split(':').next().unwrap_or_default().to_owned()
        })
        .collect()
}

fn entry(mode: &str, name: &[u8]) -> Vec<u8> {
    [mode.as_bytes(), b" ", name, b"\0", &[0x11; 20]].concat()
}

#[test]
fn trees() {
    let file = |name: &[u8]| entry("100644", name);
    let dir = |name: &[u8]| entry("40000", name);
    let cases: &[(Vec<u8>, &[&str])] = &[
        (Vec::new(), &[]),
        (file(b"a"), &[]),
        (entry("040000", b"a"), &["zeroPaddedFilemode"]),
        (entry("100664", b"a"), &["badFilemode"]),
        (entry("0", b"a"), &["zeroPaddedFilemode", "badFilemode"]),
        // The mode is its low 16 bits.
        (entry("300644", b"a"), &[]),
        (
            entry("100648", b"a"),
            &["malformed mode in tree entry", "badTree"],
        ),
        (b"junk".to_vec(), &["too-short tree object", "badTree"]),
        (file(b""), &["empty filename in tree entry", "badTree"]),
        (file(b".git"), &["hasDotgit"]),
        (file(b"x\\GIT~1 ."), &["hasDotgit"]),
        (file(b".g\xe2\x80\x8cit"), &["hasDotgit"]),
        (file(b".gitx"), &[]),
        // Behind a `\` only the rules of NTFS hold.
        (entry("120000", b"x\\.git\xe2\x80\x8cmodules"), &[]),
        (
            entry("120000", b".gitmodules:\\.gitmodules"),
            &["gitmodulesSymlink", "gitmodulesSymlink"],
        ),
        (
            entry("120000", b".gitattributes:\\.gitmodules"),
            &["gitattributesSymlink", "gitmodulesSymlink"],
        ),
        (
            [dir(b"a"), file(b"a/b")].concat(),
            &["fullPathname", "treeNotSorted"],
        ),
        // Looking `b` up forgets `a`.
        (
            [
                file(b"a"),
                file(b"a.x"),
                file(b"b.x"),
                dir(b"b"),
                file(b"a.y"),
                dir(b"a"),
            ]
            .concat(),
            &["treeNotSorted"],
        ),
        (file(b".git\x80"), &["hasDotgit"]),
        (file(b".git\xef\xbf\xbfz"), &["hasDotgit"]),
        (file(b".git\xc2\x80"), &[]),
        (file(b".gi\xfft"), &[]),
        (
            [dir(b"a"), file(b"a/")].concat(),
            &["fullPathname", "treeNotSorted"],
        ),
        (file(b".git/"), &["fullPathname", "hasDotgit"]),
        (file(b"x/.git"), &["fullPathname"]),
        (
            entry("120000", b".gitignore/"),
            &["gitignoreSymlink", "fullPathname"],
        ),
        (entry("120000", b".gitignore /"), &["fullPathname"]),
        (file(b"a/b"), &["fullPathname"]),
        (file(&[b'x'; 4096]), &[]),
        (file(&[b'x'; 4097]), &["largePathname"]),
        (entry("120000", b".gitignore"), &["gitignoreSymlink"]),
        (entry("120000", b"x\\.gitignore"), &[]),
        (
            entry("120000", b"g~123456"),
            &[
                "gitmodulesSymlink",
                "gitattributesSymlink",
                "gitignoreSymlink",
            ],
        ),
        ([file(b"b"), file(b"a")].concat(), &["treeNotSorted"]),
        ([file(b"a.c"), dir(b"a")].concat(), &[]),
        ([dir(b"a"), file(b"a.c")].concat(), &["treeNotSorted"]),
        (
            [file(b"a"), file(b"a.c"), dir(b"a")].concat(),
            &["duplicateEntries"],
        ),
        (
            [file(b"a"), file(b"ab"), dir(b"a")].concat(),
            &["treeNotSorted"],
        ),
        (
            [
                file(b"a"),
                file(b"a.x"),
                file(b"ab.x"),
                file(b"a.y"),
                dir(b"a"),
            ]
            .concat(),
            &["duplicateEntries", "treeNotSorted"],
        ),
        // The order of the last two entries before bad bytes is not looked
        // at.
        (
            [file(b"b"), file(b"a"), file(b"")].concat(),
            &["empty filename in tree entry", "badTree"],
        ),
    ];
    for (data, expected) in cases {
        assert_eq!(
            said(ObjectType::Tree, data),
            *expected,
            "{}",
            String::from_utf8_lossy(data)
        );
    }
}

#[test]
fn commits() {
    let base = format!("tree {ID}\n");
    let who = "A <a@x> 1 +0000";
    let ok = format!("{base}author {who}\ncommitter {who}\n\nm\n");
    assert_eq!(
        said(ObjectType::Commit, ok.as_bytes()),
        Vec::<String>::new()
    );
    let with_author = |line: &str| format!("{base}author {line}\ncommitter {who}\n\n").into_bytes();
    for (line, expected) in [
        ("<a@x> 1 +0000", "missingNameBeforeEmail"),
        ("A> <a@x> 1 +0000", "badName"),
        ("A 1 +0000", "missingEmail"),
        ("A<a@x> 1 +0000", "missingSpaceBeforeEmail"),
        ("A <a<x> 1 +0000", "badEmail"),
        ("A <a@x>1 +0000", "missingSpaceBeforeDate"),
        ("A <a@x> +1 +0000", "badDate"),
        ("A <a@x> 01 +0000", "zeroPaddedDate"),
        ("A <a@x> 9223372036854775808 +0000", "badDateOverflow"),
        ("A <a@x> 1 +000", "badTimezone"),
    ] {
        assert_eq!(
            said(ObjectType::Commit, &with_author(line)),
            [expected],
            "{line}"
        );
    }
    for (data, expected) in [
        (String::new(), "unterminatedHeader"),
        ("junk\n".into(), "missingTree"),
        ("tree abc\n".into(), "badTreeSha1"),
        (base.clone(), "missingAuthor"),
        (
            format!("{base}author {who}\nauthor {who}\n"),
            "multipleAuthors",
        ),
        (format!("{base}author {who}\n"), "missingCommitter"),
        (format!("{ok}\0"), "nulInCommit"),
        (format!("{base}\0"), "nulInHeader"),
    ] {
        assert_eq!(
            said(ObjectType::Commit, data.as_bytes()),
            [expected],
            "{data}"
        );
    }
}

#[test]
fn tags() {
    let head = format!("object {ID}\ntype tree\n");
    let tagger = "tagger T <t@x> 1 +0000\n";
    let ok = format!("{head}tag v1\n{tagger}\n\0");
    assert_eq!(said(ObjectType::Tag, ok.as_bytes()), Vec::<String>::new());
    for (data, expected) in [
        ("junk\n".into(), "missingObject"),
        ("object x\n".into(), "badObjectSha1"),
        (format!("object {ID}\n"), "missingTypeEntry"),
        (format!("object {ID}\ntype blobs\n"), "badType"),
        (head.clone(), "missingTagEntry"),
        (format!("{head}tag a b\n"), "badTagName"),
        (format!("{head}tag v1\n\n"), "missingTaggerEntry"),
        (format!("{head}tag v1\ntagger T\n"), "missingEmail"),
    ] {
        assert_eq!(said(ObjectType::Tag, data.as_bytes()), [expected], "{data}");
    }
    // With a header after the tagger line, git says what is wrong and takes
    // the tag; one signature header does not count.
    for (after, taken) in [
        ("", false),
        ("\n", false),
        ("x y\n", true),
        ("gpgsig x\n y\n", false),
        ("gpgsig x\n y\nz\n", true),
        ("gpgsig x\ngpgsig y\n", true),
    ] {
        let data = format!("{head}tag v1\ntagger T\n{after}");
        let got = check_object(Sha1, ObjectType::Tag, data.as_bytes(), &|_| true);
        assert_eq!(
            got.is_ok_and(|checked| checked.said.len() == 1),
            taken,
            "{after:?}"
        );
    }
}

#[test]
fn entries_whose_blobs_are_to_be_checked() {
    let data = [
        entry("100644", b".gitattributes"),
        entry("100644", b".gitmodules"),
    ]
    .concat();
    let checked = check_object(Sha1, ObjectType::Tree, &data, &|_| true).unwrap();
    let oid = grft_hash::ObjectId::from_bytes(Sha1, &[0x11; 20]).unwrap();
    assert_eq!(checked.modules, [oid]);
    assert_eq!(checked.attributes, [oid]);
    assert!(checked.said.is_empty());
}

#[test]
fn attribute_lines() {
    let long = |len| vec![b'x'; len];
    assert_eq!(check_attributes(&long(2047)), None);
    assert!(check_attributes(&long(2048)).is_some());
    assert_eq!(check_attributes(&[&b"a\0"[..], &long(3000)].concat()), None);
}

#[test]
fn submodule_variables() {
    let ids = |variable: &str, value: &str| {
        check_submodule(variable.as_bytes(), Some(value.as_bytes())).map(|said| {
            said.iter()
                .map(|line| {
                    let line = String::from_utf8_lossy(line);
                    line.split(": ").nth(1).unwrap_or_default().to_owned()
                })
                .collect::<Vec<_>>()
        })
    };
    let said = |expected: &[&str]| -> Option<Vec<String>> {
        Some(expected.iter().map(|&s| s.to_owned()).collect())
    };
    for (variable, value, expected) in [
        ("submodule.a.url", "https://example.com/a.git", said(&[])),
        ("submodule.a.url", "git@host:a", said(&[])),
        ("submodule.a.url", "../../a", said(&[])),
        ("submodule.a.url", "-x", said(&["gitmodulesUrl"])),
        ("submodule.a.url", "https://example.com/%0a", None),
        ("submodule.a.url", "https://:1", None),
        ("submodule.a.path", "-x", said(&["gitmodulesPath"])),
        ("submodule.a.update", "!x", said(&["gitmodulesUpdate"])),
        ("submodule.a/...url", "u", said(&["gitmodulesName"])),
        ("submodule..url", "u", said(&["gitmodulesName"])),
        ("submodule.url", "-x", said(&[])),
        ("core.url", "-x", said(&[])),
    ] {
        assert_eq!(ids(variable, value), expected, "{variable}={value}");
    }
}

/// Each part after a `\\` of this name was once read to the end of it.
#[test]
fn a_long_name_of_many_parts_is_checked_at_once() {
    let name = "\\\u{e9}".repeat(1_000_000);
    let data = entry("100644", name.as_bytes());
    assert_eq!(said(ObjectType::Tree, &data), ["largePathname"]);
}
