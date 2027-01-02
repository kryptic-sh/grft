use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use grft_hash::{
    ObjectFormat,
    ObjectId,
    ObjectIdError,
    ShortId,
};
use grft_object::{
    ObjectType,
    hash_object,
};
use grft_odb::Odb;
use grft_refs::RefStore;

use crate::{
    PeelKind,
    RangeEntry,
    RangeSpec,
    ReflogSelector,
    RevBase,
    RevSpec,
    RevSuffix,
    RevisionError,
    SearchPattern,
    independent_commits,
    is_ancestor,
    merge_bases,
    merge_bases_many,
    parse_range_spec,
    parse_rev_spec,
    resolve_range,
    resolve_single,
    resolve_single_with_cwd,
};

struct TestRepo {
    _dir: tempfile::TempDir,
    odb: Odb,
    refs: RefStore,
    format: ObjectFormat,
}

impl TestRepo {
    fn new(format: ObjectFormat) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        let objects_dir = git_dir.join("objects");
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::create_dir_all(git_dir.join("refs/tags")).unwrap();
        fs::create_dir_all(git_dir.join("logs/refs/heads")).unwrap();
        fs::create_dir_all(&objects_dir).unwrap();
        let odb = Odb::open(&objects_dir, format);
        let refs = RefStore::open(&git_dir, &git_dir, format);
        Self {
            _dir: dir,
            odb,
            refs,
            format,
        }
    }

    fn git_dir(&self) -> &Path {
        self.refs.git_dir()
    }

    fn write_object(&self, kind: ObjectType, data: &[u8]) -> ObjectId {
        let oid = hash_object(self.format, kind, data).unwrap();
        let path = self.odb.loose_path(&oid);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(kind.as_bytes());
        raw.push(b' ');
        raw.extend_from_slice(data.len().to_string().as_bytes());
        raw.push(0);
        raw.extend_from_slice(data);
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw).unwrap();
        fs::write(path, enc.finish().unwrap()).unwrap();
        oid
    }

    fn write_blob(&self, data: &[u8]) -> ObjectId {
        self.write_object(ObjectType::Blob, data)
    }

    fn write_tree(&self, entries: &[(&str, &str, ObjectId)]) -> ObjectId {
        let mut buf = Vec::new();
        for (mode, name, oid) in entries {
            buf.extend_from_slice(mode.as_bytes());
            buf.push(b' ');
            buf.extend_from_slice(name.as_bytes());
            buf.push(0);
            buf.extend_from_slice(oid.as_bytes());
        }
        self.write_object(ObjectType::Tree, &buf)
    }

    fn write_commit(
        &self,
        tree: ObjectId,
        parents: &[ObjectId],
        timestamp: i64,
        message: &str,
    ) -> ObjectId {
        let mut buf = format!("tree {tree}\n");
        for parent in parents {
            let _ = writeln!(buf, "parent {parent}");
        }
        let _ = write!(
            buf,
            "author Test <test@example.com> {timestamp} +0000\n\
             committer Test <test@example.com> {timestamp} +0000\n\n{message}"
        );
        self.write_object(ObjectType::Commit, buf.as_bytes())
    }

    fn write_tag(&self, target: ObjectId, kind: ObjectType, name: &str, message: &str) -> ObjectId {
        let buf = format!(
            "object {target}\n\
             type {kind}\n\
             tag {name}\n\
             tagger Test <test@example.com> 1700000000 +0000\n\n{message}"
        );
        self.write_object(ObjectType::Tag, buf.as_bytes())
    }

    fn write_ref(&self, name: &str, oid: ObjectId) {
        let path = self.git_dir().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("{oid}\n")).unwrap();
    }

    fn write_symref(&self, name: &str, target: &str) {
        let path = self.git_dir().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("ref: {target}\n")).unwrap();
    }

    fn append_reflog(&self, name: &str, old_oid: ObjectId, new_oid: ObjectId, ts: i64, msg: &str) {
        let path = self.git_dir().join("logs").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let line = format!("{old_oid} {new_oid} Test <test@example.com> {ts} +0000\t{msg}\n");
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(line.as_bytes()).unwrap();
    }
}

