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

struct NameRevFixture {
    _dir: tempfile::TempDir,
    odb: Odb,
    refs: RefStore,
    format: ObjectFormat,
    empty_tree: ObjectId,
}

impl NameRevFixture {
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
fn name_rev_handles_tags_branches_merges_and_filters() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let f = NameRevFixture::new(format);
        let c1 = f.commit(&[], 1000, "c1");
        f.annotated_tag("v1", c1, 1100);
        let s1 = f.commit(&[c1], 1500, "s1");
        let c2 = f.commit(&[c1], 2000, "c2");
        let m = f.commit(&[c2, s1], 3000, "m");
        f.write_ref("refs/heads/main", m);

        let names = build_name_map(&f.odb, &f.refs, &NameRevOptions::default()).unwrap();
        assert_eq!(names.get(&m).unwrap(), b"main");
        assert_eq!(names.get(&c2).unwrap(), b"main~1");
        assert_eq!(names.get(&s1).unwrap(), b"main^2");
        assert_eq!(names.get(&c1).unwrap(), b"tags/v1^0");

        let only_main = build_name_map(
            &f.odb,
            &f.refs,
            &NameRevOptions {
                exclude_patterns: vec![b"tags/*".to_vec()],
                ..NameRevOptions::default()
            },
        )
        .unwrap();
        assert_eq!(only_main.get(&c1).unwrap(), b"main~2");

        let tags_stripped = build_name_map(
            &f.odb,
            &f.refs,
            &NameRevOptions {
                tags_only: true,
                strip_tags_prefix: true,
                ..NameRevOptions::default()
            },
        )
        .unwrap();
        assert_eq!(tags_stripped.get(&c1).unwrap(), b"v1^0");
        assert!(!tags_stripped.contains_key(&m));
    }
}
