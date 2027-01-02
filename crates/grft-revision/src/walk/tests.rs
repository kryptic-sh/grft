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
use grft_odb::{
    Odb,
    OdbError,
};

use super::*;

struct WalkFixture {
    _dir: tempfile::TempDir,
    odb: Odb,
    format: ObjectFormat,
    empty_tree: ObjectId,
}

impl WalkFixture {
    fn new(format: ObjectFormat) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let objects_dir = dir.path().join("objects");
        fs::create_dir_all(&objects_dir).unwrap();
        let odb = Odb::open(&objects_dir, format);
        let mut fixture = Self {
            _dir: dir,
            odb,
            format,
            empty_tree: ObjectId::null(format),
        };
        fixture.empty_tree = fixture.write_object(ObjectType::Tree, &[]);
        fixture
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

    fn commit(
        &self,
        parents: &[ObjectId],
        author_ts: i64,
        committer_ts: i64,
        msg: &str,
    ) -> ObjectId {
        let mut buf = format!("tree {}\n", self.empty_tree);
        for parent in parents {
            let _ = writeln!(buf, "parent {parent}");
        }
        let _ = write!(
            buf,
            "author Test <test@example.com> {author_ts} +0000\n\
             committer Test <test@example.com> {committer_ts} +0000\n\n{msg}"
        );
        self.write_object(ObjectType::Commit, buf.as_bytes())
    }
}

#[test]
fn orderings_topo_date_and_author_date_differ_on_skewed_dag() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let f = WalkFixture::new(format);
        let r = f.commit(&[], 1000, 1000, "r");
        let b1 = f.commit(&[r], 3000, 3000, "b1");
        let b2 = f.commit(&[b1], 8000, 4000, "b2");
        let a1 = f.commit(&[r], 9000, 2000, "a1");
        let a2 = f.commit(&[a1], 2000, 5000, "a2");
        let m = f.commit(&[a2, b2], 6000, 6000, "m");

        let oids = |opts: WalkOptions| -> Vec<ObjectId> {
            walk_commits(&f.odb, &[m], &[], &opts)
                .unwrap()
                .into_iter()
                .map(|c| c.oid)
                .collect()
        };

        assert_eq!(
            oids(WalkOptions {
                order: WalkOrder::Default,
                ..WalkOptions::default()
            }),
            vec![m, a2, b2, b1, a1, r]
        );
        assert_eq!(
            oids(WalkOptions {
                order: WalkOrder::Topo,
                ..WalkOptions::default()
            }),
            vec![m, b2, b1, a2, a1, r]
        );
        assert_eq!(
            oids(WalkOptions {
                order: WalkOrder::Date,
                ..WalkOptions::default()
            }),
            vec![m, a2, b2, b1, a1, r]
        );
        assert_eq!(
            oids(WalkOptions {
                order: WalkOrder::AuthorDate,
                ..WalkOptions::default()
            }),
            vec![m, b2, b1, a2, a1, r]
        );
    }
}

