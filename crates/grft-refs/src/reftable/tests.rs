use std::fs;
use std::path::Path;

use flate2::write::ZlibEncoder;
use flate2::{
    Compression,
    Crc,
};
use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use super::block::read_varint;
use super::{
    Reftable,
    ReftableLogValue,
    ReftableRefValue,
    ReftableStack,
    format_tz_offset,
    parse_tables_list,
};
use crate::{
    RefBackend,
    RefError,
    RefStore,
    RefTarget,
};

const SHA1_A: &str = "e1f5b055e00c45e03bb5cbec13038a05a205f4d6";
const SHA1_B: &str = "7c95de563c063f9fd864aa6869600eb69666cd03";
const SHA1_TAG: &str = "0a8678053c0b631c830e520216eb184aeddfb282";

const SHA256_A: &str = "41db4112790a5078349326922a45a8b62169dad05a7c5d6c9f19746ae46f9363";
const SHA256_B: &str = "41a219d75df268997a928feebf5831a32ef5edac83268e19b6fe8bafc8b3d7e2";
const SHA256_TAG: &str = "513ebf41221f2cd719785fe6926c71ad9bd8293eb32a730ce6b549e59947102c";

fn encode_varint(mut val: u64, out: &mut Vec<u8>) {
    let mut buf = [0u8; 10];
    let mut i = buf.len() - 1;
    buf[i] = (val & 0x7f) as u8;
    val >>= 7;
    while val > 0 {
        val -= 1;
        i -= 1;
        buf[i] = 0x80 | (val & 0x7f) as u8;
        val >>= 7;
    }
    out.extend_from_slice(&buf[i..]);
}

fn push_u24(out: &mut Vec<u8>, val: usize) {
    out.push(((val >> 16) & 0xff) as u8);
    out.push(((val >> 8) & 0xff) as u8);
    out.push((val & 0xff) as u8);
}

fn make_header(
    version: u8,
    format: ObjectFormat,
    block_size: u32,
    min_update_index: u64,
    max_update_index: u64,
) -> Vec<u8> {
    let mut hdr = Vec::new();
    hdr.extend_from_slice(b"REFT");
    hdr.push(version);
    push_u24(&mut hdr, block_size as usize);
    hdr.extend_from_slice(&min_update_index.to_be_bytes());
    hdr.extend_from_slice(&max_update_index.to_be_bytes());
    if version == 2 {
        hdr.extend_from_slice(match format {
            ObjectFormat::Sha1 => b"sha1",
            ObjectFormat::Sha256 => b"s256",
        });
    }
    hdr
}

fn make_footer(
    header: &[u8],
    ref_index_pos: u64,
    obj_pos: u64,
    obj_id_len: u8,
    obj_index_pos: u64,
    log_pos: u64,
    log_index_pos: u64,
) -> Vec<u8> {
    let mut footer = header.to_vec();
    footer.extend_from_slice(&ref_index_pos.to_be_bytes());
    footer.extend_from_slice(&((obj_pos << 5) | u64::from(obj_id_len)).to_be_bytes());
    footer.extend_from_slice(&obj_index_pos.to_be_bytes());
    footer.extend_from_slice(&log_pos.to_be_bytes());
    footer.extend_from_slice(&log_index_pos.to_be_bytes());
    let mut crc = Crc::new();
    crc.update(&footer);
    footer.extend_from_slice(&crc.sum().to_be_bytes());
    footer
}

fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count()
}

