use std::fmt::Write as _;
use std::fs;
use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use grft_hash::{
    ObjectFormat,
    ObjectId,
};
use grft_object::{
    ObjectType,
    hash_object,
};
use grft_odb::Odb;
use grft_refs::RefStore;

use super::*;

struct DescribeFixture {
    _dir: tempfile::TempDir,
    odb: Odb,
    refs: RefStore,
    format: ObjectFormat,
    empty_tree: ObjectId,
}

impl DescribeFixture {
    fn new(format: ObjectFormat) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        let objects_dir = git_dir.join("objects");
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::create_dir_all(git_dir.join("refs/tags")).unwrap();
        fs::create_dir_all(&objects_dir).unwrap();
        let odb = Odb::open(&objects_dir, format);
        let refs = RefStore::open(&git_dir, &git_dir, format);
        let mut f = Self {
            _dir: dir,
            odb,
            refs,
            format,
            empty_tree: ObjectId::null(format),
        };
        f.empty_tree = f.write_object(ObjectType::Tree, &[]);
        f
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

    fn commit(&self, parents: &[ObjectId], ts: i64, msg: &str) -> ObjectId {
        let mut buf = format!("tree {}\n", self.empty_tree);
        for p in parents {
            let _ = writeln!(buf, "parent {p}");
        }
        let _ = write!(
            buf,
            "author Test <test@example.com> {ts} +0000\n\
             committer Test <test@example.com> {ts} +0000\n\n{msg}"
        );
        self.write_object(ObjectType::Commit, buf.as_bytes())
    }

    fn write_ref(&self, name: &str, oid: ObjectId) {
        let path = self.refs.git_dir().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("{oid}\n")).unwrap();
    }

    fn annotated_tag(&self, name: &str, target: ObjectId, ts: i64) -> ObjectId {
        let raw = format!(
            "object {target}\ntype commit\ntag {name}\ntagger Test <test@example.com> {ts} +0000\n\n{name}\n"
        );
        let tag_oid = self.write_object(ObjectType::Tag, raw.as_bytes());
        self.write_ref(&format!("refs/tags/{name}"), tag_oid);
        tag_oid
    }
}

#[test]
fn describe_matches_annotated_lightweight_all_long_and_patterns() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let f = DescribeFixture::new(format);
        let c1 = f.commit(&[], 1000, "c1");
        f.annotated_tag("v1.0", c1, 1100);
        let c2 = f.commit(&[c1], 2000, "c2");
        f.write_ref("refs/tags/light-2", c2);
        let c3 = f.commit(&[c2], 3000, "c3");
        f.write_ref("refs/heads/main", c3);

        let exact = describe_commit(&f.odb, &f.refs, c1, &DescribeOptions::default()).unwrap();
        assert_eq!(exact.formatted, b"v1.0");

        let long = describe_commit(
            &f.odb,
            &f.refs,
            c1,
            &DescribeOptions {
                long: true,
                ..DescribeOptions::default()
            },
        )
        .unwrap();
        assert!(long.formatted.starts_with(b"v1.0-0-g"));

        let desc_c3 = describe_commit(&f.odb, &f.refs, c3, &DescribeOptions::default()).unwrap();
        assert_eq!(desc_c3.depth, 2);
        assert!(desc_c3.formatted.starts_with(b"v1.0-2-g"));

        let tags_c3 = describe_commit(
            &f.odb,
            &f.refs,
            c3,
            &DescribeOptions {
                mode: DescribeMode::AllTags,
                ..DescribeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(tags_c3.depth, 1);
        assert!(tags_c3.formatted.starts_with(b"light-2-1-g"));

        let all_c3 = describe_commit(
            &f.odb,
            &f.refs,
            c3,
            &DescribeOptions {
                mode: DescribeMode::AllRefs,
                ..DescribeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(all_c3.formatted, b"heads/main");

        let err = describe_commit(
            &f.odb,
            &f.refs,
            c3,
            &DescribeOptions {
                match_patterns: vec![b"nope*".to_vec()],
                ..DescribeOptions::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, RevisionError::NoNamesFound));

        let always = describe_commit(
            &f.odb,
            &f.refs,
            c3,
            &DescribeOptions {
                match_patterns: vec![b"nope*".to_vec()],
                always: true,
                ..DescribeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(always.name, None);
        assert_eq!(always.formatted.len(), 7);
    }
}
