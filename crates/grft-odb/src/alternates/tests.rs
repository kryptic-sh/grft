use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use grft_hash::{
    Hasher,
    MIN_SHORT_ID_LEN,
    ObjectFormat,
    ObjectId,
    ShortId,
};
use grft_object::{
    ObjectType,
    hash_object,
};

use super::{
    MAX_ALTERNATE_DEPTH,
    parse_alternate_env_list_with_sep,
    parse_alternates_file,
};
use crate::{
    ObjectHeader,
    Odb,
    OdbError,
    PrefixMatch,
    RawObject,
};

fn compress(raw: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

fn write_loose_object(odb: &Odb, kind: ObjectType, data: &[u8]) -> ObjectId {
    let oid = hash_object(odb.format(), kind, data).unwrap();
    let mut raw = format!("{} {}\0", kind.as_str(), data.len()).into_bytes();
    raw.extend_from_slice(data);
    let path = odb.loose_path(&oid);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, compress(&raw)).unwrap();
    oid
}

fn write_single_entry_pack(
    objects_dir: &Path,
    format: ObjectFormat,
    stem: &str,
    oid: ObjectId,
    header_byte: u8,
    extra_header: &[u8],
    compressed: &[u8],
) {
    let pack_dir = objects_dir.join("pack");
    fs::create_dir_all(&pack_dir).unwrap();

    let mut pack = Vec::new();
    pack.extend_from_slice(b"PACK");
    pack.extend_from_slice(&2u32.to_be_bytes());
    pack.extend_from_slice(&1u32.to_be_bytes());
    pack.push(header_byte);
    pack.extend_from_slice(extra_header);
    pack.extend_from_slice(compressed);
    let mut ph = Hasher::new(format);
    ph.update(&pack);
    let pack_csum = ph.finalize().unwrap();
    pack.extend_from_slice(pack_csum.as_bytes());
    fs::write(pack_dir.join(format!("{stem}.pack")), &pack).unwrap();

    let mut idx = Vec::new();
    idx.extend_from_slice(b"\xfftOc");
    idx.extend_from_slice(&2u32.to_be_bytes());
    let mut fanout = [0u32; 256];
    for slot in &mut fanout[usize::from(oid.as_bytes()[0])..] {
        *slot = 1;
    }
    for c in fanout {
        idx.extend_from_slice(&c.to_be_bytes());
    }
    idx.extend_from_slice(oid.as_bytes());
    idx.extend_from_slice(&0u32.to_be_bytes());
    idx.extend_from_slice(&12u32.to_be_bytes());
    idx.extend_from_slice(pack_csum.as_bytes());
    let mut ih = Hasher::new(format);
    ih.update(&idx);
    idx.extend_from_slice(ih.finalize().unwrap().as_bytes());
    fs::write(pack_dir.join(format!("{stem}.idx")), &idx).unwrap();
}

#[test]
fn parses_alternates_file_with_comments_blank_lines_and_c_quotes() {
    let input = b"\
# leading comment\n\
\n\
../relative/objects\n\
/abs/path/objects\r\n\
\"/quoted/with spaces/and\\t\\040\\\"quote\\\"/objects\"\n\
# trailing comment\n";

    let parsed = parse_alternates_file(input).unwrap();
    assert_eq!(
        parsed,
        vec![
            b"../relative/objects".to_vec(),
            b"/abs/path/objects".to_vec(),
            b"/quoted/with spaces/and\t \"quote\"/objects".to_vec(),
        ]
    );

    assert!(parse_alternates_file(b"\"unterminated").is_err());
    assert!(parse_alternates_file(b"\"ok\"trailing").is_err());
    assert!(parse_alternates_file(b"\"bad\\q\"").is_err());
}

#[test]
fn parses_alternate_env_list_with_quotes_and_separators() {
    let unix_val = br#""path-with-\"-and-:-in-it":vanilla-path::"tail\040dir""#;
    let parsed_unix = parse_alternate_env_list_with_sep(unix_val, b':').unwrap();
    assert_eq!(
        parsed_unix,
        vec![
            b"path-with-\"-and-:-in-it".to_vec(),
            b"vanilla-path".to_vec(),
            b"tail dir".to_vec(),
        ]
    );

    let win_val = br#""C:\\dir;semi\\objects";D:\plain\objects"#;
    let parsed_win = parse_alternate_env_list_with_sep(win_val, b';').unwrap();
    assert_eq!(
        parsed_win,
        vec![
            br"C:\dir;semi\objects".to_vec(),
            br"D:\plain\objects".to_vec(),
        ]
    );

    assert!(parse_alternate_env_list_with_sep(b"\"abc\"def:ghi", b':').is_err());
}