fn build_ref_block(
    base_offset: usize,
    header_offset_in_block: usize,
    min_update_index: u64,
    records: &[(&[u8], u64, ReftableRefValue)],
    restart_interval: usize,
) -> Vec<u8> {
    let mut block = Vec::new();
    block.push(b'r');
    block.extend_from_slice(&[0, 0, 0]);

    let mut restarts = Vec::new();
    let mut prev: &[u8] = &[];
    for (idx, (name, update_idx, val)) in records.iter().enumerate() {
        let is_restart = idx % restart_interval == 0;
        let prefix = if is_restart {
            restarts.push(base_offset + block.len());
            0
        } else {
            common_prefix_len(prev, name)
        };
        let vtype = match val {
            ReftableRefValue::Deletion => 0u64,
            ReftableRefValue::Direct(_) => 1u64,
            ReftableRefValue::Peeled { .. } => 2u64,
            ReftableRefValue::Symbolic(_) => 3u64,
        };
        let suffix = &name[prefix..];
        encode_varint(prefix as u64, &mut block);
        encode_varint(((suffix.len() as u64) << 3) | vtype, &mut block);
        block.extend_from_slice(suffix);
        encode_varint(update_idx - min_update_index, &mut block);
        match val {
            ReftableRefValue::Deletion => {}
            ReftableRefValue::Direct(oid) => block.extend_from_slice(oid.as_bytes()),
            ReftableRefValue::Peeled { oid, peeled } => {
                block.extend_from_slice(oid.as_bytes());
                block.extend_from_slice(peeled.as_bytes());
            }
            ReftableRefValue::Symbolic(target) => {
                encode_varint(target.len() as u64, &mut block);
                block.extend_from_slice(target);
            }
        }
        prev = name;
    }

    for off in &restarts {
        push_u24(&mut block, *off);
    }
    block.extend_from_slice(&(restarts.len() as u16).to_be_bytes());
    let declared_len = header_offset_in_block + block.len();
    block[1] = ((declared_len >> 16) & 0xff) as u8;
    block[2] = ((declared_len >> 8) & 0xff) as u8;
    block[3] = (declared_len & 0xff) as u8;
    block
}

fn build_index_block(entries: &[(&[u8], u64)], restart_interval: usize) -> Vec<u8> {
    let mut block = Vec::new();
    block.push(b'i');
    block.extend_from_slice(&[0, 0, 0]);
    let mut restarts = Vec::new();
    let mut prev: &[u8] = &[];
    for (idx, (key, pos)) in entries.iter().enumerate() {
        let is_restart = idx % restart_interval == 0;
        let prefix = if is_restart {
            restarts.push(block.len());
            0
        } else {
            common_prefix_len(prev, key)
        };
        let suffix = &key[prefix..];
        encode_varint(prefix as u64, &mut block);
        encode_varint((suffix.len() as u64) << 3, &mut block);
        block.extend_from_slice(suffix);
        encode_varint(*pos, &mut block);
        prev = key;
    }
    for off in &restarts {
        push_u24(&mut block, *off);
    }
    block.extend_from_slice(&(restarts.len() as u16).to_be_bytes());
    let declared_len = block.len();
    block[1] = ((declared_len >> 16) & 0xff) as u8;
    block[2] = ((declared_len >> 8) & 0xff) as u8;
    block[3] = (declared_len & 0xff) as u8;
    block
}

fn build_log_key(ref_name: &[u8], update_index: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(ref_name.len() + 9);
    key.extend_from_slice(ref_name);
    key.push(0);
    key.extend_from_slice(&(!update_index).to_be_bytes());
    key
}

fn build_log_block(
    header_offset_in_block: usize,
    records: &[(&[u8], u64, ReftableLogValue)],
    restart_interval: usize,
) -> Vec<u8> {
    use std::io::Write;
    let prefix_len = header_offset_in_block + 4;
    let mut payload = Vec::new();
    let mut restarts = Vec::new();
    let mut prev = Vec::new();
    for (idx, (ref_name, update_idx, val)) in records.iter().enumerate() {
        let key = build_log_key(ref_name, *update_idx);
        let is_restart = idx % restart_interval == 0;
        let prefix = if is_restart {
            restarts.push(prefix_len + payload.len());
            0
        } else {
            common_prefix_len(&prev, &key)
        };
        let ltype = match val {
            ReftableLogValue::Deletion => 0u64,
            ReftableLogValue::Update { .. } => 1u64,
        };
        let suffix = &key[prefix..];
        encode_varint(prefix as u64, &mut payload);
        encode_varint(((suffix.len() as u64) << 3) | ltype, &mut payload);
        payload.extend_from_slice(suffix);
        if let ReftableLogValue::Update {
            old_oid,
            new_oid,
            name,
            email,
            time_seconds,
            tz_offset,
            message,
        } = val
        {
            payload.extend_from_slice(old_oid.as_bytes());
            payload.extend_from_slice(new_oid.as_bytes());
            encode_varint(name.len() as u64, &mut payload);
            payload.extend_from_slice(name);
            encode_varint(email.len() as u64, &mut payload);
            payload.extend_from_slice(email);
            encode_varint(*time_seconds, &mut payload);
            payload.extend_from_slice(&tz_offset.to_be_bytes());
            encode_varint(message.len() as u64, &mut payload);
            payload.extend_from_slice(message);
        }
        prev = key;
    }

    for off in &restarts {
        push_u24(&mut payload, *off);
    }
    payload.extend_from_slice(&(restarts.len() as u16).to_be_bytes());
    let inflated_len = prefix_len + payload.len();

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&payload).unwrap();
    let compressed = enc.finish().unwrap();

    let mut out = Vec::new();
    out.push(b'g');
    push_u24(&mut out, inflated_len);
    out.extend_from_slice(&compressed);
    out
}

