//! Full packfile and pack index verification (`git verify-pack` backing).

use std::collections::BTreeMap;

use grft_hash::ObjectId;
use grft_object::{
    ObjectType,
    hash_object,
};

use super::{
    PACK_HEADER_LEN,
    PackFile,
    PackIndex,
    PackIndexEntry,
    PackObjectKind,
};
use crate::{
    OdbError,
    RawObject,
};

/// IEEE 802.3 CRC32 lookup table (reflected polynomial `0xedb8_8320`).
const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// Computes the IEEE 802.3 CRC32 checksum of `bytes`.
pub(crate) fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        let idx = ((crc ^ u32::from(b)) & 0xff) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[idx];
    }
    !crc
}

/// Metadata collected for a single verified object in a packfile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VerifiedPackEntry {
    /// Object ID of the reconstructed object.
    pub oid: ObjectId,
    /// Resolved object type (`blob`, `tree`, `commit`, or `tag`).
    pub kind: ObjectType,
    /// Uncompressed size declared in the pack entry header (for delta entries,
    /// this is the delta stream size, matching `git verify-pack -v`).
    pub size: u64,
    /// Byte span occupied by this entry in the `.pack` file (`next_offset - offset`).
    pub size_in_packfile: u64,
    /// Byte offset of this entry in the `.pack` file.
    pub offset: u64,
    /// Delta chain depth (`0` for non-delta entries).
    pub depth: usize,
    /// Immediate delta base object ID when `depth > 0`.
    pub base_oid: Option<ObjectId>,
}

/// Verification summary for a packfile and its index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackVerification {
    /// Entries sorted in ascending packfile byte offset order.
    pub entries: Vec<VerifiedPackEntry>,
    /// Number of non-delta entries (`depth == 0`).
    pub non_delta_count: usize,
    /// Histogram mapping each delta chain depth (`>= 1`) to its object count.
    pub chain_histogram: BTreeMap<usize, usize>,
}

/// Verifies `pack` against `index`, checking checksums, `.idx` v2 CRC32s,
/// entry spans, delta chains, and reconstructed object hashes.
///
/// # Errors
///
/// Returns [`OdbError`] if the formats, object counts, or trailing checksums
/// mismatch, if any `.idx` v2 entry fails its CRC32 check, if any entry is
/// truncated, overlapping, or corrupt, or if any reconstructed object fails
/// hash verification or exceeds `max_object_bytes`.
pub fn verify_pack(
    pack: &PackFile,
    index: &PackIndex,
    max_object_bytes: usize,
) -> Result<PackVerification, OdbError> {
    if pack.format() != index.format() {
        return Err(OdbError::FormatMismatch {
            expected: pack.format(),
            actual: index.format(),
        });
    }

    pack.verify_checksum()?;

    if index.pack_checksum() != pack.pack_checksum() {
        return Err(OdbError::PackChecksumMismatch {
            expected: index.pack_checksum(),
            actual: pack.pack_checksum(),
        });
    }

    if index.len() != pack.object_count() as usize {
        return Err(OdbError::PackObjectCountMismatch {
            index_count: index.len(),
            pack_count: pack.object_count(),
        });
    }

    let data_end = pack.data_end() as u64;
    if index.is_empty() {
        if data_end != PACK_HEADER_LEN as u64 {
            return Err(OdbError::InvalidPackFile(
                "unexpected data in empty packfile",
            ));
        }
        return Ok(PackVerification {
            entries: Vec::new(),
            non_delta_count: 0,
            chain_histogram: BTreeMap::new(),
        });
    }

    let mut sorted: Vec<PackIndexEntry> = index.entries().collect();
    sorted.sort_by_key(|entry| entry.offset);

    if sorted[0].offset != PACK_HEADER_LEN as u64 {
        return Err(OdbError::InvalidPackOffset(sorted[0].offset));
    }

    let pack_bytes = pack.as_bytes();
    let mut entries = Vec::with_capacity(sorted.len());
    let mut non_delta_count = 0usize;
    let mut chain_histogram = BTreeMap::new();

    for (idx, entry) in sorted.iter().enumerate() {
        let next_offset = sorted.get(idx + 1).map_or(data_end, |next| next.offset);
        if entry.offset < PACK_HEADER_LEN as u64
            || entry.offset >= next_offset
            || next_offset > data_end
        {
            return Err(OdbError::InvalidPackOffset(entry.offset));
        }

        if let Some(expected_crc) = entry.crc32 {
            let entry_slice = &pack_bytes[entry.offset as usize..next_offset as usize];
            let actual_crc = crc32_ieee(entry_slice);
            if actual_crc != expected_crc {
                return Err(OdbError::PackIndexCrcMismatch {
                    oid: entry.oid,
                    offset: entry.offset,
                    expected: expected_crc,
                    actual: actual_crc,
                });
            }
        }

        let (info, span_end) = pack.entry_span_at(entry.offset, max_object_bytes)?;
        if span_end != next_offset {
            return Err(OdbError::InvalidPackFile(
                "entry compressed stream does not match next entry offset",
            ));
        }

        let object = read_entry_in_pack(pack, index, entry.offset, 0, max_object_bytes)?;
        let actual_oid = hash_object(pack.format(), object.kind, &object.data)?;
        if actual_oid != entry.oid {
            return Err(OdbError::HashMismatch {
                expected: entry.oid,
                actual: actual_oid,
            });
        }

        let (depth, base_oid) = match info.kind {
            PackObjectKind::Commit
            | PackObjectKind::Tree
            | PackObjectKind::Blob
            | PackObjectKind::Tag => (0, None),
            PackObjectKind::OfsDelta => {
                let base_offset = info.base_offset.expect("OfsDelta always has base_offset");
                let base_idx = sorted
                    .binary_search_by_key(&base_offset, |item| item.offset)
                    .map_err(|_| OdbError::InvalidPackOffset(base_offset))?;
                let immediate_base = sorted[base_idx].oid;
                let depth = depth_in_pack(pack, index, entry.offset, 0)?;
                (depth, Some(immediate_base))
            }
            PackObjectKind::RefDelta => {
                let immediate_base = info.base_oid.expect("RefDelta always has base_oid");
                let depth = depth_in_pack(pack, index, entry.offset, 0)?;
                (depth, Some(immediate_base))
            }
        };

        if depth == 0 {
            non_delta_count += 1;
        } else {
            *chain_histogram.entry(depth).or_insert(0) += 1;
        }

        entries.push(VerifiedPackEntry {
            oid: entry.oid,
            kind: object.kind,
            size: info.size,
            size_in_packfile: next_offset - entry.offset,
            offset: entry.offset,
            depth,
            base_oid,
        });
    }

    Ok(PackVerification {
        entries,
        non_delta_count,
        chain_histogram,
    })
}