#[test]
fn resolves_relative_absolute_quoted_and_env_alternates_in_both_formats() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let dir = tempfile::tempdir().unwrap();
        let primary_dir = dir.path().join("primary/objects");
        let rel_alt_dir = dir.path().join("rel_alt/objects");
        let abs_alt_dir = dir.path().join("abs_alt/objects");
        let quoted_alt_dir = dir.path().join("quoted alt/objects");
        let env_alt_dir = dir.path().join("env_alt/objects");
        for p in [
            &primary_dir,
            &rel_alt_dir,
            &abs_alt_dir,
            &quoted_alt_dir,
            &env_alt_dir,
        ] {
            fs::create_dir_all(p.join("info")).unwrap();
        }

        let rel_odb = Odb::open(&rel_alt_dir, format);
        let abs_odb = Odb::open(&abs_alt_dir, format);
        let quoted_odb = Odb::open(&quoted_alt_dir, format);
        let env_odb = Odb::open(&env_alt_dir, format);

        let oid_rel = write_loose_object(&rel_odb, ObjectType::Blob, b"from rel\n");
        let oid_abs = write_loose_object(&abs_odb, ObjectType::Blob, b"from abs\n");
        let oid_quoted = write_loose_object(&quoted_odb, ObjectType::Blob, b"from quoted\n");
        let oid_env = write_loose_object(&env_odb, ObjectType::Blob, b"from env\n");

        // Write info/alternates using relative, absolute, and C-quoted paths.
        let abs_str = abs_alt_dir.to_str().unwrap();
        let quoted_str = quoted_alt_dir.to_str().unwrap().replace('\\', "\\\\");
        let alt_content = format!(
            "# comment\n\n../../rel_alt/objects\n{abs_str}\n\"{quoted_str}\"\n/does/not/exist/objects\n"
        );
        fs::write(primary_dir.join("info/alternates"), alt_content).unwrap();

        let odb = Odb::open(&primary_dir, format).with_alternate_dirs(vec![env_alt_dir.clone()]);
        assert_eq!(odb.alternates().unwrap().len(), 4);

        for (oid, expected_data) in [
            (oid_env, b"from env\n".as_slice()),
            (oid_rel, b"from rel\n".as_slice()),
            (oid_abs, b"from abs\n".as_slice()),
            (oid_quoted, b"from quoted\n".as_slice()),
        ] {
            assert!(odb.exists(&oid).unwrap());
            assert_eq!(
                odb.read_header(&oid).unwrap(),
                ObjectHeader {
                    kind: ObjectType::Blob,
                    size: expected_data.len() as u64,
                }
            );
            assert_eq!(
                odb.read_object(&oid).unwrap(),
                RawObject {
                    kind: ObjectType::Blob,
                    data: expected_data.to_vec(),
                }
            );
            let short =
                ShortId::from_hex(format, &oid.to_string().as_bytes()[..MIN_SHORT_ID_LEN]).unwrap();
            assert_eq!(
                odb.resolve_prefix(&short).unwrap(),
                PrefixMatch::Unique(oid)
            );
            assert!(
                odb.shortest_unique_prefix_len(&oid, MIN_SHORT_ID_LEN)
                    .unwrap()
                    >= MIN_SHORT_ID_LEN
            );
        }

        // Cross-alternate REF_DELTA: base in env_alt, delta in primary pack.
        let delta_target = b"from env\nextra\n";
        let delta_oid = hash_object(format, ObjectType::Blob, delta_target).unwrap();
        let mut delta = vec![9u8, 15, 0x90, 9, 6];
        delta.extend_from_slice(b"extra\n");
        let delta_z = compress(&delta);
        write_single_entry_pack(
            &primary_dir,
            format,
            "thin",
            delta_oid,
            (7u8 << 4) | (delta.len() as u8),
            oid_env.as_bytes(),
            &delta_z,
        );
        let refreshed_odb =
            Odb::open(&primary_dir, format).with_alternate_dirs(vec![env_alt_dir.clone()]);
        assert_eq!(
            refreshed_odb.read_object(&delta_oid).unwrap(),
            RawObject {
                kind: ObjectType::Blob,
                data: delta_target.to_vec(),
            }
        );
    }
}

#[test]
fn enforces_transitive_depth_cap_and_cycle_dedup() {
    let dir = tempfile::tempdir().unwrap();
    // Create d0 -> d1 -> d2 -> d3 -> d4 -> d5 -> d6 -> d7, plus cycle d3 -> d0, d3 -> d2.
    let mut dirs = Vec::new();
    for i in 0..=MAX_ALTERNATE_DEPTH + 2 {
        let obj_dir = dir.path().join(format!("d{i}/objects"));
        fs::create_dir_all(obj_dir.join("info")).unwrap();
        dirs.push(obj_dir);
    }

    for i in 0..dirs.len() - 1 {
        let mut content = format!("{}\n", dirs[i + 1].display());
        if i == 3 {
            // Add cycle edges back to d0 and d2, plus duplicate d4.
            let _ = writeln!(content, "{}", dirs[0].display());
            let _ = writeln!(content, "{}", dirs[2].display());
            let _ = writeln!(content, "{}", dirs[4].display());
        }
        fs::write(dirs[i].join("info/alternates"), content).unwrap();
    }

    let oid_d6 = write_loose_object(
        &Odb::open(&dirs[MAX_ALTERNATE_DEPTH + 1], ObjectFormat::Sha1),
        ObjectType::Blob,
        b"depth 6\n",
    );
    let oid_d7 = write_loose_object(
        &Odb::open(&dirs[MAX_ALTERNATE_DEPTH + 2], ObjectFormat::Sha1),
        ObjectType::Blob,
        b"depth 7\n",
    );

    let odb = Odb::open(&dirs[0], ObjectFormat::Sha1);
    let alts = odb.alternates().unwrap();
    assert_eq!(alts.len(), MAX_ALTERNATE_DEPTH + 1);
    assert!(odb.exists(&oid_d6).unwrap());
    assert!(!odb.exists(&oid_d7).unwrap());
    assert!(matches!(
        odb.read_object(&oid_d7),
        Err(OdbError::NotFound(_))
    ));
}