#[test]
fn varint_decodes_boundary_values_and_rejects_overflow() {
    for val in [0u64, 1, 127, 128, 16511, 1_000_000, u64::MAX] {
        let mut buf = Vec::new();
        encode_varint(val, &mut buf);
        assert_eq!(read_varint(&buf), Some((val, buf.len())));
    }
    assert_eq!(read_varint(&[]), None);
    assert_eq!(read_varint(&[0x80]), None);
    // 10 continuation bytes -> exceeds u64::MAX
    let overflow = [0xffu8; 10];
    assert_eq!(read_varint(&overflow), None);
}

#[test]
fn empty_tables_and_header_footer_validation() {
    for (version, format) in [
        (1, ObjectFormat::Sha1),
        (2, ObjectFormat::Sha1),
        (2, ObjectFormat::Sha256),
    ] {
        let hdr = make_header(version, format, 4096, 1, 1);
        let ftr = make_footer(&hdr, 0, 0, 0, 0, 0, 0);
        let mut data = hdr.clone();
        data.extend_from_slice(&ftr);

        let table = Reftable::parse(format, &data).unwrap();
        assert!(table.is_empty());
        assert_eq!(table.format(), format);
        assert_eq!(table.lookup_ref(b"HEAD").unwrap(), None);
        assert!(table.iter_refs().unwrap().is_empty());
        assert!(table.read_log(b"HEAD").unwrap().is_empty());

        let other = match format {
            ObjectFormat::Sha1 => ObjectFormat::Sha256,
            ObjectFormat::Sha256 => ObjectFormat::Sha1,
        };
        assert!(matches!(
            Reftable::parse(other, &data),
            Err(RefError::InvalidReftable { .. })
        ));

        let mut bad_crc = data.clone();
        *bad_crc.last_mut().unwrap() ^= 0xff;
        assert!(matches!(
            Reftable::parse(format, &bad_crc),
            Err(RefError::InvalidReftable { .. })
        ));
    }

    let mut bad_ver = make_header(1, ObjectFormat::Sha1, 4096, 1, 1);
    bad_ver.extend_from_slice(&make_footer(&bad_ver, 0, 0, 0, 0, 0, 0));
    bad_ver[4] = 3;
    assert!(matches!(
        Reftable::parse(ObjectFormat::Sha1, &bad_ver),
        Err(RefError::InvalidReftable { .. })
    ));

    let hdr = make_header(1, ObjectFormat::Sha1, 4096, 5, 2);
    let mut min_gt_max = hdr.clone();
    min_gt_max.extend_from_slice(&make_footer(&hdr, 0, 0, 0, 0, 0, 0));
    assert!(matches!(
        Reftable::parse(ObjectFormat::Sha1, &min_gt_max),
        Err(RefError::InvalidReftable { .. })
    ));
}

