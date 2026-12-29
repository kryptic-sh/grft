use std::fs;

use grft_hash::{
    Hasher,
    ObjectFormat,
    ObjectId,
};

use super::{
    CommitGraph,
    CommitGraphEntry,
    GRAPH_EDGE_FLAG,
    GRAPH_PARENT_NONE,
};
use crate::OdbError;

fn finalize_with_checksum(format: ObjectFormat, mut body: Vec<u8>) -> Vec<u8> {
    let mut hasher = Hasher::new(format);
    hasher.update(&body);
    let csum = hasher.finalize().unwrap();
    body.extend_from_slice(csum.as_bytes());
    body
}

struct SyntheticCommit {
    oid: [u8; 32],
    tree: [u8; 32],
    p1: u32,
    p2: u32,
    generation: u32,
    commit_time: u64,
}

fn build_synthetic_commit_graph(
    format: ObjectFormat,
    commits: &[SyntheticCommit],
    edges: &[u32],
    bases: &[ObjectId],
) -> Vec<u8> {
    let hash_len = format.raw_len();
    let hash_ver = match format {
        ObjectFormat::Sha1 => 1u8,
        ObjectFormat::Sha256 => 2u8,
    };

    let mut oidf = Vec::with_capacity(1024);
    let mut fanout = [0u32; 256];
    for c in commits {
        for slot in &mut fanout[usize::from(c.oid[0])..] {
            *slot += 1;
        }
    }
    for count in fanout {
        oidf.extend_from_slice(&count.to_be_bytes());
    }

    let mut oidl = Vec::with_capacity(commits.len() * hash_len);
    for c in commits {
        oidl.extend_from_slice(&c.oid[..hash_len]);
    }

    let mut cdat = Vec::with_capacity(commits.len() * (hash_len + 16));
    for c in commits {
        cdat.extend_from_slice(&c.tree[..hash_len]);
        cdat.extend_from_slice(&c.p1.to_be_bytes());
        cdat.extend_from_slice(&c.p2.to_be_bytes());
        let w0 = (c.generation << 2) | (((c.commit_time >> 32) as u32) & 0x03);
        let w1 = c.commit_time as u32;
        cdat.extend_from_slice(&w0.to_be_bytes());
        cdat.extend_from_slice(&w1.to_be_bytes());
    }

    let mut chunks: Vec<(&[u8; 4], Vec<u8>)> =
        vec![(b"OIDF", oidf), (b"OIDL", oidl), (b"CDAT", cdat)];

    if !edges.is_empty() {
        let mut edge = Vec::with_capacity(edges.len() * 4);
        for e in edges {
            edge.extend_from_slice(&e.to_be_bytes());
        }
        chunks.push((b"EDGE", edge));
    }
    if !bases.is_empty() {
        let mut base = Vec::with_capacity(bases.len() * hash_len);
        for b in bases {
            base.extend_from_slice(b.as_bytes());
        }
        chunks.push((b"BASE", base));
    }

    let chunk_count = chunks.len() as u8;
    let toc_end = 8 + (usize::from(chunk_count) + 1) * 12;

    let mut out = Vec::new();
    out.extend_from_slice(b"CGPH");
    out.push(1);
    out.push(hash_ver);
    out.push(chunk_count);
    out.push(bases.len() as u8);

    let mut cursor = toc_end as u64;
    for (id, body) in &chunks {
        out.extend_from_slice(*id);
        out.extend_from_slice(&cursor.to_be_bytes());
        cursor += body.len() as u64;
    }
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&cursor.to_be_bytes());

    for (_, body) in chunks {
        out.extend_from_slice(&body);
    }

    finalize_with_checksum(format, out)
}

