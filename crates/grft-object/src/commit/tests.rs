use grft_hash::{
    ObjectFormat,
    ObjectId,
    ObjectIdError,
};

use super::{
    Commit,
    CommitError,
};
use crate::{
    IdentError,
    ObjectType,
    hash_object,
};

fn id(format: ObjectFormat, hex: &str) -> ObjectId {
    ObjectId::from_hex(format, hex.as_bytes()).unwrap()
}

#[test]
fn root_and_merge_commits_match_git_in_sha1_and_sha256() {
    struct Case {
        format: ObjectFormat,
        tree: &'static str,
        root_oid: &'static str,
        merge_oid: &'static str,
    }

    let cases = [
        Case {
            format: ObjectFormat::Sha1,
            tree: "de293712e22bc5439c1236c91ca866f654ae4b31",
            root_oid: "e162fc081c03f6f18a3b0fd9915006b89ff6c9e4",
            merge_oid: "19d16da72adb8fa48bb128a38f2c7853213de0ad",
        },
        Case {
            format: ObjectFormat::Sha256,
            tree: "b3dc00e3cf0090a2e4611f5e4aa3170df939caec1ffc03d60b15805b54b888b0",
            root_oid: "063408a143e9b30750b469f4b323126bb64d8dff5d051d5e9c52d3657b239445",
            merge_oid: "90aeb56fc2cb78ddc0f95a7027eceb3d80e32f5c99512b0218c9e40960a4cf7f",
        },
    ];

    for c in cases {
        let root_raw = format!(
            "tree {}\n\
             author A U Thor <author@example.com> 1700000000 +0000\n\
             committer C O Mitter <committer@example.com> 1700000100 -0500\n\
             \n\
             Initial commit\n",
            c.tree
        );
        assert_eq!(
            hash_object(c.format, ObjectType::Commit, root_raw.as_bytes()),
            Ok(id(c.format, c.root_oid))
        );
        let root = Commit::parse(c.format, root_raw.as_bytes()).unwrap();
        assert_eq!(root.tree, id(c.format, c.tree));
        assert!(root.parents.is_empty());
        assert_eq!(root.author.name, b"A U Thor");
        assert_eq!(root.committer.tz_offset, b"-0500");
        assert_eq!(root.encoding, None);
        assert!(root.extra_headers.is_empty());
        assert_eq!(root.message, b"Initial commit\n");

        let merge_raw = format!(
            "tree {}\n\
             parent {}\n\
             parent {}\n\
             author A U Thor <author@example.com> 1700000200 +0200\n\
             committer C O Mitter <committer@example.com> 1700000200 +0200\n\
             encoding ISO-8859-1\n\
             gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQIzBAABCAAdFiEE\n -----END PGP SIGNATURE-----\n\
             \n\
             Merge commit\n\nBody line.\n",
            c.tree, c.root_oid, c.root_oid
        );
        assert_eq!(
            hash_object(c.format, ObjectType::Commit, merge_raw.as_bytes()),
            Ok(id(c.format, c.merge_oid))
        );
        let merge = Commit::parse(c.format, merge_raw.as_bytes()).unwrap();
        assert_eq!(
            merge.parents,
            vec![id(c.format, c.root_oid), id(c.format, c.root_oid)]
        );
        assert_eq!(merge.encoding, Some(b"ISO-8859-1".as_slice()));
        assert_eq!(
            merge.extra_headers,
            vec![(
                b"gpgsig".as_slice(),
                b"-----BEGIN PGP SIGNATURE-----\n\niQIzBAABCAAdFiEE\n-----END PGP SIGNATURE-----"
                    .to_vec()
            )]
        );
        assert_eq!(merge.message, b"Merge commit\n\nBody line.\n");
    }
}

#[test]
fn commit_without_blank_line_has_empty_message() {
    let raw = b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
        author A <a@b> 0 +0000\n\
        committer A <a@b> 0 +0000";
    let commit = Commit::parse(ObjectFormat::Sha1, raw).unwrap();
    assert_eq!(commit.message, b"");

    let with_nl = b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
        author A <a@b> 0 +0000\n\
        committer A <a@b> 0 +0000\n";
    let commit_nl = Commit::parse(ObjectFormat::Sha1, with_nl).unwrap();
    assert_eq!(commit_nl.message, b"");
}

#[test]
fn malformed_commits_are_refused() {
    assert_eq!(
        Commit::parse(ObjectFormat::Sha1, b" cont\n"),
        Err(CommitError::OrphanContinuation)
    );
    assert_eq!(
        Commit::parse(ObjectFormat::Sha1, b"badheader\n"),
        Err(CommitError::MissingHeaderSeparator)
    );
    assert_eq!(
        Commit::parse(ObjectFormat::Sha1, b""),
        Err(CommitError::MissingTree)
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\nm"
        ),
        Err(CommitError::MissingAuthor)
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\nauthor A <a@b> 0 +0000\n\nm"
        ),
        Err(CommitError::MissingCommitter)
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"author A <a@b> 0 +0000\n\
              tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              committer A <a@b> 0 +0000\n\nm"
        ),
        Err(CommitError::UnexpectedHeaderOrder(b"author".to_vec()))
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              author A <a@b> 0 +0000\n\
              parent 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              committer A <a@b> 0 +0000\n"
        ),
        Err(CommitError::UnexpectedHeaderOrder(b"parent".to_vec()))
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              committer A <a@b> 0 +0000\n\
              author A <a@b> 0 +0000\n"
        ),
        Err(CommitError::UnexpectedHeaderOrder(b"committer".to_vec()))
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              author A <a@b> 0 +0000\n\
              encoding UTF-8\n\
              committer A <a@b> 0 +0000\n"
        ),
        Err(CommitError::UnexpectedHeaderOrder(b"encoding".to_vec()))
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              author A <a@b> 0 +0000\n\
              committer A <a@b> 0 +0000\n\
              parent 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n"
        ),
        Err(CommitError::UnexpectedHeaderOrder(b"parent".to_vec()))
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              author A <a@b> 0 +0000\ncommitter A <a@b> 0 +0000\n"
        ),
        Err(CommitError::DuplicateHeader { header: "tree" })
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              author A <a@b> 0 +0000\ncommitter A <a@b> 0 +0000\n\
              encoding UTF-8\nencoding UTF-8\n"
        ),
        Err(CommitError::DuplicateHeader { header: "encoding" })
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n extra\n\
              author A <a@b> 0 +0000\ncommitter A <a@b> 0 +0000\n"
        ),
        Err(CommitError::UnexpectedContinuation { header: "tree" })
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree short\nauthor A <a@b> 0 +0000\ncommitter A <a@b> 0 +0000\n"
        ),
        Err(CommitError::InvalidOid {
            header: "tree",
            source: ObjectIdError::HexLength {
                format: ObjectFormat::Sha1,
                len: 5
            }
        })
    );
    assert_eq!(
        Commit::parse(
            ObjectFormat::Sha1,
            b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
              author bad\ncommitter A <a@b> 0 +0000\n"
        ),
        Err(CommitError::InvalidIdentity {
            header: "author",
            source: IdentError::MissingEmailStart
        })
    );
}