#[test]
fn parses_all_ref_record_types_and_multilevel_index_and_logs() {
    for (version, format, hex_a, hex_b, hex_tag) in [
        (1, ObjectFormat::Sha1, SHA1_A, SHA1_B, SHA1_TAG),
        (2, ObjectFormat::Sha256, SHA256_A, SHA256_B, SHA256_TAG),
    ] {
        let oid_a = ObjectId::from_hex(format, hex_a.as_bytes()).unwrap();
        let oid_b = ObjectId::from_hex(format, hex_b.as_bytes()).unwrap();
        let oid_tag = ObjectId::from_hex(format, hex_tag.as_bytes()).unwrap();
        let hlen = if version == 1 { 24 } else { 28 };
        let header = make_header(version, format, 0, 10, 20);

        let b1_recs = vec![
            (
                &b"HEAD"[..],
                10,
                ReftableRefValue::Symbolic(b"refs/heads/main".to_vec()),
            ),
            (&b"refs/heads/alpha"[..], 11, ReftableRefValue::Deletion),
            (&b"refs/heads/main"[..], 12, ReftableRefValue::Direct(oid_a)),
        ];
        let b1 = build_ref_block(hlen, hlen, 10, &b1_recs, 2);
        let b2_pos = hlen + b1.len();
        let b2_recs = vec![
            (
                &b"refs/heads/topic"[..],
                13,
                ReftableRefValue::Direct(oid_b),
            ),
            (
                &b"refs/tags/v1"[..],
                14,
                ReftableRefValue::Peeled {
                    oid: oid_tag,
                    peeled: oid_a,
                },
            ),
        ];
        let b2 = build_ref_block(0, 0, 10, &b2_recs, 2);

        let leaf1_pos = b2_pos + b2.len();
        let leaf1 = build_index_block(&[(b"refs/heads/main", hlen as u64)], 1);
        let leaf2_pos = leaf1_pos + leaf1.len();
        let leaf2 = build_index_block(&[(b"refs/tags/v1", b2_pos as u64)], 1);
        let root_idx_pos = leaf2_pos + leaf2.len();
        let root_idx = build_index_block(
            &[
                (b"refs/heads/main", leaf1_pos as u64),
                (b"refs/tags/v1", leaf2_pos as u64),
            ],
            1,
        );

        let log1_pos = root_idx_pos + root_idx.len();
        let log1 = build_log_block(
            0,
            &[
                (
                    b"HEAD",
                    12,
                    ReftableLogValue::Update {
                        old_oid: oid_a,
                        new_oid: oid_b,
                        name: b"Alice".to_vec(),
                        email: b"alice@example.com".to_vec(),
                        time_seconds: 1_700_000_100,
                        tz_offset: 230,
                        message: b"commit: second\n".to_vec(),
                    },
                ),
                (
                    b"HEAD",
                    11,
                    ReftableLogValue::Update {
                        old_oid: format.null_id(),
                        new_oid: oid_a,
                        name: b"Alice".to_vec(),
                        email: b"alice@example.com".to_vec(),
                        time_seconds: 1_700_000_000,
                        tz_offset: -800,
                        message: b"commit (initial): one\n".to_vec(),
                    },
                ),
            ],
            1,
        );
        let log2_pos = log1_pos + log1.len();
        let log2 = build_log_block(
            0,
            &[
                (b"HEAD", 10, ReftableLogValue::Deletion),
                (
                    b"refs/heads/main",
                    12,
                    ReftableLogValue::Update {
                        old_oid: format.null_id(),
                        new_oid: oid_a,
                        name: b"Alice".to_vec(),
                        email: b"alice@example.com".to_vec(),
                        time_seconds: 1_700_000_000,
                        tz_offset: -30,
                        message: b"branch: created\n".to_vec(),
                    },
                ),
            ],
            1,
        );
        let log_idx_pos = log2_pos + log2.len();
        let log1_last_key = build_log_key(b"HEAD", 11);
        let log2_last_key = build_log_key(b"refs/heads/main", 12);
        let log_idx = build_index_block(
            &[
                (&log1_last_key, log1_pos as u64),
                (&log2_last_key, log2_pos as u64),
            ],
            1,
        );

        let footer = make_footer(
            &header,
            root_idx_pos as u64,
            0,
            0,
            0,
            log1_pos as u64,
            log_idx_pos as u64,
        );

        let mut data = header;
        data.extend_from_slice(&b1);
        data.extend_from_slice(&b2);
        data.extend_from_slice(&leaf1);
        data.extend_from_slice(&leaf2);
        data.extend_from_slice(&root_idx);
        data.extend_from_slice(&log1);
        data.extend_from_slice(&log2);
        data.extend_from_slice(&log_idx);
        data.extend_from_slice(&footer);

        let table = Reftable::parse(format, &data).unwrap();
        assert_eq!(
            table.lookup_ref(b"HEAD").unwrap().unwrap().value,
            ReftableRefValue::Symbolic(b"refs/heads/main".to_vec())
        );
        assert_eq!(
            table
                .lookup_ref(b"refs/heads/alpha")
                .unwrap()
                .unwrap()
                .value,
            ReftableRefValue::Deletion
        );
        assert_eq!(
            table.lookup_ref(b"refs/heads/main").unwrap().unwrap().value,
            ReftableRefValue::Direct(oid_a)
        );
        assert_eq!(
            table.lookup_ref(b"refs/tags/v1").unwrap().unwrap().value,
            ReftableRefValue::Peeled {
                oid: oid_tag,
                peeled: oid_a,
            }
        );
        assert_eq!(table.lookup_ref(b"refs/missing").unwrap(), None);

        let all = table.iter_refs().unwrap();
        let names: Vec<_> = all.iter().map(|r| r.name.as_slice()).collect();
        assert_eq!(
            names,
            vec![
                &b"HEAD"[..],
                b"refs/heads/alpha",
                b"refs/heads/main",
                b"refs/heads/topic",
                b"refs/tags/v1",
            ]
        );

        let head_logs = table.read_log(b"HEAD").unwrap();
        assert_eq!(head_logs.len(), 3);
        assert_eq!(head_logs[0].update_index, 12);
        assert_eq!(head_logs[1].update_index, 11);
        assert_eq!(head_logs[2].update_index, 10);
        assert_eq!(head_logs[2].value, ReftableLogValue::Deletion);

        let main_logs = table.read_log(b"refs/heads/main").unwrap();
        assert_eq!(main_logs.len(), 1);
        assert_eq!(main_logs[0].update_index, 12);
    }
}