#[test]
fn parses_single_commit_graph_with_34_bit_timestamps_and_octopus_edges() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let hash_len = format.raw_len();
        let make_raw = |first: u8, tag: u8| -> [u8; 32] {
            let mut raw = [0u8; 32];
            raw[0] = first;
            raw[1] = tag;
            raw
        };

        let c0 = make_raw(0x10, 0x01);
        let c1 = make_raw(0x20, 0x02);
        let c2 = make_raw(0x30, 0x03);
        let c3 = make_raw(0x40, 0x04);
        let tree3 = make_raw(0xaa, 0x05);

        // 34-bit timestamp (> u32::MAX) to verify high 2 bits in w0.
        let ts_34bit = (1u64 << 33) + 12345;
        let raw = build_synthetic_commit_graph(
            format,
            &[
                SyntheticCommit {
                    oid: c0,
                    tree: make_raw(0x01, 0),
                    p1: GRAPH_PARENT_NONE,
                    p2: GRAPH_PARENT_NONE,
                    generation: 1,
                    commit_time: 1_700_000_000,
                },
                SyntheticCommit {
                    oid: c1,
                    tree: make_raw(0x02, 0),
                    p1: 0,
                    p2: GRAPH_PARENT_NONE,
                    generation: 2,
                    commit_time: 1_700_000_100,
                },
                SyntheticCommit {
                    oid: c2,
                    tree: make_raw(0x03, 0),
                    p1: 0,
                    p2: GRAPH_PARENT_NONE,
                    generation: 2,
                    commit_time: 1_700_000_200,
                },
                SyntheticCommit {
                    oid: c3,
                    tree: tree3,
                    p1: 0,
                    p2: GRAPH_EDGE_FLAG,
                    generation: 3,
                    commit_time: ts_34bit,
                },
            ],
            &[1, GRAPH_EDGE_FLAG | 2],
            &[],
        );

        let cg = CommitGraph::parse(format, &raw).unwrap();
        assert_eq!(cg.format(), format);
        assert_eq!(cg.len(), 4);
        assert!(!cg.is_empty());
        assert_eq!(cg.layer_count(), 1);

        let id0 = ObjectId::from_bytes(format, &c0[..hash_len]).unwrap();
        let id1 = ObjectId::from_bytes(format, &c1[..hash_len]).unwrap();
        let id2 = ObjectId::from_bytes(format, &c2[..hash_len]).unwrap();
        let id3 = ObjectId::from_bytes(format, &c3[..hash_len]).unwrap();
        let tree_id3 = ObjectId::from_bytes(format, &tree3[..hash_len]).unwrap();

        assert_eq!(
            cg.lookup(&id3),
            Some(CommitGraphEntry {
                oid: id3,
                tree_oid: tree_id3,
                parents: vec![id0, id1, id2],
                commit_time: ts_34bit as i64,
                generation: 3,
            })
        );
        assert_eq!(cg.lookup(&format.null_id()), None);
    }
}

#[test]
fn opens_split_commit_graph_chain_from_objects_dir() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let dir = tempfile::tempdir().unwrap();
        let objects_dir = dir.path().join("objects");
        let graphs_dir = objects_dir.join("info/commit-graphs");
        fs::create_dir_all(&graphs_dir).unwrap();

        let hash_len = format.raw_len();
        let mut c0 = [0u8; 32];
        c0[0] = 0x11;
        let mut c1 = [0u8; 32];
        c1[0] = 0x22;
        let mut t0 = [0u8; 32];
        t0[0] = 0xaa;
        let mut t1 = [0u8; 32];
        t1[0] = 0xbb;

        let layer0_bytes = build_synthetic_commit_graph(
            format,
            &[SyntheticCommit {
                oid: c0,
                tree: t0,
                p1: GRAPH_PARENT_NONE,
                p2: GRAPH_PARENT_NONE,
                generation: 1,
                commit_time: 1000,
            }],
            &[],
            &[],
        );
        let layer0 = CommitGraph::parse(format, &layer0_bytes).unwrap();
        let h0 = layer0.checksum();

        // Layer 1 references global parent 0 (from layer 0) and has BASE=[h0].
        let layer1_bytes = build_synthetic_commit_graph(
            format,
            &[SyntheticCommit {
                oid: c1,
                tree: t1,
                p1: 0,
                p2: GRAPH_PARENT_NONE,
                generation: 2,
                commit_time: 2000,
            }],
            &[],
            &[h0],
        );
        let layer1 = CommitGraph::parse(format, &layer1_bytes).unwrap();
        let h1 = layer1.checksum();
        // Isolated split layer refuses lookup without its bases.
        let id1 = ObjectId::from_bytes(format, &c1[..hash_len]).unwrap();
        assert_eq!(layer1.lookup(&id1), None);

        fs::write(graphs_dir.join(format!("graph-{h0}.graph")), &layer0_bytes).unwrap();
        fs::write(graphs_dir.join(format!("graph-{h1}.graph")), &layer1_bytes).unwrap();
        fs::write(
            graphs_dir.join("commit-graph-chain"),
            format!("{h0}\n{h1}\n"),
        )
        .unwrap();

        let loaded = CommitGraph::open_from_objects_dir(&objects_dir, format)
            .unwrap()
            .expect("chain loaded");
        assert_eq!(loaded.layer_count(), 2);
        assert_eq!(loaded.len(), 2);

        let id0 = ObjectId::from_bytes(format, &c0[..hash_len]).unwrap();
        let tree1 = ObjectId::from_bytes(format, &t1[..hash_len]).unwrap();
        assert_eq!(
            loaded.lookup(&id1),
            Some(CommitGraphEntry {
                oid: id1,
                tree_oid: tree1,
                parents: vec![id0],
                commit_time: 2000,
                generation: 2,
            })
        );
    }
}