#[test]
fn spec_parser_handles_all_single_and_range_forms() {
    assert_eq!(
        parse_rev_spec(b"@").unwrap(),
        RevSpec::Chain {
            base: RevBase::At,
            suffixes: vec![],
        }
    );
    assert_eq!(
        parse_rev_spec(b"@@{0}").unwrap(),
        RevSpec::Chain {
            base: RevBase::At,
            suffixes: vec![RevSuffix::Reflog(ReflogSelector::Index(0))],
        }
    );
    assert_eq!(
        parse_rev_spec(b"HEAD~2^2^{commit}:sub/file.rs").unwrap(),
        RevSpec::Chain {
            base: RevBase::Name(b"HEAD".to_vec()),
            suffixes: vec![
                RevSuffix::Ancestor(Some(2)),
                RevSuffix::Parent(Some(2)),
                RevSuffix::Peel(PeelKind::Commit),
                RevSuffix::Path(b"sub/file.rs".to_vec()),
            ],
        }
    );
    assert_eq!(
        parse_rev_spec(b"@{0}").unwrap(),
        RevSpec::Chain {
            base: RevBase::Empty,
            suffixes: vec![RevSuffix::Reflog(ReflogSelector::Index(0))],
        }
    );
    assert_eq!(
        parse_rev_spec(b"@{U}").unwrap(),
        RevSpec::Chain {
            base: RevBase::Empty,
            suffixes: vec![RevSuffix::Reflog(ReflogSelector::Upstream)],
        }
    );
    assert_eq!(
        parse_rev_spec(b"main@{PUSH}").unwrap(),
        RevSpec::Chain {
            base: RevBase::Name(b"main".to_vec()),
            suffixes: vec![RevSuffix::Reflog(ReflogSelector::Push)],
        }
    );
    assert_eq!(
        parse_rev_spec(b"@{-2}").unwrap(),
        RevSpec::Chain {
            base: RevBase::Empty,
            suffixes: vec![RevSuffix::Reflog(ReflogSelector::PrevBranch(2))],
        }
    );
    assert_eq!(
        parse_rev_spec(b":/!-wip").unwrap(),
        RevSpec::SearchAllRefs(SearchPattern {
            text: b"wip".to_vec(),
            negated: true,
        })
    );
    assert_eq!(
        parse_rev_spec(b":/!!boom").unwrap(),
        RevSpec::SearchAllRefs(SearchPattern {
            text: b"!boom".to_vec(),
            negated: false,
        })
    );
    assert_eq!(
        parse_rev_spec(b":/-flag").unwrap(),
        RevSpec::SearchAllRefs(SearchPattern {
            text: b"-flag".to_vec(),
            negated: false,
        })
    );
    assert_eq!(
        parse_rev_spec(b":2:conflict.txt").unwrap(),
        RevSpec::IndexPath {
            stage: Some(2),
            path: b"conflict.txt".to_vec(),
        }
    );
    assert_eq!(
        parse_rev_spec(b":a:b").unwrap(),
        RevSpec::IndexPath {
            stage: None,
            path: b"a:b".to_vec(),
        }
    );
    assert_eq!(
        parse_rev_spec(b":9:foo").unwrap(),
        RevSpec::IndexPath {
            stage: None,
            path: b"9:foo".to_vec(),
        }
    );

    assert_eq!(
        parse_range_spec(b"a..b").unwrap(),
        RangeSpec::TwoDot {
            left: Some(parse_rev_spec(b"a").unwrap()),
            right: Some(parse_rev_spec(b"b").unwrap()),
        }
    );
    assert_eq!(
        parse_range_spec(b"..").unwrap(),
        RangeSpec::TwoDot {
            left: None,
            right: None,
        }
    );
    assert_eq!(
        parse_range_spec(b"a...").unwrap(),
        RangeSpec::ThreeDot {
            left: Some(parse_rev_spec(b"a").unwrap()),
            right: None,
        }
    );
    assert_eq!(
        parse_range_spec(b"^main").unwrap(),
        RangeSpec::Exclude(parse_rev_spec(b"main").unwrap())
    );
    assert_eq!(
        parse_range_spec(b"HEAD^2^@").unwrap(),
        RangeSpec::AllParents(parse_rev_spec(b"HEAD^2").unwrap())
    );
    assert_eq!(
        parse_range_spec(b"HEAD^!").unwrap(),
        RangeSpec::ExcludeParents(parse_rev_spec(b"HEAD").unwrap())
    );
    assert_eq!(
        parse_range_spec(b"HEAD^-").unwrap(),
        RangeSpec::ExcludeNthParent {
            rev: parse_rev_spec(b"HEAD").unwrap(),
            parent: 1,
        }
    );
    assert_eq!(
        parse_range_spec(b"HEAD^-3").unwrap(),
        RangeSpec::ExcludeNthParent {
            rev: parse_rev_spec(b"HEAD").unwrap(),
            parent: 3,
        }
    );
    assert!(matches!(
        parse_range_spec(b"HEAD^{/a..b}").unwrap(),
        RangeSpec::Single(_)
    ));
    assert!(matches!(
        parse_range_spec(b"HEAD:a..b").unwrap(),
        RangeSpec::Single(_)
    ));
}

