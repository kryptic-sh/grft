use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use super::{
    EntryMode,
    Tree,
    TreeError,
    quote_path_c_style,
};
use crate::{
    ObjectType,
    hash_object,
};

fn id(format: ObjectFormat, hex: &str) -> ObjectId {
    ObjectId::from_hex(format, hex.as_bytes()).unwrap()
}

fn raw_entry(mode: &[u8], name: &[u8], oid: ObjectId) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(mode);
    out.push(b' ');
    out.extend_from_slice(name);
    out.push(0);
    out.extend_from_slice(oid.as_bytes());
    out
}

#[test]
fn empty_tree_parses_and_formats_empty_in_both_formats() {
    for (format, expected_hex) in [
        (
            ObjectFormat::Sha1,
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        ),
        (
            ObjectFormat::Sha256,
            "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
        ),
    ] {
        let tree = Tree::parse(format, b"").unwrap();
        assert!(tree.entries().is_empty());
        let mut out = Vec::new();
        tree.format_pretty(true, &mut out).unwrap();
        assert!(out.is_empty());
        assert_eq!(
            hash_object(format, ObjectType::Tree, b""),
            Ok(id(format, expected_hex))
        );
    }
}

#[test]
fn entry_modes_map_to_expected_object_types_and_octal_display() {
    assert_eq!(EntryMode::REGULAR.raw(), 0o100_644);
    assert_eq!(EntryMode::EXECUTABLE.raw(), 0o100_755);
    assert_eq!(EntryMode::SYMLINK.raw(), 0o120_000);
    assert_eq!(EntryMode::TREE.raw(), 0o040_000);
    assert_eq!(EntryMode::GITLINK.raw(), 0o160_000);

    assert_eq!(EntryMode::REGULAR.object_type(), ObjectType::Blob);
    assert_eq!(EntryMode::EXECUTABLE.object_type(), ObjectType::Blob);
    assert_eq!(EntryMode::SYMLINK.object_type(), ObjectType::Blob);
    assert_eq!(EntryMode::TREE.object_type(), ObjectType::Tree);
    assert_eq!(EntryMode::GITLINK.object_type(), ObjectType::Commit);

    // Non-canonical historical modes keep the same S_IFMT object type as git.
    assert_eq!(
        EntryMode::from_raw(0o040_755).object_type(),
        ObjectType::Tree
    );
    assert_eq!(
        EntryMode::from_raw(0o160_755).object_type(),
        ObjectType::Commit
    );
    assert_eq!(
        EntryMode::from_raw(0o100_664).object_type(),
        ObjectType::Blob
    );
    assert_eq!(
        EntryMode::from_raw(0o120_644).object_type(),
        ObjectType::Blob
    );

    assert_eq!(EntryMode::TREE.to_string(), "040000");
    assert_eq!(EntryMode::REGULAR.to_string(), "100644");
    assert_eq!(EntryMode::from_raw(0o100_644), EntryMode::REGULAR);
}