fn read_entry_in_pack(
    pack: &PackFile,
    index: &PackIndex,
    offset: u64,
    depth: usize,
    max_bytes: usize,
) -> Result<RawObject, OdbError> {
    pack.read_object_at_depth(offset, max_bytes, depth, &mut |base_oid, next_depth| {
        let base_entry = index
            .lookup(base_oid)
            .ok_or(OdbError::NotFound(*base_oid))?;
        read_entry_in_pack(pack, index, base_entry.offset, next_depth, max_bytes)
    })
}

fn depth_in_pack(
    pack: &PackFile,
    index: &PackIndex,
    offset: u64,
    depth: usize,
) -> Result<usize, OdbError> {
    pack.delta_chain_depth_at_depth(offset, depth, &mut |base_oid, next_depth| {
        let base_entry = index
            .lookup(base_oid)
            .ok_or(OdbError::NotFound(*base_oid))?;
        depth_in_pack(pack, index, base_entry.offset, next_depth)
    })
}

#[cfg(test)]
mod tests {
    use grft_hash::{
        Hasher,
        ObjectFormat,
    };

    use super::*;
    use crate::DEFAULT_OBJECT_MAX_BYTES;

    const SHA1_V1_IDX: &[u8] = include_bytes!("../../testdata/sha1-v1.idx");
    const SHA1_V1_PACK: &[u8] = include_bytes!("../../testdata/sha1-v1.pack");
    const SHA1_V2_IDX: &[u8] = include_bytes!("../../testdata/sha1-v2.idx");
    const SHA1_V2_PACK: &[u8] = include_bytes!("../../testdata/sha1-v2.pack");
    const SHA256_V2_IDX: &[u8] = include_bytes!("../../testdata/sha256-v2.idx");
    const SHA256_V2_PACK: &[u8] = include_bytes!("../../testdata/sha256-v2.pack");
    const SHA256_REF_IDX: &[u8] = include_bytes!("../../testdata/sha256-ref.idx");
    const SHA256_REF_PACK: &[u8] = include_bytes!("../../testdata/sha256-ref.pack");