#[test]
fn spec_parser_rejects_malformed_inputs() {
    for bad in [
        &b""[..],
        b"HEAD^{commit",
        b"HEAD@{",
        b"HEAD@{}",
        b"HEAD^{bogus}",
        b"HEAD~999999999999999999999999999999",
        b"HEAD^999999999999999999999999999999",
        b"HEAD~1foo",
        b"HEAD^foo",
        b"main@{-1}",
        b"@{-0}",
        b":/",
        b":/!",
        b":/!x",
        b"HEAD^{/!x}",
        b":",
        b":0:",
        b"HEAD^@",
        b"HEAD^!",
        b"HEAD^-",
    ] {
        assert!(parse_rev_spec(bad).is_err(), "expected err for {bad:?}");
    }

    for bad_range in [
        &b""[..],
        b"^",
        b"HEAD^@^2",
        b"HEAD^-0",
        b"a..b..c",
        b"^a..b",
    ] {
        assert!(
            parse_range_spec(bad_range).is_err(),
            "expected range err for {bad_range:?}"
        );
    }
}

#[test]
fn resolves_refs_oids_ancestry_peeling_paths_reflogs_search_and_ranges_in_both_formats() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let repo = TestRepo::new(format);

        let readme_blob = repo.write_blob(b"hello\n");
        let deep_blob = repo.write_blob(b"nested\n");
        let sub_tree = repo.write_tree(&[("100644", "file.txt", deep_blob)]);
        let root_tree = repo.write_tree(&[
            ("040000", "sub", sub_tree),
            ("100644", "README", readme_blob),
        ]);

        let c1 = repo.write_commit(root_tree, &[], 100, "initial\n");
        let c2 = repo.write_commit(root_tree, &[c1], 200, "feat: add !bang\n");
        let c3 = repo.write_commit(root_tree, &[c1], 250, "side work\n");
        let c4 = repo.write_commit(root_tree, &[c2, c3], 300, "merge side\n");

        let tag_c2 = repo.write_tag(c2, ObjectType::Commit, "v1.0", "release 1.0\n");
        let tag_nested = repo.write_tag(tag_c2, ObjectType::Tag, "v1.0-alias", "nested\n");
        let tag_blob = repo.write_tag(readme_blob, ObjectType::Blob, "blob-tag", "blob\n");

        repo.write_ref("refs/heads/main", c4);
        repo.write_ref("refs/heads/side", c3);
        repo.write_ref("refs/tags/v1.0", tag_c2);
        repo.write_ref("refs/tags/v1.0-alias", tag_nested);
        repo.write_ref("refs/tags/blob-tag", tag_blob);
        repo.write_ref("refs/tags/dup", c2);
        repo.write_ref("refs/heads/dup", c3);
        repo.write_symref("HEAD", "refs/heads/main");

        let null = format.null_id();
        repo.append_reflog("HEAD", null, c1, 100, "commit (initial): initial");
        repo.append_reflog("HEAD", c1, c2, 200, "checkout: moving from side to main");
        repo.append_reflog("HEAD", c2, c4, 300, "merge side: Fast-forward");
        repo.append_reflog("refs/heads/main", null, c2, 200, "commit: feat");
        repo.append_reflog("refs/heads/main", c2, c4, 300, "merge: side");
        repo.append_reflog("refs/heads/side", null, c3, 250, "commit: side work");

        let head = resolve_single(&repo.odb, &repo.refs, b"HEAD").unwrap();
        assert_eq!(head.oid, c4);
        assert_eq!(head.refname.as_deref(), Some(b"refs/heads/main".as_slice()));
        assert!(!head.ref_ambiguous);
        assert_eq!(resolve_single(&repo.odb, &repo.refs, b"@").unwrap().oid, c4);

        let dup = resolve_single(&repo.odb, &repo.refs, b"dup").unwrap();
        assert_eq!(dup.oid, c2);
        assert_eq!(dup.refname.as_deref(), Some(b"refs/tags/dup".as_slice()));
        assert!(dup.ref_ambiguous);

        let c4_hex = c4.to_string();
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, c4_hex.as_bytes())
                .unwrap()
                .oid,
            c4
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, &c4_hex.as_bytes()[..7])
                .unwrap()
                .oid,
            c4
        );
        let desc = format!("v1.0-2-g{}", &c4_hex[..7]);
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, desc.as_bytes())
                .unwrap()
                .oid,
            c4
        );

        if format == ObjectFormat::Sha1 {
            let mut padded = c4_hex.clone();
            padded.push_str(&"0".repeat(24));
            assert_eq!(
                resolve_single(&repo.odb, &repo.refs, padded.as_bytes())
                    .unwrap()
                    .oid,
                c4
            );
            let mut bad_pad = c4_hex.clone();
            bad_pad.push('1');
            assert!(resolve_single(&repo.odb, &repo.refs, bad_pad.as_bytes()).is_err());
        } else {
            let too_long = format!("{c4_hex}0");
            assert!(resolve_single(&repo.odb, &repo.refs, too_long.as_bytes()).is_err());
        }

        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD~0")
                .unwrap()
                .oid,
            c4
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD~").unwrap().oid,
            c2
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD~2")
                .unwrap()
                .oid,
            c1
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD^").unwrap().oid,
            c2
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD^2")
                .unwrap()
                .oid,
            c3
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"v1.0^0")
                .unwrap()
                .oid,
            c2
        );

        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"v1.0-alias^{}")
                .unwrap()
                .oid,
            c2
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"v1.0-alias^{commit}")
                .unwrap()
                .oid,
            c2
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"v1.0-alias^{tree}")
                .unwrap()
                .oid,
            root_tree
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"v1.0-alias^{tag}")
                .unwrap()
                .oid,
            tag_nested
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"blob-tag^{blob}")
                .unwrap()
                .oid,
            readme_blob
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"v1.0^{object}")
                .unwrap()
                .oid,
            tag_c2
        );

        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD:").unwrap().oid,
            root_tree
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD:README")
                .unwrap()
                .oid,
            readme_blob
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD:sub/")
                .unwrap()
                .oid,
            sub_tree
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD:sub/file.txt")
                .unwrap()
                .oid,
            deep_blob
        );
        assert_eq!(
            resolve_single_with_cwd(&repo.odb, &repo.refs, Some(b"sub"), b"HEAD:./file.txt")
                .unwrap()
                .oid,
            deep_blob
        );
        assert_eq!(
            resolve_single_with_cwd(&repo.odb, &repo.refs, Some(b"sub"), b"HEAD:../README")
                .unwrap()
                .oid,
            readme_blob
        );
        assert!(matches!(
            resolve_single_with_cwd(&repo.odb, &repo.refs, Some(b"sub"), b"HEAD:../../README"),
            Err(RevisionError::PathOutsideWorktree(_))
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD:README/"),
            Err(RevisionError::PathNotATree(_))
        ));

        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD@{0}")
                .unwrap()
                .oid,
            c4
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD@{1}")
                .unwrap()
                .oid,
            c2
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"@@{0}").unwrap().oid,
            c4
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"@{0}").unwrap().oid,
            c4
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"@{1}").unwrap().oid,
            c2
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"@{-1}").unwrap().oid,
            c3
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"@{-1}@{0}")
                .unwrap()
                .oid,
            c3
        );
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"@{-2}"),
            Err(RevisionError::NotFound(_))
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"main@{99}"),
            Err(RevisionError::ReflogOutOfRange { index: 99, .. })
        ));
        let max_reflog = format!("HEAD@{{{}}}", usize::MAX);
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, max_reflog.as_bytes()),
            Err(RevisionError::ReflogOutOfRange { index, .. }) if index == usize::MAX
        ));
        for chained_reflog in [&b"@{0}@{1}"[..], b"HEAD@{0}@{1}", b"@{0}^@{1}"] {
            assert!(
                matches!(
                    resolve_single(&repo.odb, &repo.refs, chained_reflog),
                    Err(RevisionError::InvalidSyntax { .. })
                ),
                "expected InvalidSyntax for {chained_reflog:?}"
            );
        }

        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b":/side work")
                .unwrap()
                .oid,
            c3
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b":/!!bang")
                .unwrap()
                .oid,
            c2
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD^{/!-merge}")
                .unwrap()
                .oid,
            c3
        );
        assert_eq!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD^{/}")
                .unwrap()
                .oid,
            c4
        );
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b":/does-not-exist"),
            Err(RevisionError::NoMatchingCommit(_))
        ));

        assert_eq!(merge_bases(&repo.odb, c2, c3).unwrap(), vec![c1]);
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"v1.0..HEAD").unwrap(),
            vec![
                RangeEntry {
                    oid: c4,
                    excluded: false,
                    original_spec: b"v1.0..HEAD".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: tag_c2,
                    excluded: true,
                    original_spec: b"v1.0..HEAD".to_vec(),
                    name: b"v1.0".to_vec(),
                    symmetric_left: false,
                },
            ]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"v1.0...side").unwrap(),
            vec![
                RangeEntry {
                    oid: c3,
                    excluded: false,
                    original_spec: b"v1.0...side".to_vec(),
                    name: b"side".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: tag_c2,
                    excluded: false,
                    original_spec: b"v1.0...side".to_vec(),
                    name: b"v1.0".to_vec(),
                    symmetric_left: true,
                },
                RangeEntry {
                    oid: c1,
                    excluded: true,
                    original_spec: b"v1.0...side".to_vec(),
                    name: c1.to_string().into_bytes(),
                    symmetric_left: false,
                },
            ]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"^v1.0").unwrap(),
            vec![RangeEntry {
                oid: tag_c2,
                excluded: true,
                original_spec: b"^v1.0".to_vec(),
                name: b"v1.0".to_vec(),
                symmetric_left: false,
            }]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"v1.0^!").unwrap(),
            vec![
                RangeEntry {
                    oid: tag_c2,
                    excluded: false,
                    original_spec: b"v1.0^!".to_vec(),
                    name: b"v1.0".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: c1,
                    excluded: true,
                    original_spec: b"v1.0^!".to_vec(),
                    name: b"v1.0".to_vec(),
                    symmetric_left: false,
                },
            ]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"v1.0^-").unwrap(),
            vec![
                RangeEntry {
                    oid: tag_c2,
                    excluded: false,
                    original_spec: b"v1.0^-".to_vec(),
                    name: b"v1.0".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: c1,
                    excluded: true,
                    original_spec: b"v1.0^-".to_vec(),
                    name: b"v1.0".to_vec(),
                    symmetric_left: false,
                },
            ]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"HEAD^@").unwrap(),
            vec![
                RangeEntry {
                    oid: c2,
                    excluded: false,
                    original_spec: b"HEAD^@".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: c3,
                    excluded: false,
                    original_spec: b"HEAD^@".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
            ]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"HEAD^!").unwrap(),
            vec![
                RangeEntry {
                    oid: c4,
                    excluded: false,
                    original_spec: b"HEAD^!".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: c2,
                    excluded: true,
                    original_spec: b"HEAD^!".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: c3,
                    excluded: true,
                    original_spec: b"HEAD^!".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
            ]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"HEAD^-").unwrap(),
            vec![
                RangeEntry {
                    oid: c4,
                    excluded: false,
                    original_spec: b"HEAD^-".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: c2,
                    excluded: true,
                    original_spec: b"HEAD^-".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
            ]
        );
        assert_eq!(
            resolve_range(&repo.odb, &repo.refs, b"HEAD^-2").unwrap(),
            vec![
                RangeEntry {
                    oid: c4,
                    excluded: false,
                    original_spec: b"HEAD^-2".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
                RangeEntry {
                    oid: c3,
                    excluded: true,
                    original_spec: b"HEAD^-2".to_vec(),
                    name: b"HEAD".to_vec(),
                    symmetric_left: false,
                },
            ]
        );

        let rest = format.hex_len() - 6;
        let oid_a =
            ObjectId::from_hex(format, format!("deadfa{}", "0".repeat(rest)).as_bytes()).unwrap();
        let oid_b =
            ObjectId::from_hex(format, format!("deadfb{}", "0".repeat(rest)).as_bytes()).unwrap();
        for oid in [oid_a, oid_b] {
            let p = repo.odb.loose_path(&oid);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"placeholder").unwrap();
        }
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"deadf"),
            Err(RevisionError::AmbiguousObjectId { candidates, .. }) if candidates == vec![oid_a, oid_b]
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD~10"),
            Err(RevisionError::MissingParent { parent: 1, .. })
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD^3"),
            Err(RevisionError::MissingParent { parent: 3, .. })
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"blob-tag^{commit}"),
            Err(RevisionError::InvalidObjectType {
                expected: "commit",
                actual: ObjectType::Blob,
                ..
            })
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"HEAD^{tag}"),
            Err(RevisionError::InvalidObjectType {
                expected: "tag",
                actual: ObjectType::Commit,
                ..
            })
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b"@{u}"),
            Err(RevisionError::Unsupported { .. })
        ));
        assert!(matches!(
            resolve_single(&repo.odb, &repo.refs, b":0:README"),
            Err(RevisionError::Unsupported { .. })
        ));

        assert!(matches!(
            ShortId::from_hex(format, b"abc"),
            Err(ObjectIdError::HexLength { .. })
        ));
    }
}