#[test]
fn negative_range_boundary_and_ancestry_path_work_together() {
    let f = WalkFixture::new(ObjectFormat::Sha1);
    let r = f.commit(&[], 1000, 1000, "r");
    let m1 = f.commit(&[r], 2000, 2000, "m1");
    let o1 = f.commit(&[], 2500, 2500, "o1");
    let mo = f.commit(&[m1, o1], 3000, 3000, "mo");
    let m2 = f.commit(&[mo], 4000, 4000, "m2");

    let range_res = walk_commits(
        &f.odb,
        &[m2],
        &[m1],
        &WalkOptions {
            boundary: true,
            ..WalkOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        range_res
            .iter()
            .map(|c| (c.oid, c.boundary))
            .collect::<Vec<_>>(),
        vec![(m2, false), (mo, false), (o1, false), (m1, true)]
    );

    let ancestry_res = walk_commits(
        &f.odb,
        &[m2],
        &[m1],
        &WalkOptions {
            ancestry_path: true,
            boundary: true,
            ..WalkOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        ancestry_res
            .iter()
            .map(|c| (c.oid, c.boundary))
            .collect::<Vec<_>>(),
        vec![(m2, false), (mo, false), (o1, true), (m1, true)]
    );
}

#[test]
fn first_parent_merges_skip_max_count_and_reverse() {
    let f = WalkFixture::new(ObjectFormat::Sha1);
    let c1 = f.commit(&[], 1000, 1000, "c1");
    let c2 = f.commit(&[c1], 2000, 2000, "c2");
    let s1 = f.commit(&[c1], 2500, 2500, "s1");
    let m = f.commit(&[c2, s1], 3000, 3000, "m");
    let c3 = f.commit(&[m], 4000, 4000, "c3");

    let fp: Vec<ObjectId> = walk_commits(
        &f.odb,
        &[c3],
        &[],
        &WalkOptions {
            first_parent: true,
            ..WalkOptions::default()
        },
    )
    .unwrap()
    .into_iter()
    .map(|c| c.oid)
    .collect();
    assert_eq!(fp, vec![c3, m, c2, c1]);

    let merges: Vec<ObjectId> = walk_commits(
        &f.odb,
        &[c3],
        &[],
        &WalkOptions {
            merges_only: true,
            ..WalkOptions::default()
        },
    )
    .unwrap()
    .into_iter()
    .map(|c| c.oid)
    .collect();
    assert_eq!(merges, vec![m]);

    let no_merges: Vec<ObjectId> = walk_commits(
        &f.odb,
        &[c3],
        &[],
        &WalkOptions {
            no_merges: true,
            skip: Some(1),
            max_count: Some(2),
            reverse: true,
            ..WalkOptions::default()
        },
    )
    .unwrap()
    .into_iter()
    .map(|c| c.oid)
    .collect();
    assert_eq!(no_merges, vec![c2, s1]);
}

#[test]
fn boundary_tie_breaking_uses_fifo_across_commits_and_reverse_parent_order() {
    let f = WalkFixture::new(ObjectFormat::Sha1);

    // Equal committer_ts boundary parents across two emitted commits (FIFO).
    let r = f.commit(&[], 1000, 1000, "r");
    let b1 = f.commit(&[r], 2000, 2000, "b1");
    let b2 = f.commit(&[b1], 2000, 2000, "b2");
    let m1 = f.commit(&[b1], 3000, 3000, "m1");
    let m2 = f.commit(&[m1, b2], 4000, 4000, "m2");

    let cross_commit = walk_commits(
        &f.odb,
        &[m2],
        &[b2],
        &WalkOptions {
            boundary: true,
            first_parent: true,
            ..WalkOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        cross_commit
            .iter()
            .map(|c| (c.oid, c.boundary))
            .collect::<Vec<_>>(),
        vec![(m2, false), (m1, false), (b2, true), (b1, true)]
    );

    // Equal committer_ts parents of a single merge commit (reverse parent order).
    let p1 = f.commit(&[], 2000, 2000, "p1");
    let p2 = f.commit(&[], 2000, 2000, "p2");
    let merge = f.commit(&[p1, p2], 3000, 3000, "merge");

    let single_merge = walk_commits(
        &f.odb,
        &[merge],
        &[p1, p2],
        &WalkOptions {
            boundary: true,
            ..WalkOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        single_merge
            .iter()
            .map(|c| (c.oid, c.boundary))
            .collect::<Vec<_>>(),
        vec![(merge, false), (p2, true), (p1, true)]
    );
}

#[test]
fn commit_graph_accelerates_walk_and_merge_base_without_commit_objects() {
    use grft_hash::{
        Hasher,
        ObjectFormat,
    };

    use crate::merge_bases;

    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let dir = tempfile::tempdir().unwrap();
        let objects_dir = dir.path().join("objects");
        fs::create_dir_all(objects_dir.join("info")).unwrap();

        let hash_len = format.raw_len();
        let make_oid = |first: u8| {
            let mut raw = vec![0u8; hash_len];
            raw[0] = first;
            ObjectId::from_bytes(format, &raw).unwrap()
        };
        let c0 = make_oid(0x10);
        let c1 = make_oid(0x20);
        let c2 = make_oid(0x30);
        let tree = make_oid(0xaa);

        // Build a valid commit-graph for c0 <- c1 and c0 <- c2 with NO commit objects on disk.
        let mut fanout = [0u32; 256];
        for b in [0x10usize, 0x20, 0x30] {
            for slot in &mut fanout[b..] {
                *slot += 1;
            }
        }
        let mut oidf = Vec::with_capacity(1024);
        for c in fanout {
            oidf.extend_from_slice(&c.to_be_bytes());
        }
        let mut oidl = Vec::with_capacity(3 * hash_len);
        oidl.extend_from_slice(c0.as_bytes());
        oidl.extend_from_slice(c1.as_bytes());
        oidl.extend_from_slice(c2.as_bytes());

        let mut cdat = Vec::with_capacity(3 * (hash_len + 16));
        let none = 0x7000_0000u32;
        for (p1, p2, generation, ts) in [
            (none, none, 1u32, 1000u32),
            (0u32, none, 2u32, 2000u32),
            (0u32, none, 2u32, 3000u32),
        ] {
            cdat.extend_from_slice(tree.as_bytes());
            cdat.extend_from_slice(&p1.to_be_bytes());
            cdat.extend_from_slice(&p2.to_be_bytes());
            cdat.extend_from_slice(&(generation << 2).to_be_bytes());
            cdat.extend_from_slice(&ts.to_be_bytes());
        }

        let toc_end = 8 + 4 * 12;
        let mut cg = Vec::new();
        cg.extend_from_slice(b"CGPH");
        cg.push(1);
        cg.push(match format {
            ObjectFormat::Sha1 => 1,
            ObjectFormat::Sha256 => 2,
        });
        cg.push(3);
        cg.push(0);

        let mut off = toc_end as u64;
        for (id, body) in [(b"OIDF", &oidf), (b"OIDL", &oidl), (b"CDAT", &cdat)] {
            cg.extend_from_slice(id);
            cg.extend_from_slice(&off.to_be_bytes());
            off += body.len() as u64;
        }
        cg.extend_from_slice(&[0u8; 4]);
        cg.extend_from_slice(&off.to_be_bytes());
        cg.extend_from_slice(&oidf);
        cg.extend_from_slice(&oidl);
        cg.extend_from_slice(&cdat);

        let mut hasher = Hasher::new(format);
        hasher.update(&cg);
        cg.extend_from_slice(hasher.finalize().unwrap().as_bytes());
        fs::write(objects_dir.join("info/commit-graph"), cg).unwrap();

        let odb = Odb::open(&objects_dir, format);
        let walked = walk_commits(&odb, &[c1], &[], &WalkOptions::default()).unwrap();
        assert_eq!(
            walked.iter().map(|c| c.oid).collect::<Vec<_>>(),
            vec![c1, c0]
        );
        assert_eq!(merge_bases(&odb, c1, c2).unwrap(), vec![c0]);
    }
}

/// A first-parent chain from a new root, one commit for each time.
fn chain(f: &WalkFixture, mut parent: Option<ObjectId>, times: &[i64]) -> Vec<ObjectId> {
    times
        .iter()
        .map(|&ts| {
            let parents: Vec<ObjectId> = parent.into_iter().collect();
            let oid = f.commit(&parents, ts, ts, "c");
            parent = Some(oid);
            oid
        })
        .collect()
}

fn walked(f: &WalkFixture, positive: &[ObjectId], negative: &[ObjectId]) -> Vec<ObjectId> {
    walk_commits(&f.odb, positive, negative, &WalkOptions::default())
        .unwrap()
        .into_iter()
        .map(|c| c.oid)
        .collect()
}

#[test]
fn an_early_stop_keeps_only_commits_two_steps_below_a_named_exclusion() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let f = WalkFixture::new(format);
        let c = chain(&f, None, &[5010, 5020, 5030, 5040, 5050, 5060, 5070]);
        let (below, tip) = (c[5], c[6]);
        let h = chain(&f, Some(tip), &[1000, 900, 800]);

        assert_eq!(walked(&f, &[tip], &[below, h[0]]), []);
        assert_eq!(walked(&f, &[tip], &[below, h[1]]), [tip]);
        assert_eq!(walked(&f, &[tip], &[below, h[2]]), [tip]);
        // The commit between is named too, so its parent is excluded.
        assert_eq!(walked(&f, &[tip], &[below, h[1], h[0]]), []);
        assert_eq!(walked(&f, &[tip, h[0]], &[below, h[1]]), []);
    }
}

#[test]
fn both_parents_of_a_named_merge_are_excluded_before_the_walk() {
    let f = WalkFixture::new(ObjectFormat::Sha1);
    let c = chain(&f, None, &[5010, 5020, 5030, 5040, 5050, 5060, 5070]);
    let side = f.commit(&[c[0]], 950, 950, "side");
    let merge = f.commit(&[side, c[6]], 900, 900, "merge");

    let opts = WalkOptions {
        first_parent: true,
        ..WalkOptions::default()
    };
    let out = walk_commits(&f.odb, &[c[6]], &[c[5], merge], &opts).unwrap();
    assert_eq!(out, []);
}

#[test]
fn tips_of_one_time_are_walked_in_the_order_named() {
    let f = WalkFixture::new(ObjectFormat::Sha1);
    let root = f.commit(&[], 5000, 5000, "root");
    let listed = f.commit(&[root], 2000, 2000, "listed");
    let c = chain(&f, Some(root), &[2000, 1000, 1000, 900, 3000, 1000, 2000]);
    let named = c[6];

    let walk = |order: [ObjectId; 2]| {
        let tips = order.map(|oid| WalkTip {
            oid,
            excluded: oid == named,
            left: false,
        });
        walk_commits_marked(&f.odb, &tips, &WalkOptions::default())
            .unwrap()
            .0
            .into_iter()
            .map(|c| c.oid)
            .collect::<Vec<_>>()
    };
    assert_eq!(walk([named, listed]), [listed]);
    assert_eq!(walk([listed, named]), [listed, root]);
}

#[test]
fn a_missing_parent_of_an_excluded_commit_is_passed_over() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let f = WalkFixture::new(format);
        let missing = hash_object(format, ObjectType::Commit, b"not written").unwrap();
        let c = chain(&f, Some(missing), &[5010, 5020, 5030]);

        for order in [
            WalkOrder::Default,
            WalkOrder::Topo,
            WalkOrder::Date,
            WalkOrder::AuthorDate,
        ] {
            let opts = WalkOptions {
                order,
                boundary: true,
                ..WalkOptions::default()
            };
            let out: Vec<ObjectId> = walk_commits(&f.odb, &[c[2]], &[c[1]], &opts)
                .unwrap()
                .into_iter()
                .map(|c| c.oid)
                .collect();
            assert_eq!(out, [c[2], c[1]]);
        }
        // A listed commit still needs its parent.
        let listed = walk_commits(&f.odb, &[c[2]], &[], &WalkOptions::default());
        assert!(matches!(
            listed,
            Err(RevisionError::Odb(OdbError::NotFound(oid))) if oid == missing
        ));
    }
}