#[test]
fn rejects_malformed_commit_graphs() {
    assert!(matches!(
        CommitGraph::parse(ObjectFormat::Sha1, b"CGPH"),
        Err(OdbError::InvalidCommitGraph(_))
    ));

    let valid = build_synthetic_commit_graph(ObjectFormat::Sha1, &[], &[], &[]);
    let mut bad_ver = valid.clone();
    bad_ver[4] = 2;
    assert!(matches!(
        CommitGraph::parse(ObjectFormat::Sha1, &bad_ver),
        Err(OdbError::UnsupportedCommitGraphVersion(2))
    ));

    assert!(matches!(
        CommitGraph::parse(ObjectFormat::Sha256, &valid),
        Err(OdbError::CommitGraphHashMismatch(1))
    ));

    let mut bad_csum = valid.clone();
    *bad_csum.last_mut().unwrap() ^= 0xff;
    assert!(matches!(
        CommitGraph::parse(ObjectFormat::Sha1, &bad_csum),
        Err(OdbError::CommitGraphChecksumMismatch { .. })
    ));

    let mut oid = [0u8; 32];
    oid[0] = 0x10;
    let bad_parent = build_synthetic_commit_graph(
        ObjectFormat::Sha1,
        &[SyntheticCommit {
            oid,
            tree: oid,
            p1: 1,
            p2: GRAPH_PARENT_NONE,
            generation: 1,
            commit_time: 100,
        }],
        &[],
        &[],
    );
    assert!(matches!(
        CommitGraph::parse(ObjectFormat::Sha1, &bad_parent),
        Err(OdbError::InvalidCommitGraph(
            "first parent index out of bounds"
        ))
    ));

    let bad_edge = build_synthetic_commit_graph(
        ObjectFormat::Sha1,
        &[SyntheticCommit {
            oid,
            tree: oid,
            p1: 0,
            p2: GRAPH_EDGE_FLAG | 5,
            generation: 1,
            commit_time: 100,
        }],
        &[GRAPH_EDGE_FLAG],
        &[],
    );
    assert!(matches!(
        CommitGraph::parse(ObjectFormat::Sha1, &bad_edge),
        Err(OdbError::InvalidCommitGraph(
            "EDGE list start index out of bounds"
        ))
    ));
}

#[test]
fn odb_commit_graph_entry_respects_toggle_and_corrupt_fallback() {
    use crate::Odb;

    let dir = tempfile::tempdir().unwrap();
    let info_dir = dir.path().join("info");
    fs::create_dir_all(&info_dir).unwrap();

    let mut c0 = [0u8; 32];
    c0[0] = 0x10;
    let mut t0 = [0u8; 32];
    t0[0] = 0xaa;
    let cg_bytes = build_synthetic_commit_graph(
        ObjectFormat::Sha1,
        &[SyntheticCommit {
            oid: c0,
            tree: t0,
            p1: GRAPH_PARENT_NONE,
            p2: GRAPH_PARENT_NONE,
            generation: 1,
            commit_time: 1_700_000_000,
        }],
        &[],
        &[],
    );
    fs::write(info_dir.join("commit-graph"), &cg_bytes).unwrap();

    let oid0 = ObjectId::from_bytes(ObjectFormat::Sha1, &c0[..20]).unwrap();
    let odb = Odb::open(dir.path(), ObjectFormat::Sha1);
    assert!(odb.commit_graph_entry(&oid0).is_some());

    let disabled = Odb::open(dir.path(), ObjectFormat::Sha1).with_commit_graph(false);
    assert!(disabled.commit_graph_entry(&oid0).is_none());

    fs::write(info_dir.join("commit-graph"), b"corrupt").unwrap();
    let corrupt = Odb::open(dir.path(), ObjectFormat::Sha1);
    assert!(corrupt.commit_graph_entry(&oid0).is_none());
}