#[test]
fn crisscross_merge_bases_and_tag_depth_limit() {
    let repo = TestRepo::new(ObjectFormat::Sha1);
    let tree = repo.write_tree(&[]);

    let root = repo.write_commit(tree, &[], 50, "root\n");
    let x = repo.write_commit(tree, &[root], 100, "x\n");
    let y = repo.write_commit(tree, &[root], 200, "y\n");
    let a = repo.write_commit(tree, &[x, y], 300, "a\n");
    let b = repo.write_commit(tree, &[y, x], 400, "b\n");
    assert_eq!(merge_bases(&repo.odb, a, b).unwrap(), vec![y, x]);

    let unrelated = repo.write_commit(tree, &[], 500, "unrelated\n");
    assert!(merge_bases(&repo.odb, a, unrelated).unwrap().is_empty());

    // Build a chain of 65 nested tags to verify tag-depth limit protection.
    let mut target = root;
    let mut kind = ObjectType::Commit;
    for i in 0..65 {
        target = repo.write_tag(target, kind, &format!("t{i}"), "nested\n");
        kind = ObjectType::Tag;
    }
    repo.write_ref("refs/tags/deep", target);
    assert!(matches!(
        resolve_single(&repo.odb, &repo.refs, b"deep^{}"),
        Err(RevisionError::TagLoop { max_depth: 64, .. })
    ));

    assert!(is_ancestor(&repo.odb, root, a).unwrap());
    assert!(!is_ancestor(&repo.odb, a, root).unwrap());
    assert!(!is_ancestor(&repo.odb, a, unrelated).unwrap());

    assert_eq!(
        merge_bases_many(&repo.odb, &[a, b, root], false).unwrap(),
        vec![y, x]
    );
    assert_eq!(
        merge_bases_many(&repo.odb, &[a, b, root], true).unwrap(),
        vec![root]
    );
    assert_eq!(
        independent_commits(&repo.odb, &[root, a, x, unrelated, a]).unwrap(),
        vec![a, unrelated]
    );
}