#[test]
fn a_corrupt_parent_of_an_excluded_commit_is_an_error() {
    let f = WalkFixture::new(ObjectFormat::Sha1);
    let c = chain(&f, None, &[5010, 5020, 5030]);
    fs::write(f.odb.loose_path(&c[0]), b"garbage").unwrap();

    assert!(walk_commits(&f.odb, &[c[2]], &[c[1]], &WalkOptions::default()).is_err());
}

#[test]
fn a_commit_behind_a_tag_is_read_when_the_tag_is_named() {
    let f = WalkFixture::new(ObjectFormat::Sha1);
    let c = chain(&f, None, &[5010, 5020, 5030, 5040, 5050, 5060, 5070]);
    let (below, tip) = (c[5], c[6]);
    let h = chain(&f, Some(tip), &[1000, 900, 800]);
    let tag = |name: &str| {
        let data = format!(
            "object {}\ntype commit\ntag {name}\ntagger a <a@b> 1 +0000\n\nt\n",
            h[0]
        );
        f.write_object(ObjectType::Tag, data.as_bytes())
    };
    let (one, other) = (tag("one"), tag("other"));

    // Each row is followed by `tip ^below`.
    let walk = |row: &[(ObjectId, bool)]| {
        let tips: Vec<WalkTip> = row
            .iter()
            .chain(&[(tip, false), (below, true)])
            .map(|&(oid, excluded)| WalkTip {
                oid,
                excluded,
                left: false,
            })
            .collect();
        walk_commits_marked(&f.odb, &tips, &WalkOptions::default())
            .unwrap()
            .0
            .into_iter()
            .map(|c| c.oid)
            .collect::<Vec<_>>()
    };
    let (h2, not_h2, not_h3) = ((h[1], false), (h[1], true), (h[2], true));
    let (tagged, not_tagged) = ((one, false), (one, true));

    assert_eq!(walk(&[not_h2, tagged]), [tip]);
    assert_eq!(walk(&[tagged, not_h2]), []);
    assert_eq!(walk(&[not_h3, tagged, not_h2]), []);
    // `h2` is excluded from its first naming on, before the tag is read.
    assert_eq!(walk(&[h2, tagged, not_h2]), [tip]);
    // So is the tag, whichever naming of it excludes it.
    assert_eq!(walk(&[not_h2, tagged, tagged]), [tip]);
    assert_eq!(walk(&[not_h2, tagged, not_tagged]), []);
    // Another tag of the same commit is another object.
    assert_eq!(walk(&[not_h2, tagged, (other, false)]), [tip]);
    assert_eq!(walk(&[not_h2, tagged, (other, true)]), []);
}
