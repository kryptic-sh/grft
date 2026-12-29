use grft_hash::{
    Hasher,
    ObjectFormat,
    ObjectId,
    ShortId,
};

use super::{
    MidxEntry,
    MultiPackIndex,
};
use crate::OdbError;

fn finalize_with_checksum(format: ObjectFormat, mut body: Vec<u8>) -> Vec<u8> {
    let mut hasher = Hasher::new(format);
    hasher.update(&body);
    let csum = hasher.finalize().unwrap();
    body.extend_from_slice(csum.as_bytes());
    body
}

fn build_synthetic_midx(
    format: ObjectFormat,
    version: u8,
    pack_names: &[&[u8]],
    entries: &[([u8; 32], u32, u64)],
    large_offsets: &[u64],
) -> Vec<u8> {
    let hash_len = format.raw_len();
    let hash_ver = match format {
        ObjectFormat::Sha1 => 1u8,
        ObjectFormat::Sha256 => 2u8,
    };

    let mut pnam = Vec::new();
    for name in pack_names {
        pnam.extend_from_slice(name);
        pnam.push(0);
    }
    while !pnam.len().is_multiple_of(4) {
        pnam.push(0);
    }

    let mut oidf = Vec::with_capacity(1024);
    let mut fanout = [0u32; 256];
    for (raw, _, _) in entries {
        for slot in &mut fanout[usize::from(raw[0])..] {
            *slot += 1;
        }
    }
    for c in fanout {
        oidf.extend_from_slice(&c.to_be_bytes());
    }

    let mut oidl = Vec::with_capacity(entries.len() * hash_len);
    for (raw, _, _) in entries {
        oidl.extend_from_slice(&raw[..hash_len]);
    }

    let mut ooff = Vec::with_capacity(entries.len() * 8);
    for &(_, pack_idx, off) in entries {
        ooff.extend_from_slice(&pack_idx.to_be_bytes());
        if !large_offsets.is_empty() && off > 0x7fff_ffff {
            let l_idx = large_offsets.iter().position(|&v| v == off).unwrap() as u32;
            ooff.extend_from_slice(&(0x8000_0000 | l_idx).to_be_bytes());
        } else {
            ooff.extend_from_slice(&(off as u32).to_be_bytes());
        }
    }

    let mut chunks: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"PNAM", pnam),
        (b"OIDF", oidf),
        (b"OIDL", oidl),
        (b"OOFF", ooff),
    ];
    if !large_offsets.is_empty() {
        let mut loff = Vec::with_capacity(large_offsets.len() * 8);
        for off in large_offsets {
            loff.extend_from_slice(&off.to_be_bytes());
        }
        chunks.push((b"LOFF", loff));
    }

    let chunk_count = chunks.len() as u8;
    let toc_end = 12 + (usize::from(chunk_count) + 1) * 12;

    let mut out = Vec::new();
    out.extend_from_slice(b"MIDX");
    out.push(version);
    out.push(hash_ver);
    out.push(chunk_count);
    out.push(0);
    out.extend_from_slice(&(pack_names.len() as u32).to_be_bytes());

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
fn parses_midx_v1_v2_and_large_offsets_in_both_formats() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let mut oid_a = [0u8; 32];
        oid_a[0] = 0x10;
        oid_a[1] = 0xaa;
        let mut oid_b = [0u8; 32];
        oid_b[0] = 0x10;
        oid_b[1] = 0xab;
        let mut oid_c = [0u8; 32];
        oid_c[0] = 0x90;

        let large_off = 0x0000_0001_5566_7788u64;
        let raw = build_synthetic_midx(
            format,
            1,
            &[b"pack-1111.idx", b"pack-2222.idx"],
            &[(oid_a, 0, 12), (oid_b, 1, 256), (oid_c, 1, large_off)],
            &[large_off],
        );

        let midx = MultiPackIndex::parse(format, &raw).unwrap();
        assert_eq!(midx.format(), format);
        assert_eq!(midx.version(), 1);
        assert_eq!(
            midx.pack_names(),
            &[b"pack-1111.idx".to_vec(), b"pack-2222.idx".to_vec()]
        );
        assert_eq!(midx.len(), 3);
        assert!(!midx.is_empty());

        let id_a = ObjectId::from_bytes(format, &oid_a[..format.raw_len()]).unwrap();
        let id_b = ObjectId::from_bytes(format, &oid_b[..format.raw_len()]).unwrap();
        let id_c = ObjectId::from_bytes(format, &oid_c[..format.raw_len()]).unwrap();

        assert_eq!(
            midx.lookup(&id_a),
            Some(MidxEntry {
                oid: id_a,
                pack_index: 0,
                offset: 12,
            })
        );
        assert_eq!(
            midx.lookup(&id_c),
            Some(MidxEntry {
                oid: id_c,
                pack_index: 1,
                offset: large_off,
            })
        );
        assert_eq!(midx.lookup(&format.null_id()), None);

        let prefix = ShortId::from_hex(format, b"10aa").unwrap();
        assert_eq!(midx.prefix_matches(&prefix), vec![id_a]);
        let prefix_10 = ShortId::from_hex(format, b"10ab").unwrap();
        assert_eq!(midx.prefix_matches(&prefix_10), vec![id_b]);

        // v2 allows unsorted PNAM pack names.
        let v2_raw = build_synthetic_midx(
            format,
            2,
            &[b"pack-zzzz.idx", b"pack-aaaa.idx"],
            &[(oid_a, 1, 12)],
            &[],
        );
        let v2 = MultiPackIndex::parse(format, &v2_raw).unwrap();
        assert_eq!(v2.version(), 2);
        assert_eq!(v2.entries().count(), 1);
    }
}