#[test]
fn tables_list_and_tz_offset_validation() {
    let parsed = parse_tables_list(b"\n0001-0001-a.ref\r\n\n0002-0002-b.log\n").unwrap();
    assert_eq!(
        parsed,
        vec![b"0001-0001-a.ref".to_vec(), b"0002-0002-b.log".to_vec()]
    );
    for bad in [
        &b"../evil.ref"[..],
        b"sub/table.ref",
        b"sub\\table.ref",
        b"..",
        b".",
        b"a\0b.ref",
    ] {
        assert!(matches!(
            parse_tables_list(bad),
            Err(RefError::InvalidReftable { .. })
        ));
    }

    assert_eq!(&format_tz_offset(0).unwrap(), b"+0000");
    assert_eq!(&format_tz_offset(230).unwrap(), b"+0230");
    assert_eq!(&format_tz_offset(-800).unwrap(), b"-0800");
    assert_eq!(&format_tz_offset(-30).unwrap(), b"-0030");
    assert!(matches!(
        format_tz_offset(10_000),
        Err(RefError::InvalidReftable { .. })
    ));
    assert!(matches!(
        format_tz_offset(i16::MIN),
        Err(RefError::InvalidReftable { .. })
    ));
}

#[test]
fn stack_and_refstore_merge_shadowing_tombstones_log_only_and_worktrees() {
    let format = ObjectFormat::Sha1;
    let oid_a = ObjectId::from_hex(format, SHA1_A.as_bytes()).unwrap();
    let oid_b = ObjectId::from_hex(format, SHA1_B.as_bytes()).unwrap();

    let build_single = |min_idx: u64,
                        refs: &[(&[u8], u64, ReftableRefValue)],
                        logs: &[(&[u8], u64, ReftableLogValue)]| {
        let header = make_header(1, format, 4096, min_idx, min_idx + 1);
        let rblock = if refs.is_empty() {
            Vec::new()
        } else {
            build_ref_block(24, 24, min_idx, refs, 16)
        };
        let (lpos, lblock) = if logs.is_empty() {
            (0usize, Vec::new())
        } else if refs.is_empty() {
            (0usize, build_log_block(24, logs, 16))
        } else {
            let p = 24 + rblock.len();
            (p, build_log_block(0, logs, 16))
        };
        let footer = make_footer(&header, 0, 0, 0, 0, lpos as u64, 0);
        let mut data = header;
        data.extend_from_slice(&rblock);
        data.extend_from_slice(&lblock);
        data.extend_from_slice(&footer);
        data
    };

    let t1 = build_single(
        1,
        &[
            (
                b"HEAD",
                1,
                ReftableRefValue::Symbolic(b"refs/heads/main".to_vec()),
            ),
            (b"refs/bisect/bad", 1, ReftableRefValue::Direct(oid_a)),
            (b"refs/heads/deleted", 1, ReftableRefValue::Direct(oid_a)),
            (b"refs/heads/main", 1, ReftableRefValue::Direct(oid_a)),
        ],
        &[
            // Existence marker must be ignored
            (
                b"HEAD",
                2,
                ReftableLogValue::Update {
                    old_oid: format.null_id(),
                    new_oid: format.null_id(),
                    name: b"U".to_vec(),
                    email: b"u@e".to_vec(),
                    time_seconds: 90,
                    tz_offset: 0,
                    message: Vec::new(),
                },
            ),
            (
                b"HEAD",
                1,
                ReftableLogValue::Update {
                    old_oid: format.null_id(),
                    new_oid: oid_a,
                    name: b"U".to_vec(),
                    email: b"u@e".to_vec(),
                    time_seconds: 100,
                    tz_offset: 0,
                    message: b"commit (initial): one\n".to_vec(),
                },
            ),
        ],
    );

    // Log-only table (log_position == 0, header-relative first 'g' block)
    let t2_log = build_single(
        3,
        &[],
        &[(
            b"HEAD",
            3,
            ReftableLogValue::Update {
                old_oid: oid_a,
                new_oid: oid_b,
                name: b"U".to_vec(),
                email: b"u@e".to_vec(),
                time_seconds: 200,
                tz_offset: -500,
                message: b"commit: two\n".to_vec(),
            },
        )],
    );

    let t3 = build_single(
        4,
        &[
            (b"refs/heads/deleted", 4, ReftableRefValue::Deletion),
            (b"refs/heads/main", 4, ReftableRefValue::Direct(oid_b)),
        ],
        &[],
    );

    let wt_table = build_single(
        1,
        &[
            (
                b"HEAD",
                1,
                ReftableRefValue::Symbolic(b"refs/heads/main".to_vec()),
            ),
            (b"refs/worktree/tmp", 1, ReftableRefValue::Direct(oid_a)),
        ],
        &[(
            b"HEAD",
            1,
            ReftableLogValue::Update {
                old_oid: format.null_id(),
                new_oid: oid_b,
                name: b"WT".to_vec(),
                email: b"wt@e".to_vec(),
                time_seconds: 300,
                tz_offset: 100,
                message: b"worktree init\n".to_vec(),
            },
        )],
    );

    let dir = tempfile::tempdir().unwrap();
    let common_dir = dir.path().join(".git");
    let wt_dir = common_dir.join("worktrees/wt1");
    fs::create_dir_all(common_dir.join("reftable")).unwrap();
    fs::create_dir_all(wt_dir.join("reftable")).unwrap();

    fs::write(
        common_dir.join("reftable/tables.list"),
        "t1.ref\nt2.log\nt3.ref\n",
    )
    .unwrap();
    fs::write(common_dir.join("reftable/t1.ref"), t1).unwrap();
    fs::write(common_dir.join("reftable/t2.log"), t2_log).unwrap();
    fs::write(common_dir.join("reftable/t3.ref"), t3).unwrap();

    fs::write(wt_dir.join("reftable/tables.list"), "wt.ref\n").unwrap();
    fs::write(wt_dir.join("reftable/wt.ref"), wt_table).unwrap();

    let main_store = RefStore::open_reftable(&common_dir, &common_dir, format);
    assert_eq!(main_store.backend(), RefBackend::Reftable);
    assert_eq!(main_store.read_raw(b"refs/heads/deleted").unwrap(), None);
    let head = main_store.resolve(b"HEAD").unwrap().unwrap();
    assert_eq!(head.name, b"refs/heads/main");
    assert_eq!(head.oid, oid_b);

    let log = main_store.read_reflog(b"HEAD").unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].new_oid, oid_a);
    assert_eq!(log[0].message, b"commit (initial): one");
    assert_eq!(log[1].new_oid, oid_b);
    assert_eq!(log[1].identity.tz_offset, b"-0500");
    assert_eq!(log[1].message, b"commit: two");

    let wt_store = RefStore::open_reftable(&wt_dir, &common_dir, format);
    // Common worktree's refs/bisect/bad must NOT leak into linked worktree
    assert_eq!(wt_store.read_raw(b"refs/bisect/bad").unwrap(), None);
    let wt_refs = wt_store.iter_refs().unwrap();
    let wt_names: Vec<_> = wt_refs.iter().map(|r| r.name.as_slice()).collect();
    assert_eq!(
        wt_names,
        vec![&b"refs/heads/main"[..], b"refs/worktree/tmp"]
    );
    assert_eq!(
        wt_store.read_raw(b"HEAD").unwrap().unwrap().target,
        RefTarget::Symbolic(b"refs/heads/main".to_vec())
    );
    let wt_log = wt_store.read_reflog(b"HEAD").unwrap();
    assert_eq!(wt_log.len(), 1);
    assert_eq!(wt_log[0].message, b"worktree init");
}