    #[test]
    fn crc32_matches_ieee_test_vector() {
        assert_eq!(crc32_ieee(b""), 0x0000_0000);
        assert_eq!(crc32_ieee(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn verifies_all_testdata_packs_and_indices() {
        for (format, idx_bytes, pack_bytes) in [
            (ObjectFormat::Sha1, SHA1_V1_IDX, SHA1_V1_PACK),
            (ObjectFormat::Sha1, SHA1_V2_IDX, SHA1_V2_PACK),
            (ObjectFormat::Sha256, SHA256_V2_IDX, SHA256_V2_PACK),
            (ObjectFormat::Sha256, SHA256_REF_IDX, SHA256_REF_PACK),
        ] {
            let index = PackIndex::parse(format, idx_bytes).unwrap();
            let pack = PackFile::parse(format, pack_bytes).unwrap();
            let result = verify_pack(&pack, &index, DEFAULT_OBJECT_MAX_BYTES).unwrap();
            assert_eq!(result.entries.len(), index.len());
            let total_from_hist: usize =
                result.non_delta_count + result.chain_histogram.values().sum::<usize>();
            assert_eq!(total_from_hist, result.entries.len());
            assert!(result.entries.windows(2).all(|w| w[0].offset < w[1].offset));
        }
    }

    #[test]
    fn verifies_empty_packfile() {
        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            let mut pack_bytes = Vec::new();
            pack_bytes.extend_from_slice(b"PACK");
            pack_bytes.extend_from_slice(&2u32.to_be_bytes());
            pack_bytes.extend_from_slice(&0u32.to_be_bytes());
            let mut ph = Hasher::new(format);
            ph.update(&pack_bytes);
            let pack_csum = ph.finalize().unwrap();
            pack_bytes.extend_from_slice(pack_csum.as_bytes());

            let mut idx_bytes = Vec::new();
            idx_bytes.extend_from_slice(b"\xfftOc");
            idx_bytes.extend_from_slice(&2u32.to_be_bytes());
            idx_bytes.extend_from_slice(&[0u8; 256 * 4]);
            idx_bytes.extend_from_slice(pack_csum.as_bytes());
            let mut ih = Hasher::new(format);
            ih.update(&idx_bytes);
            let idx_csum = ih.finalize().unwrap();
            idx_bytes.extend_from_slice(idx_csum.as_bytes());

            let pack = PackFile::parse(format, &pack_bytes).unwrap();
            let index = PackIndex::parse(format, &idx_bytes).unwrap();
            let verified = verify_pack(&pack, &index, DEFAULT_OBJECT_MAX_BYTES).unwrap();
            assert!(verified.entries.is_empty());
            assert_eq!(verified.non_delta_count, 0);
            assert!(verified.chain_histogram.is_empty());
        }
    }

    #[test]
    fn rejects_corrupt_crc32_in_v2_index() {
        let mut bad_idx = SHA1_V2_IDX.to_vec();
        let count = PackIndex::parse(ObjectFormat::Sha1, &bad_idx)
            .unwrap()
            .len();
        // v2 CRC table starts at 8 + 256*4 + count*20.
        let crc_start = 8 + 1024 + count * 20;
        bad_idx[crc_start] ^= 0xff;
        let hash_len = ObjectFormat::Sha1.raw_len();
        let body_len = bad_idx.len() - hash_len;
        let mut ih = Hasher::new(ObjectFormat::Sha1);
        ih.update(&bad_idx[..body_len]);
        let new_csum = ih.finalize().unwrap();
        bad_idx[body_len..].copy_from_slice(new_csum.as_bytes());

        let pack = PackFile::parse(ObjectFormat::Sha1, SHA1_V2_PACK).unwrap();
        let index = PackIndex::parse(ObjectFormat::Sha1, &bad_idx).unwrap();
        assert!(matches!(
            verify_pack(&pack, &index, DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::PackIndexCrcMismatch { .. })
        ));
    }

    #[test]
    fn rejects_mismatched_idx_and_pack_checksums() {
        let pack = PackFile::parse(ObjectFormat::Sha1, SHA1_V2_PACK).unwrap();
        let index = PackIndex::parse(ObjectFormat::Sha1, SHA1_V1_IDX).unwrap();
        assert!(matches!(
            verify_pack(&pack, &index, DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::PackChecksumMismatch { .. })
        ));
    }
}
