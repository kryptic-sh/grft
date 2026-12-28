//! Counting loose and packed objects, pack sizes, and garbage files
//! (`git count-objects` backing).

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{
    Path,
    PathBuf,
};

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use crate::OdbError;
use crate::pack::PackIndex;

/// Classification of an unexpected or orphaned file in the object database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GarbageKind {
    /// Stray file or non-regular entry in a loose fanout or `pack` directory.
    GarbageFound,
    /// A `.pack` (or sidecar) with no matching `.idx`.
    MissingIdx,
    /// An `.idx` (or sidecar) with no matching `.pack`.
    MissingPack,
    /// Pack sidecars (`.keep`, `.bitmap`, `.rev`, `.promisor`, `.mtimes`) with
    /// neither a `.idx` nor a `.pack`.
    MissingIdxOrPack,
}

impl GarbageKind {
    /// Returns the warning description prefix git prints for this garbage kind.
    pub const fn description(self) -> &'static str {
        match self {
            Self::GarbageFound => "garbage found",
            Self::MissingIdx => "no corresponding .idx",
            Self::MissingPack => "no corresponding .pack",
            Self::MissingIdxOrPack => "no corresponding .idx or .pack",
        }
    }
}

/// A garbage file discovered while scanning an object database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GarbageFile {
    /// Kind of garbage warning.
    pub kind: GarbageKind,
    /// Relative path inside the `objects` directory as raw bytes using `/`.
    pub relative_path: Vec<u8>,
    /// Size of the file in bytes (`st_size`).
    pub size_bytes: u64,
}

/// Object and disk usage statistics for an `objects` directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectCounts {
    /// Number of loose object files.
    pub loose_count: u64,
    /// Disk space consumed by loose objects in bytes (`st_blocks * 512` on Unix,
    /// `st_size` elsewhere).
    pub loose_bytes: u64,
    /// Total number of objects stored in local packfiles (`0` unless `verbose`).
    pub in_pack_count: u64,
    /// Number of valid local packfiles (`0` unless `verbose`).
    pub pack_count: u64,
    /// Total byte size of local `.pack` and `.idx` files (`0` unless `verbose`).
    pub pack_bytes: u64,
    /// Number of loose objects also present in a local pack (`0` unless `verbose`).
    pub prune_packable_count: u64,
    /// Garbage entries discovered (`empty` unless `verbose`).
    pub garbage: Vec<GarbageFile>,
    /// Total byte size of garbage files (`0` unless `verbose`).
    pub garbage_bytes: u64,
    /// Errors encountered while opening local pack indexes in verbose mode.
    pub pack_errors: Vec<String>,
}

/// Counts loose objects (and, when `verbose` is true, packed objects,
/// prune-packable duplicates, and garbage files) in `objects_dir`.
///
/// # Errors
///
/// Returns [`OdbError::Io`] if reading a directory that exists fails (missing
/// `objects`, fanout, or `pack` directories are treated as empty).
pub fn count_objects(
    objects_dir: &Path,
    format: ObjectFormat,
    verbose: bool,
) -> Result<ObjectCounts, OdbError> {
    let mut counts = ObjectCounts::default();
    let mut loose_oids = Vec::new();
    let rest_hex_len = format.hex_len() - 2;

    for byte in 0u16..256 {
        let dir_name = format!("{byte:02x}");
        let dir_path = objects_dir.join(&dir_name);
        let Some(entries) = read_dir_sorted(&dir_path)? else {
            continue;
        };

        for (file_name, entry_path) in entries {
            let name_bytes = file_name.as_encoded_bytes();
            let is_hex_rest =
                name_bytes.len() == rest_hex_len && name_bytes.iter().all(u8::is_ascii_hexdigit);
            if is_hex_rest {
                let meta = match fs::symlink_metadata(&entry_path) {
                    Ok(meta) => meta,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(OdbError::Io(err)),
                };
                if meta.file_type().is_file() {
                    counts.loose_count += 1;
                    counts.loose_bytes += on_disk_bytes(&meta);
                    if verbose {
                        let mut hex = Vec::with_capacity(format.hex_len());
                        hex.extend_from_slice(dir_name.as_bytes());
                        hex.extend_from_slice(name_bytes);
                        if let Ok(oid) = ObjectId::from_hex(format, &hex) {
                            loose_oids.push(oid);
                        }
                    }
                } else if verbose {
                    record_loose_garbage(&mut counts, dir_name.as_bytes(), name_bytes, &entry_path);
                }
            } else if verbose {
                record_loose_garbage(&mut counts, dir_name.as_bytes(), name_bytes, &entry_path);
            }
        }
    }

    if verbose {
        let pack_indexes = scan_pack_dir(objects_dir, format, &mut counts)?;
        for oid in &loose_oids {
            if pack_indexes.iter().any(|idx| idx.lookup(oid).is_some()) {
                counts.prune_packable_count += 1;
            }
        }
    }

    Ok(counts)
}