#[test]
fn parses_real_git_reftable_seed_fixtures() {
    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/reftable");
    for (file, format) in [
        ("sha1_unborn.ref", ObjectFormat::Sha1),
        ("sha1_stack_0.ref", ObjectFormat::Sha1),
        ("sha1_stack_1.ref", ObjectFormat::Sha1),
        ("sha1_multiblock.ref", ObjectFormat::Sha1),
        ("sha1_indexed.ref", ObjectFormat::Sha1),
        ("sha256_v2.ref", ObjectFormat::Sha256),
    ] {
        let bytes = fs::read(fixtures_dir.join(file)).unwrap();
        let table = Reftable::parse(format, &bytes).unwrap();
        let refs = table.iter_refs().unwrap();
        assert!(!refs.is_empty(), "{file} should have refs");
        for r in &refs {
            assert_eq!(table.lookup_ref(&r.name).unwrap().as_ref(), Some(r));
        }
        let logs = table.iter_logs().unwrap();
        for l in &logs {
            assert!(!l.ref_name.is_empty());
        }
        let stack = ReftableStack::from_tables(vec![table]);
        assert!(stack.read_ref(b"HEAD").is_ok());
    }

    // Verify indexed table uses block_position == 0 for its first ref block
    let indexed_bytes = fs::read(fixtures_dir.join("sha1_indexed.ref")).unwrap();
    let indexed = Reftable::parse(ObjectFormat::Sha1, &indexed_bytes).unwrap();
    assert_ne!(indexed.footer().ref_index_position, 0);
    assert_ne!(indexed.footer().log_index_position, 0);
    let indexed_refs = indexed.iter_refs().unwrap();
    let earliest = indexed_refs.first().unwrap();
    assert_eq!(
        indexed.lookup_ref(&earliest.name).unwrap().as_ref(),
        Some(earliest)
    );
    assert!(indexed.lookup_ref(b"HEAD").unwrap().is_some());

    // Verify real git log-only table (first_block_type == 'g', log_position == 0)
    let log_only_bytes = fs::read(fixtures_dir.join("sha1_log_only.ref")).unwrap();
    let log_only = Reftable::parse(ObjectFormat::Sha1, &log_only_bytes).unwrap();
    assert!(!log_only.is_empty());
    assert_eq!(log_only.footer().log_position, 0);
    assert!(log_only.iter_refs().unwrap().is_empty());
    assert_eq!(log_only.lookup_ref(b"HEAD").unwrap(), None);
    let logs = log_only.iter_logs().unwrap();
    assert!(
        !logs.is_empty(),
        "sha1_log_only.ref should have log records"
    );
    let first_ref = &logs[0].ref_name;
    let filtered: Vec<_> = logs
        .iter()
        .filter(|l| &l.ref_name == first_ref)
        .cloned()
        .collect();
    assert_eq!(log_only.read_log(first_ref).unwrap(), filtered);
    let stack = ReftableStack::from_tables(vec![log_only]);
    assert!(!stack.read_reflog(first_ref).unwrap().is_empty());
}