#[test]
fn rejects_malformed_midx_inputs() {
    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha1, b"MIDX"),
        Err(OdbError::InvalidMidx(_))
    ));

    let valid = build_synthetic_midx(ObjectFormat::Sha1, 1, &[b"pack-a.idx"], &[], &[]);

    let mut bad_ver = valid.clone();
    bad_ver[4] = 3;
    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha1, &bad_ver),
        Err(OdbError::UnsupportedMidxVersion(3))
    ));

    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha256, &valid),
        Err(OdbError::MidxHashMismatch(1))
    ));

    let mut bad_csum = valid.clone();
    *bad_csum.last_mut().unwrap() ^= 0xff;
    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha1, &bad_csum),
        Err(OdbError::MidxChecksumMismatch { .. })
    ));

    // Out-of-bounds pack_int_id.
    let mut oid = [0u8; 32];
    oid[0] = 0x20;
    let bad_pack_id = build_synthetic_midx(
        ObjectFormat::Sha1,
        1,
        &[b"pack-a.idx"],
        &[(oid, 1, 12)],
        &[],
    );
    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha1, &bad_pack_id),
        Err(OdbError::InvalidMidx("OOFF pack_int_id out of bounds"))
    ));

    // Unsorted PNAM in v1.
    let unsorted_pnam = build_synthetic_midx(
        ObjectFormat::Sha1,
        1,
        &[b"pack-b.idx", b"pack-a.idx"],
        &[],
        &[],
    );
    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha1, &unsorted_pnam),
        Err(OdbError::InvalidMidx(_))
    ));

    // Out-of-bounds LOFF index.
    let mut bad_loff = build_synthetic_midx(
        ObjectFormat::Sha1,
        1,
        &[b"pack-a.idx"],
        &[(oid, 0, 0x0000_0001_0000_0000)],
        &[0x0000_0001_0000_0000],
    );
    let len = bad_loff.len();
    bad_loff.truncate(len - 20);
    // Point OOFF entry's offset to large_idx = 1 when LOFF has only 1 entry.
    let ooff_off = len - 20 - 8 - 4;
    bad_loff[ooff_off..ooff_off + 4].copy_from_slice(&0x8000_0001u32.to_be_bytes());
    let bad_loff = finalize_with_checksum(ObjectFormat::Sha1, bad_loff);
    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha1, &bad_loff),
        Err(OdbError::InvalidMidx(
            "LOFF large offset index out of bounds"
        ))
    ));
}