fn scan_pack_dir(
    objects_dir: &Path,
    format: ObjectFormat,
    counts: &mut ObjectCounts,
) -> Result<Vec<PackIndex>, OdbError> {
    let pack_dir = objects_dir.join("pack");
    let Some(entries) = read_dir_sorted(&pack_dir)? else {
        return Ok(Vec::new());
    };

    #[derive(Default)]
    struct PackGroup {
        has_pack: bool,
        has_idx: bool,
        pack_size: u64,
        idx_size: u64,
        idx_path: Option<PathBuf>,
        files: Vec<(Vec<u8>, PathBuf)>,
    }

    let mut groups: BTreeMap<Vec<u8>, PackGroup> = BTreeMap::new();

    for (file_name, entry_path) in entries {
        let name_bytes = file_name.as_encoded_bytes();
        if is_midx_file(name_bytes) {
            continue;
        }
        let mut rel = Vec::with_capacity(5 + name_bytes.len());
        rel.extend_from_slice(b"pack/");
        rel.extend_from_slice(name_bytes);

        if let Some((stem, ext)) = split_pack_extension(name_bytes) {
            let group = groups.entry(stem.to_vec()).or_default();
            let file_len = stat_len(&entry_path);
            if ext == b"pack" {
                group.has_pack = true;
                group.pack_size = file_len;
            } else if ext == b"idx" {
                group.has_idx = true;
                group.idx_size = file_len;
                group.idx_path = Some(entry_path.clone());
            }
            group.files.push((rel, entry_path));
        } else {
            record_garbage(counts, GarbageKind::GarbageFound, rel, &entry_path);
        }
    }

    let mut loaded_indexes = Vec::new();
    for group in groups.into_values() {
        match (group.has_pack, group.has_idx) {
            (true, true) => {
                let idx_path = group.idx_path.as_ref().expect("has_idx is true");
                match PackIndex::open(format, idx_path) {
                    Ok(index) => {
                        counts.pack_count += 1;
                        counts.in_pack_count += index.len() as u64;
                        counts.pack_bytes += group.pack_size + group.idx_size;
                        loaded_indexes.push(index);
                    }
                    Err(err) => {
                        counts.pack_errors.push(format!("{err}"));
                    }
                }
            }
            (true, false) => {
                for (rel, path) in group.files {
                    record_garbage(counts, GarbageKind::MissingIdx, rel, &path);
                }
            }
            (false, true) => {
                for (rel, path) in group.files {
                    record_garbage(counts, GarbageKind::MissingPack, rel, &path);
                }
            }
            (false, false) => {
                for (rel, path) in group.files {
                    record_garbage(counts, GarbageKind::MissingIdxOrPack, rel, &path);
                }
            }
        }
    }

    Ok(loaded_indexes)
}

fn is_midx_file(name: &[u8]) -> bool {
    name == b"multi-pack-index"
        || name == b"multi-pack-index.d"
        || (name.starts_with(b"multi-pack-index")
            && (name.ends_with(b".bitmap") || name.ends_with(b".rev")))
}

fn split_pack_extension(name: &[u8]) -> Option<(&[u8], &[u8])> {
    const EXTS: &[&[u8]] = &[
        b"idx",
        b"rev",
        b"pack",
        b"bitmap",
        b"keep",
        b"promisor",
        b"mtimes",
    ];
    let dot = name.iter().rposition(|&b| b == b'.')?;
    let stem = &name[..dot];
    let ext = &name[dot + 1..];
    EXTS.contains(&ext).then_some((stem, ext))
}

fn read_dir_sorted(dir: &Path) -> Result<Option<Vec<(std::ffi::OsString, PathBuf)>>, OdbError> {
    let reader = match fs::read_dir(dir) {
        Ok(reader) => reader,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(OdbError::Io(err)),
    };

    let mut items = Vec::new();
    for entry in reader {
        let entry = entry?;
        let name = entry.file_name();
        if name == OsStr::new(".") || name == OsStr::new("..") {
            continue;
        }
        items.push((name, entry.path()));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Some(items))
}