#[test]
fn indexed_log_only_table_maps_block_position_zero_and_rejects_bad_layouts() {
    let format = ObjectFormat::Sha1;
    let oid_a = ObjectId::from_hex(format, SHA1_A.as_bytes()).unwrap();
    let oid_b = ObjectId::from_hex(format, SHA1_B.as_bytes()).unwrap();
    let header = make_header(1, format, 4096, 1, 2);

    let log1 = build_log_block(
        24,
        &[(
            b"HEAD",
            1,
            ReftableLogValue::Update {
                old_oid: format.null_id(),
                new_oid: oid_a,
                name: b"Alice".to_vec(),
                email: b"alice@example.com".to_vec(),
                time_seconds: 1_700_000_000,
                tz_offset: 0,
                message: b"one\n".to_vec(),
            },
        )],
        1,
    );
    let log2_pos = 24 + log1.len();
    let log2 = build_log_block(
        0,
        &[(
            b"refs/heads/main",
            2,
            ReftableLogValue::Update {
                old_oid: oid_a,
                new_oid: oid_b,
                name: b"Alice".to_vec(),
                email: b"alice@example.com".to_vec(),
                time_seconds: 1_700_000_100,
                tz_offset: 0,
                message: b"two\n".to_vec(),
            },
        )],
        1,
    );
    let log_idx_pos = log2_pos + log2.len();
    let k1 = build_log_key(b"HEAD", 1);
    let k2 = build_log_key(b"refs/heads/main", 2);
    let log_idx = build_index_block(&[(&k1, 0), (&k2, log2_pos as u64)], 1);

    let footer = make_footer(&header, 0, 0, 0, 0, 0, log_idx_pos as u64);
    let mut data = header.clone();
    data.extend_from_slice(&log1);
    data.extend_from_slice(&log2);
    data.extend_from_slice(&log_idx);
    data.extend_from_slice(&footer);

    let table = Reftable::parse(format, &data).unwrap();
    assert_eq!(table.read_log(b"HEAD").unwrap().len(), 1);
    assert_eq!(table.read_log(b"refs/heads/main").unwrap().len(), 1);
    assert_eq!(table.iter_logs().unwrap().len(), 2);

    // Log-only table claiming a ref index or non-initial log_position is rejected.
    let bad_footer = make_footer(&header, log_idx_pos as u64, 0, 0, 0, 0, 0);
    let mut bad = header.clone();
    bad.extend_from_slice(&log1);
    bad.extend_from_slice(&log2);
    bad.extend_from_slice(&log_idx);
    bad.extend_from_slice(&bad_footer);
    assert!(matches!(
        Reftable::parse(format, &bad),
        Err(RefError::InvalidReftable { .. })
    ));

    let bad_log_pos_footer = make_footer(&header, 0, 0, 0, 0, log2_pos as u64, 0);
    let mut bad_log_pos = header;
    bad_log_pos.extend_from_slice(&log1);
    bad_log_pos.extend_from_slice(&log2);
    bad_log_pos.extend_from_slice(&log_idx);
    bad_log_pos.extend_from_slice(&bad_log_pos_footer);
    assert!(matches!(
        Reftable::parse(format, &bad_log_pos),
        Err(RefError::InvalidReftable { .. })
    ));
}