#[test]
fn tree_with_all_modes_matches_git_cat_file_in_sha1_and_sha256() {
    struct Case {
        format: ObjectFormat,
        blob: &'static str,
        exec: &'static str,
        link: &'static str,
        empty_tree: &'static str,
        tree_oid: &'static str,
        pretty_quoted: &'static [u8],
        pretty_unquoted: &'static [u8],
    }

    let cases = [
        Case {
            format: ObjectFormat::Sha1,
            blob: "ce013625030ba8dba906f756967f9e9ca394464a",
            exec: "1a2485251c33a70432394c93fb89330ef214bfc9",
            link: "dab8c79946b1756dcd7db770a986ad40d00c07f4",
            empty_tree: "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
            tree_oid: "de293712e22bc5439c1236c91ca866f654ae4b31",
            pretty_quoted: concat!(
                "100644 blob ce013625030ba8dba906f756967f9e9ca394464a\t\"a\\tb\"\n",
                "100644 blob ce013625030ba8dba906f756967f9e9ca394464a\t\"caf\\303\\251\"\n",
                "120000 blob dab8c79946b1756dcd7db770a986ad40d00c07f4\tlink\n",
                "100755 blob 1a2485251c33a70432394c93fb89330ef214bfc9\trun.sh\n",
                "040000 tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\tsub\n",
                "160000 commit ce013625030ba8dba906f756967f9e9ca394464a\tsubmod\n",
            )
            .as_bytes(),
            pretty_unquoted: b"100644 blob ce013625030ba8dba906f756967f9e9ca394464a\t\"a\\tb\"\n\
100644 blob ce013625030ba8dba906f756967f9e9ca394464a\tcaf\xc3\xa9\n\
120000 blob dab8c79946b1756dcd7db770a986ad40d00c07f4\tlink\n\
100755 blob 1a2485251c33a70432394c93fb89330ef214bfc9\trun.sh\n\
040000 tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\tsub\n\
160000 commit ce013625030ba8dba906f756967f9e9ca394464a\tsubmod\n",
        },
        Case {
            format: ObjectFormat::Sha256,
            blob: "2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4",
            exec: "1249034e3cf9007362d695b09b1fbdb4c578903bf10b665749b94743f8177ce1",
            link: "cdbe707cf4a43cc63dab84a4500e3285013f6261950987ffbfef2e023efaf645",
            empty_tree: "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
            tree_oid: "b3dc00e3cf0090a2e4611f5e4aa3170df939caec1ffc03d60b15805b54b888b0",
            pretty_quoted: concat!(
                "100644 blob 2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4\t\"a\\tb\"\n",
                "100644 blob 2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4\t\"caf\\303\\251\"\n",
                "120000 blob cdbe707cf4a43cc63dab84a4500e3285013f6261950987ffbfef2e023efaf645\tlink\n",
                "100755 blob 1249034e3cf9007362d695b09b1fbdb4c578903bf10b665749b94743f8177ce1\trun.sh\n",
                "040000 tree 6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321\tsub\n",
                "160000 commit 2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4\tsubmod\n",
            )
            .as_bytes(),
            pretty_unquoted: b"100644 blob 2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4\t\"a\\tb\"\n\
100644 blob 2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4\tcaf\xc3\xa9\n\
120000 blob cdbe707cf4a43cc63dab84a4500e3285013f6261950987ffbfef2e023efaf645\tlink\n\
100755 blob 1249034e3cf9007362d695b09b1fbdb4c578903bf10b665749b94743f8177ce1\trun.sh\n\
040000 tree 6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321\tsub\n\
160000 commit 2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4\tsubmod\n",
        },
    ];

    for c in cases {
        let mut raw = Vec::new();
        raw.extend(raw_entry(b"100644", b"a\tb", id(c.format, c.blob)));
        raw.extend(raw_entry(b"100644", b"caf\xc3\xa9", id(c.format, c.blob)));
        raw.extend(raw_entry(b"120000", b"link", id(c.format, c.link)));
        raw.extend(raw_entry(b"100755", b"run.sh", id(c.format, c.exec)));
        raw.extend(raw_entry(b"40000", b"sub", id(c.format, c.empty_tree)));
        raw.extend(raw_entry(b"160000", b"submod", id(c.format, c.blob)));

        assert_eq!(
            hash_object(c.format, ObjectType::Tree, &raw),
            Ok(id(c.format, c.tree_oid))
        );

        let tree = Tree::parse(c.format, &raw).unwrap();
        assert_eq!(tree.entries().len(), 6);
        assert_eq!(tree.entries()[0].mode, EntryMode::REGULAR);
        assert_eq!(tree.entries()[2].mode, EntryMode::SYMLINK);
        assert_eq!(tree.entries()[3].mode, EntryMode::EXECUTABLE);
        assert_eq!(tree.entries()[4].mode, EntryMode::TREE);
        assert_eq!(tree.entries()[5].mode, EntryMode::GITLINK);

        let mut quoted = Vec::new();
        tree.format_pretty(true, &mut quoted).unwrap();
        assert_eq!(quoted, c.pretty_quoted);

        let mut unquoted = Vec::new();
        tree.format_pretty(false, &mut unquoted).unwrap();
        assert_eq!(unquoted, c.pretty_unquoted);
    }
}

#[test]
fn c_style_quoting_matches_git_for_special_and_control_bytes() {
    let cases: &[(&[u8], bool, &[u8])] = &[
        (b"plain.txt", true, b"plain.txt"),
        (b"a b'c", true, b"a b'c"),
        (b"a\"b\\c", true, br#""a\"b\\c""#),
        (b"\x07\x08\t\n\x0b\x0c\r", true, br#""\a\b\t\n\v\f\r""#),
        (b"a\x01\x1f\x7fb", true, br#""a\001\037\177b""#),
        (b"raw\xff\x80", true, br#""raw\377\200""#),
        (b"raw\xff\x80", false, b"raw\xff\x80"),
        (b"\x00", true, br#""\000""#),
    ];

    for &(input, quote_non_ascii, expected) in cases {
        let mut out = Vec::new();
        quote_path_c_style(input, quote_non_ascii, &mut out).unwrap();
        assert_eq!(out, expected, "input={input:?} quote={quote_non_ascii}");
    }
}

#[test]
fn malformed_trees_are_refused_with_specific_errors() {
    assert_eq!(
        Tree::parse(ObjectFormat::Sha1, b"100644"),
        Err(TreeError::MissingModeSpace)
    );
    assert_eq!(
        Tree::parse(ObjectFormat::Sha1, b" name\0"),
        Err(TreeError::InvalidMode)
    );
    assert_eq!(
        Tree::parse(ObjectFormat::Sha1, b"100844 name\0"),
        Err(TreeError::InvalidMode)
    );
    assert_eq!(
        Tree::parse(ObjectFormat::Sha1, b"777777777777 name\0"),
        Err(TreeError::InvalidMode)
    );
    assert_eq!(
        Tree::parse(ObjectFormat::Sha1, b"100644 no_nul"),
        Err(TreeError::MissingNameTerminator)
    );
    assert_eq!(
        Tree::parse(ObjectFormat::Sha1, b"100644 \0"),
        Err(TreeError::EmptyName)
    );
    assert_eq!(
        Tree::parse(ObjectFormat::Sha1, b"100644 a\0short"),
        Err(TreeError::TruncatedOid {
            expected: 20,
            actual: 5
        })
    );
    let sha1_len_data = raw_entry(
        b"100644",
        b"a",
        id(
            ObjectFormat::Sha1,
            "ce013625030ba8dba906f756967f9e9ca394464a",
        ),
    );
    assert_eq!(
        Tree::parse(ObjectFormat::Sha256, &sha1_len_data),
        Err(TreeError::TruncatedOid {
            expected: 32,
            actual: 20
        })
    );
}