#[test]
fn rejects_huge_pack_count_with_empty_pnam_without_oom() {
    let mut raw = build_synthetic_midx(ObjectFormat::Sha1, 1, &[], &[], &[]);
    raw.truncate(raw.len() - ObjectFormat::Sha1.raw_len());
    raw[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    let raw = finalize_with_checksum(ObjectFormat::Sha1, raw);

    assert!(matches!(
        MultiPackIndex::parse(ObjectFormat::Sha1, &raw),
        Err(OdbError::InvalidMidx(
            "truncated packfile name in PNAM chunk"
        ))
    ));
}

#[test]
fn odb_uses_midx_and_falls_back_gracefully_for_unindexed_or_stale_midx() {
    use std::fs;

    use crate::Odb;
    use crate::pack::PackIndex;

    const SHA1_IDX: &[u8] = include_bytes!("../../testdata/sha1-v2.idx");
    const SHA1_PACK: &[u8] = include_bytes!("../../testdata/sha1-v2.pack");
    const SHA256_IDX: &[u8] = include_bytes!("../../testdata/sha256-v2.idx");
    const SHA256_PACK: &[u8] = include_bytes!("../../testdata/sha256-v2.pack");

    for (format, idx_bytes, pack_bytes) in [
        (ObjectFormat::Sha1, SHA1_IDX, SHA1_PACK),
        (ObjectFormat::Sha256, SHA256_IDX, SHA256_PACK),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let pack_dir = dir.path().join("pack");
        fs::create_dir_all(&pack_dir).unwrap();

        let idx = PackIndex::parse(format, idx_bytes).unwrap();
        let mut entries: Vec<_> = idx.entries().collect();
        assert!(entries.len() >= 2);
        let split_at = entries.len() / 2;
        let midx_entries: Vec<([u8; 32], u32, u64)> = entries[..split_at]
            .iter()
            .map(|e| {
                let mut raw = [0u8; 32];
                raw[..format.raw_len()].copy_from_slice(e.oid.as_bytes());
                (raw, 0, e.offset)
            })
            .collect();

        // Put pack-main.pack + intentionally bogus pack-main.idx so only MIDX can locate entries[..split_at].
        fs::write(pack_dir.join("pack-main.pack"), pack_bytes).unwrap();
        fs::write(pack_dir.join("pack-main.idx"), b"corrupt idx").unwrap();
        // Put an un-indexed extra pack with valid .idx + .pack.
        fs::write(pack_dir.join("pack-extra.pack"), pack_bytes).unwrap();
        fs::write(pack_dir.join("pack-extra.idx"), idx_bytes).unwrap();

        let midx_bytes = build_synthetic_midx(format, 1, &[b"pack-main.idx"], &midx_entries, &[]);
        fs::write(pack_dir.join("multi-pack-index"), &midx_bytes).unwrap();

        let odb = Odb::open(dir.path(), format);
        for e in &entries {
            assert!(odb.exists(&e.oid).unwrap());
            let obj = odb.read_object(&e.oid).unwrap();
            let hdr = odb.read_header(&e.oid).unwrap();
            assert_eq!(obj.kind, hdr.kind);
            assert_eq!(obj.data.len() as u64, hdr.size);
        }

        // Remove pack-main.idx (bogus) and replace with real idx, then corrupt MIDX -> graceful fallback.
        fs::write(pack_dir.join("pack-main.idx"), idx_bytes).unwrap();
        fs::write(pack_dir.join("multi-pack-index"), b"corrupt midx").unwrap();
        let fallback_odb = Odb::open(dir.path(), format);
        for e in &entries {
            assert!(fallback_odb.exists(&e.oid).unwrap());
        }

        // Disabling core.multiPackIndex ignores MIDX and reads .idx directly.
        fs::write(pack_dir.join("multi-pack-index"), &midx_bytes).unwrap();
        fs::write(pack_dir.join("pack-main.idx"), b"corrupt idx").unwrap();
        let disabled_odb = Odb::open(dir.path(), format).with_multi_pack_index(false);
        assert!(disabled_odb.exists(&entries[0].oid).is_err());

        // Stale MIDX referencing missing pack falls back to valid extra pack.
        fs::remove_file(pack_dir.join("pack-main.pack")).unwrap();
        fs::remove_file(pack_dir.join("pack-main.idx")).unwrap();
        let stale_odb = Odb::open(dir.path(), format);
        assert!(stale_odb.exists(&entries.pop().unwrap().oid).unwrap());
    }
}