fn record_loose_garbage(counts: &mut ObjectCounts, dir: &[u8], file: &[u8], path: &Path) {
    let mut rel = Vec::with_capacity(dir.len() + 1 + file.len());
    rel.extend_from_slice(dir);
    rel.push(b'/');
    rel.extend_from_slice(file);
    record_garbage(counts, GarbageKind::GarbageFound, rel, path);
}

fn record_garbage(
    counts: &mut ObjectCounts,
    kind: GarbageKind,
    relative_path: Vec<u8>,
    path: &Path,
) {
    let size_bytes = stat_len(path);
    counts.garbage_bytes += size_bytes;
    counts.garbage.push(GarbageFile {
        kind,
        relative_path,
        size_bytes,
    });
}

fn stat_len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |meta| meta.len())
}

#[cfg(unix)]
fn on_disk_bytes(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn on_disk_bytes(meta: &fs::Metadata) -> u64 {
    meta.len()
}

#[cfg(test)]
mod tests {
    use grft_hash::ObjectFormat;

    use super::*;

    const SHA1_V2_IDX: &[u8] = include_bytes!("../testdata/sha1-v2.idx");
    const SHA1_V2_PACK: &[u8] = include_bytes!("../testdata/sha1-v2.pack");
    const SHA256_V2_IDX: &[u8] = include_bytes!("../testdata/sha256-v2.idx");
    const SHA256_V2_PACK: &[u8] = include_bytes!("../testdata/sha256-v2.pack");

    #[test]
    fn counts_empty_or_missing_objects_dir() {
        let dir = tempfile::tempdir().unwrap();
        let counts = count_objects(&dir.path().join("missing"), ObjectFormat::Sha1, true).unwrap();
        assert_eq!(counts, ObjectCounts::default());
    }

    #[test]
    fn counts_loose_packed_prune_packable_and_garbage() {
        for (format, idx_bytes, pack_bytes) in [
            (ObjectFormat::Sha1, SHA1_V2_IDX, SHA1_V2_PACK),
            (ObjectFormat::Sha256, SHA256_V2_IDX, SHA256_V2_PACK),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let obj_dir = dir.path().join("objects");
            let pack_dir = obj_dir.join("pack");
            fs::create_dir_all(&pack_dir).unwrap();

            fs::write(pack_dir.join("pack-test.idx"), idx_bytes).unwrap();
            fs::write(pack_dir.join("pack-test.pack"), pack_bytes).unwrap();
            fs::write(pack_dir.join("stray_file"), b"hello").unwrap();
            fs::write(pack_dir.join("pack-orphan.idx"), b"ab").unwrap();
            fs::write(pack_dir.join("pack-lonely.pack"), b"abc").unwrap();
            fs::write(pack_dir.join("pack-sidecar.keep"), b"abcd").unwrap();

            let index = PackIndex::parse(format, idx_bytes).unwrap();
            let packed_oid = index.entries().next().unwrap().oid;
            let packed_hex = packed_oid.to_string();
            let (fanout, rest) = packed_hex.split_at(2);
            fs::create_dir_all(obj_dir.join(fanout)).unwrap();
            fs::write(obj_dir.join(fanout).join(rest), b"loose_dup").unwrap();

            // Extra loose-only object + loose garbage.
            let extra_rest = "f".repeat(format.hex_len() - 2);
            fs::create_dir_all(obj_dir.join("00")).unwrap();
            fs::write(obj_dir.join("00").join(&extra_rest), b"loose_only").unwrap();
            fs::write(obj_dir.join("00/not_hex"), b"123456").unwrap();

            // Non-verbose ignores packs, prune-packable, and garbage.
            let quiet = count_objects(&obj_dir, format, false).unwrap();
            assert_eq!(quiet.loose_count, 2);
            assert!(quiet.loose_bytes > 0);
            assert_eq!(quiet.in_pack_count, 0);
            assert_eq!(quiet.pack_count, 0);
            assert_eq!(quiet.prune_packable_count, 0);
            assert!(quiet.garbage.is_empty());

            // Verbose reports everything.
            let verbose = count_objects(&obj_dir, format, true).unwrap();
            assert_eq!(verbose.loose_count, 2);
            assert_eq!(verbose.pack_count, 1);
            assert_eq!(verbose.in_pack_count, index.len() as u64);
            assert_eq!(
                verbose.pack_bytes,
                (idx_bytes.len() + pack_bytes.len()) as u64
            );
            assert_eq!(verbose.prune_packable_count, 1);
            assert_eq!(verbose.garbage.len(), 5);
            assert_eq!(verbose.garbage_bytes, 5 + 2 + 3 + 4 + 6);
        }
    }
}
