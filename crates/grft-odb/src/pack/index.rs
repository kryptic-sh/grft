//! Git pack index (`.idx` v1 and v2) parser and fanout-bounded lookup.

use std::cmp::Ordering;
use std::path::Path;
use std::sync::Arc;

use grft_hash::{
    Hasher,
    ObjectFormat,
    ObjectId,
    ShortId,
};

use crate::OdbError;

const V2_MAGIC: &[u8; 4] = b"\xfftOc";
const FANOUT_ENTRIES: usize = 256;
const FANOUT_LEN: usize = FANOUT_ENTRIES * 4;
const V2_HEADER_LEN: usize = 8;

/// One object entry stored in a [`PackIndex`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PackIndexEntry {
    /// The object ID of the packed object.
    pub oid: ObjectId,
    /// The byte offset of the entry within the corresponding `.pack` file.
    pub offset: u64,
    /// The CRC32 checksum of the packed entry (present in `.idx` v2, `None` in v1).
    pub crc32: Option<u32>,
}

/// A validated git pack index (`.idx` v1 or v2) in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackIndex {
    format: ObjectFormat,
    version: u32,
    count: usize,
    fanout: [u32; FANOUT_ENTRIES],
    oids_offset: usize,
    crcs_offset: usize,
    offsets32_offset: usize,
    large_offsets_offset: usize,
    pack_checksum: ObjectId,
    index_checksum: ObjectId,
    data: Arc<[u8]>,
}

struct ParsedLayout {
    version: u32,
    count: usize,
    fanout: [u32; FANOUT_ENTRIES],
    oids_offset: usize,
    crcs_offset: usize,
    offsets32_offset: usize,
    large_offsets_offset: usize,
    pack_checksum: ObjectId,
    index_checksum: ObjectId,
}

impl PackIndex {
    /// Opens and parses a `.idx` file from disk.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::Io`] if reading the file fails, or a pack index
    /// validation error if the file is malformed or its checksum does not match.
    pub fn open(format: ObjectFormat, path: impl AsRef<Path>) -> Result<Self, OdbError> {
        let bytes = std::fs::read(path.as_ref())?;
        let layout = validate_index(format, &bytes)?;
        Ok(Self::from_layout(format, layout, Arc::from(bytes)))
    }

    /// Parses and validates a `.idx` file from an in-memory byte slice.
    ///
    /// Validates the magic/version, fanout monotonicity, exact table lengths,
    /// trailing index checksum, OID ordering, and 64-bit offset indices before
    /// retaining the bytes.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if the index header, tables, ordering, or checksum
    /// are invalid.
    pub fn parse(format: ObjectFormat, data: &[u8]) -> Result<Self, OdbError> {
        let layout = validate_index(format, data)?;
        Ok(Self::from_layout(format, layout, Arc::from(data)))
    }

    const fn from_layout(format: ObjectFormat, layout: ParsedLayout, data: Arc<[u8]>) -> Self {
        Self {
            format,
            version: layout.version,
            count: layout.count,
            fanout: layout.fanout,
            oids_offset: layout.oids_offset,
            crcs_offset: layout.crcs_offset,
            offsets32_offset: layout.offsets32_offset,
            large_offsets_offset: layout.large_offsets_offset,
            pack_checksum: layout.pack_checksum,
            index_checksum: layout.index_checksum,
            data,
        }
    }

    /// The index format version (`1` or `2`).
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// The hash format used by this index.
    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    /// The number of objects indexed by this file.
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Whether this index contains zero objects.
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The packfile checksum recorded in the index trailer.
    pub const fn pack_checksum(&self) -> ObjectId {
        self.pack_checksum
    }

    /// The trailing checksum of this index file.
    pub const fn index_checksum(&self) -> ObjectId {
        self.index_checksum
    }

    /// Looks up `oid` using fanout-bounded binary search.
    ///
    /// Returns `None` if `oid` is not in this index or has a different
    /// [`ObjectFormat`].
    pub fn lookup(&self, oid: &ObjectId) -> Option<PackIndexEntry> {
        if oid.format() != self.format {
            return None;
        }
        let target = oid.as_bytes();
        let (mut lo, mut hi) = self.bucket_bounds(target[0]);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.oid_bytes_at(mid).cmp(target) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return Some(self.entry_at(mid)),
            }
        }
        None
    }

    /// Returns all object IDs in this index matching `prefix` using the
    /// fanout bucket for [`ShortId::prefix_byte`] and binary search.
    pub fn prefix_matches(&self, prefix: &ShortId) -> Vec<ObjectId> {
        if prefix.format() != self.format {
            return Vec::new();
        }
        let (lo, hi) = self.bucket_bounds(prefix.prefix_byte());
        if lo >= hi {
            return Vec::new();
        }
        let target_min = prefix.as_padded_bytes();
        let mut start = lo;
        let mut end = hi;
        while start < end {
            let mid = start + (end - start) / 2;
            if self.oid_bytes_at(mid) < target_min {
                start = mid + 1;
            } else {
                end = mid;
            }
        }

        let mut matches = Vec::new();
        for idx in start..hi {
            let raw = self.oid_bytes_at(idx);
            if !prefix.matches_raw(raw) {
                break;
            }
            let oid = ObjectId::from_bytes(self.format, raw)
                .expect("pack index OID length validated during parse");
            matches.push(oid);
        }
        matches
    }

    /// Iterates over all object IDs in the fanout bucket for `first_byte`.
    pub(crate) fn bucket_oids(&self, first_byte: u8) -> impl Iterator<Item = ObjectId> + '_ {
        let (lo, hi) = self.bucket_bounds(first_byte);
        (lo..hi).map(|idx| {
            ObjectId::from_bytes(self.format, self.oid_bytes_at(idx))
                .expect("pack index OID length validated during parse")
        })
    }

    fn bucket_bounds(&self, first_byte: u8) -> (usize, usize) {
        let bucket = usize::from(first_byte);
        let lo = if bucket == 0 {
            0
        } else {
            self.fanout[bucket - 1] as usize
        };
        let hi = self.fanout[bucket] as usize;
        (lo, hi)
    }

    /// Iterates over all entries in sorted OID order.
    pub fn entries(&self) -> impl Iterator<Item = PackIndexEntry> + '_ {
        (0..self.count).map(|idx| self.entry_at(idx))
    }

    fn oid_bytes_at(&self, idx: usize) -> &[u8] {
        let hash_len = self.format.raw_len();
        if self.version == 1 {
            let off = self.oids_offset + idx * (4 + hash_len) + 4;
            &self.data[off..off + hash_len]
        } else {
            let off = self.oids_offset + idx * hash_len;
            &self.data[off..off + hash_len]
        }
    }

    fn entry_at(&self, idx: usize) -> PackIndexEntry {
        let hash_len = self.format.raw_len();
        if self.version == 1 {
            let off = self.oids_offset + idx * (4 + hash_len);
            let offset = u64::from(read_be_u32(&self.data, off));
            let oid = ObjectId::from_bytes(self.format, &self.data[off + 4..off + 4 + hash_len])
                .expect("v1 OID length validated during parse");
            PackIndexEntry {
                oid,
                offset,
                crc32: None,
            }
        } else {
            let oid_off = self.oids_offset + idx * hash_len;
            let oid = ObjectId::from_bytes(self.format, &self.data[oid_off..oid_off + hash_len])
                .expect("v2 OID length validated during parse");
            let crc_off = self.crcs_offset + idx * 4;
            let crc32 = Some(read_be_u32(&self.data, crc_off));
            let off32_off = self.offsets32_offset + idx * 4;
            let raw_off = read_be_u32(&self.data, off32_off);
            let offset = if raw_off & 0x8000_0000 != 0 {
                let large_idx = (raw_off & 0x7fff_ffff) as usize;
                read_be_u64(&self.data, self.large_offsets_offset + large_idx * 8)
            } else {
                u64::from(raw_off)
            };
            PackIndexEntry { oid, offset, crc32 }
        }
    }
}

fn validate_index(format: ObjectFormat, data: &[u8]) -> Result<ParsedLayout, OdbError> {
    if data.len() < 4 {
        return Err(OdbError::InvalidPackIndex("truncated header"));
    }
    if &data[..4] == V2_MAGIC {
        if data.len() < V2_HEADER_LEN {
            return Err(OdbError::InvalidPackIndex("truncated v2 header"));
        }
        let version = read_be_u32(data, 4);
        if version != 2 {
            return Err(OdbError::UnsupportedPackIndexVersion(version));
        }
        return validate_v2(format, data);
    }
    if format != ObjectFormat::Sha1 {
        return Err(OdbError::UnsupportedPackIndexV1Format);
    }
    validate_v1(data)
}

fn validate_v1(data: &[u8]) -> Result<ParsedLayout, OdbError> {
    let format = ObjectFormat::Sha1;
    let hash_len = format.raw_len();
    let entry_len = 4 + hash_len;
    let trailer_len = hash_len * 2;
    let min_len = FANOUT_LEN + trailer_len;
    if data.len() < min_len {
        return Err(OdbError::InvalidPackIndex("truncated v1 index"));
    }

    let fanout = parse_fanout(data, 0)?;
    let count = usize::try_from(fanout[FANOUT_ENTRIES - 1])
        .map_err(|_| OdbError::InvalidPackIndex("object count exceeds addressable memory"))?;
    let entries_len = count
        .checked_mul(entry_len)
        .ok_or(OdbError::InvalidPackIndex("entry table size overflow"))?;
    let expected_len = FANOUT_LEN
        .checked_add(entries_len)
        .and_then(|n| n.checked_add(trailer_len))
        .ok_or(OdbError::InvalidPackIndex("index size overflow"))?;
    if data.len() != expected_len {
        return Err(OdbError::InvalidPackIndex("unexpected file length"));
    }

    let (pack_checksum, index_checksum) = verify_trailer(format, data)?;
    validate_sorted_oids(&fanout, count, |idx| {
        let oid_off = FANOUT_LEN + idx * entry_len + 4;
        &data[oid_off..oid_off + hash_len]
    })?;

    Ok(ParsedLayout {
        version: 1,
        count,
        fanout,
        oids_offset: FANOUT_LEN,
        crcs_offset: 0,
        offsets32_offset: 0,
        large_offsets_offset: 0,
        pack_checksum,
        index_checksum,
    })
}

fn validate_v2(format: ObjectFormat, data: &[u8]) -> Result<ParsedLayout, OdbError> {
    let hash_len = format.raw_len();
    let trailer_len = hash_len * 2;
    let min_header_len = V2_HEADER_LEN + FANOUT_LEN + trailer_len;
    if data.len() < min_header_len {
        return Err(OdbError::InvalidPackIndex("truncated v2 index"));
    }

    let fanout = parse_fanout(data, V2_HEADER_LEN)?;
    let count = usize::try_from(fanout[FANOUT_ENTRIES - 1])
        .map_err(|_| OdbError::InvalidPackIndex("object count exceeds addressable memory"))?;

    let oids_offset = V2_HEADER_LEN + FANOUT_LEN;
    let oids_len = count
        .checked_mul(hash_len)
        .ok_or(OdbError::InvalidPackIndex("OID table size overflow"))?;
    let crcs_offset = oids_offset
        .checked_add(oids_len)
        .ok_or(OdbError::InvalidPackIndex("index table size overflow"))?;
    let crcs_len = count
        .checked_mul(4)
        .ok_or(OdbError::InvalidPackIndex("CRC table size overflow"))?;
    let offsets32_offset = crcs_offset
        .checked_add(crcs_len)
        .ok_or(OdbError::InvalidPackIndex("index table size overflow"))?;
    let large_offsets_offset = offsets32_offset
        .checked_add(crcs_len)
        .ok_or(OdbError::InvalidPackIndex("index table size overflow"))?;
    let min_total = large_offsets_offset
        .checked_add(trailer_len)
        .ok_or(OdbError::InvalidPackIndex("index size overflow"))?;

    if data.len() < min_total || !(data.len() - min_total).is_multiple_of(8) {
        return Err(OdbError::InvalidPackIndex("unexpected file length"));
    }
    let large_count = (data.len() - min_total) / 8;

    let (pack_checksum, index_checksum) = verify_trailer(format, data)?;
    validate_sorted_oids(&fanout, count, |idx| {
        let oid_off = oids_offset + idx * hash_len;
        &data[oid_off..oid_off + hash_len]
    })?;

    for idx in 0..count {
        let raw = read_be_u32(data, offsets32_offset + idx * 4);
        if raw & 0x8000_0000 != 0 {
            let large_idx = (raw & 0x7fff_ffff) as usize;
            if large_idx >= large_count {
                return Err(OdbError::InvalidPackIndex(
                    "large offset index out of bounds",
                ));
            }
        }
    }

    Ok(ParsedLayout {
        version: 2,
        count,
        fanout,
        oids_offset,
        crcs_offset,
        offsets32_offset,
        large_offsets_offset,
        pack_checksum,
        index_checksum,
    })
}

fn parse_fanout(data: &[u8], offset: usize) -> Result<[u32; FANOUT_ENTRIES], OdbError> {
    let mut fanout = [0u32; FANOUT_ENTRIES];
    let mut prev = 0u32;
    for (idx, slot) in fanout.iter_mut().enumerate() {
        let val = read_be_u32(data, offset + idx * 4);
        if val < prev {
            return Err(OdbError::InvalidPackIndex("non-monotonic fanout table"));
        }
        *slot = val;
        prev = val;
    }
    Ok(fanout)
}

fn verify_trailer(format: ObjectFormat, data: &[u8]) -> Result<(ObjectId, ObjectId), OdbError> {
    let hash_len = format.raw_len();
    let idx_csum_off = data.len() - hash_len;
    let pack_csum_off = idx_csum_off - hash_len;

    let pack_checksum = ObjectId::from_bytes(format, &data[pack_csum_off..idx_csum_off])
        .expect("trailer slice matches format raw_len");
    let expected = ObjectId::from_bytes(format, &data[idx_csum_off..])
        .expect("trailer slice matches format raw_len");

    let mut hasher = Hasher::new(format);
    hasher.update(&data[..idx_csum_off]);
    let actual = hasher.finalize()?;
    if actual != expected {
        return Err(OdbError::PackIndexChecksumMismatch { expected, actual });
    }
    Ok((pack_checksum, expected))
}

fn validate_sorted_oids<'a>(
    fanout: &[u32; FANOUT_ENTRIES],
    count: usize,
    oid_at: impl Fn(usize) -> &'a [u8],
) -> Result<(), OdbError> {
    let mut prev_oid: Option<&'a [u8]> = None;
    let mut bucket_start = 0usize;
    for (bucket, &bucket_end_u32) in fanout.iter().enumerate() {
        let bucket_end = bucket_end_u32 as usize;
        if bucket_end > count {
            return Err(OdbError::InvalidPackIndex("fanout entry exceeds count"));
        }
        for idx in bucket_start..bucket_end {
            let oid_bytes = oid_at(idx);
            if usize::from(oid_bytes[0]) != bucket {
                return Err(OdbError::InvalidPackIndex(
                    "fanout table does not match object IDs",
                ));
            }
            if let Some(prev) = prev_oid
                && prev >= oid_bytes
            {
                return Err(OdbError::InvalidPackIndex(
                    "object IDs are not strictly sorted",
                ));
            }
            prev_oid = Some(oid_bytes);
        }
        bucket_start = bucket_end;
    }
    Ok(())
}

fn read_be_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn read_be_u64(data: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
        data[offset + 4],
        data[offset + 5],
        data[offset + 6],
        data[offset + 7],
    ])
}

#[cfg(test)]
mod tests {
    use grft_hash::{
        Hasher,
        ObjectFormat,
        ObjectId,
        ShortId,
    };

    use super::{
        PackIndex,
        PackIndexEntry,
    };
    use crate::OdbError;

    const SHA1_V1_IDX: &[u8] = include_bytes!("../../testdata/sha1-v1.idx");
    const SHA1_V2_IDX: &[u8] = include_bytes!("../../testdata/sha1-v2.idx");
    const SHA256_V2_IDX: &[u8] = include_bytes!("../../testdata/sha256-v2.idx");

    fn finalize_with_checksum(format: ObjectFormat, mut body: Vec<u8>) -> Vec<u8> {
        let mut hasher = Hasher::new(format);
        hasher.update(&body);
        let csum = hasher.finalize().unwrap();
        body.extend_from_slice(csum.as_bytes());
        body
    }

    fn build_synthetic_v2(
        format: ObjectFormat,
        entries: &[([u8; 32], u32, u64)],
        large_offsets: &[u64],
    ) -> Vec<u8> {
        let hash_len = format.raw_len();
        let mut out = Vec::new();
        out.extend_from_slice(b"\xfftOc");
        out.extend_from_slice(&2u32.to_be_bytes());

        let mut fanout = [0u32; 256];
        for (raw, _, _) in entries {
            for slot in &mut fanout[usize::from(raw[0])..] {
                *slot += 1;
            }
        }
        for count in fanout {
            out.extend_from_slice(&count.to_be_bytes());
        }
        for (raw, _, _) in entries {
            out.extend_from_slice(&raw[..hash_len]);
        }
        for (_, crc, _) in entries {
            out.extend_from_slice(&crc.to_be_bytes());
        }
        for (_, _, off) in entries {
            if *off > 0x7fff_ffff {
                let large_idx = large_offsets.iter().position(|x| x == off).unwrap() as u32;
                out.extend_from_slice(&(0x8000_0000 | large_idx).to_be_bytes());
            } else {
                out.extend_from_slice(&(*off as u32).to_be_bytes());
            }
        }
        for large in large_offsets {
            out.extend_from_slice(&large.to_be_bytes());
        }
        out.extend(std::iter::repeat_n(0xaa, hash_len));
        finalize_with_checksum(format, out)
    }

    #[test]
    fn parses_real_git_v1_and_v2_indexes_in_both_formats() {
        let v1 = PackIndex::parse(ObjectFormat::Sha1, SHA1_V1_IDX).unwrap();
        assert_eq!(v1.version(), 1);
        assert_eq!(v1.format(), ObjectFormat::Sha1);
        assert_eq!(v1.len(), 6);
        assert!(!v1.is_empty());

        let entries_v1: Vec<_> = v1.entries().collect();
        assert_eq!(entries_v1.len(), 6);
        for entry in &entries_v1 {
            assert!(entry.crc32.is_none());
            assert_eq!(v1.lookup(&entry.oid), Some(*entry));
        }
        assert!(v1.lookup(&ObjectFormat::Sha1.null_id()).is_none());
        assert!(v1.lookup(&ObjectFormat::Sha256.null_id()).is_none());

        let v2_sha1 = PackIndex::parse(ObjectFormat::Sha1, SHA1_V2_IDX).unwrap();
        assert_eq!(v2_sha1.version(), 2);
        assert_eq!(v2_sha1.len(), 6);
        for entry in v2_sha1.entries() {
            assert!(entry.crc32.is_some());
            assert_eq!(v2_sha1.lookup(&entry.oid), Some(entry));
        }

        let v2_sha256 = PackIndex::parse(ObjectFormat::Sha256, SHA256_V2_IDX).unwrap();
        assert_eq!(v2_sha256.version(), 2);
        assert_eq!(v2_sha256.format(), ObjectFormat::Sha256);
        assert_eq!(v2_sha256.len(), 6);
        for entry in v2_sha256.entries() {
            assert!(entry.crc32.is_some());
            assert_eq!(v2_sha256.lookup(&entry.oid), Some(entry));
        }
    }

    #[test]
    fn v1_index_is_rejected_for_sha256() {
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha256, SHA1_V1_IDX),
            Err(OdbError::UnsupportedPackIndexV1Format)
        ));
    }

    #[test]
    fn empty_v1_and_v2_indexes_parse_cleanly() {
        let mut v1_body = vec![0u8; 256 * 4 + 20];
        v1_body[256 * 4..].fill(0x11);
        let v1_raw = finalize_with_checksum(ObjectFormat::Sha1, v1_body);
        let v1 = PackIndex::parse(ObjectFormat::Sha1, &v1_raw).unwrap();
        assert_eq!(v1.version(), 1);
        assert!(v1.is_empty());
        assert_eq!(v1.len(), 0);
        assert_eq!(v1.entries().count(), 0);

        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            let v2_raw = build_synthetic_v2(format, &[], &[]);
            let v2 = PackIndex::parse(format, &v2_raw).unwrap();
            assert_eq!(v2.version(), 2);
            assert!(v2.is_empty());
            assert_eq!(v2.len(), 0);
            assert!(v2.lookup(&format.null_id()).is_none());
        }
    }

    #[test]
    fn resolves_64_bit_large_offsets_in_v2() {
        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            let mut oid_a = [0u8; 32];
            oid_a[0] = 0x10;
            let mut oid_b = [0u8; 32];
            oid_b[0] = 0x80;
            let large_off = 0x0000_0001_2345_6789u64;
            let raw = build_synthetic_v2(
                format,
                &[(oid_a, 0x1122_3344, 12), (oid_b, 0x5566_7788, large_off)],
                &[large_off],
            );
            let idx = PackIndex::parse(format, &raw).unwrap();
            let oid_b_id = ObjectId::from_bytes(format, &oid_b[..format.raw_len()]).unwrap();
            assert_eq!(
                idx.lookup(&oid_b_id),
                Some(PackIndexEntry {
                    oid: oid_b_id,
                    offset: large_off,
                    crc32: Some(0x5566_7788),
                })
            );
        }
    }

    #[test]
    fn rejects_corrupt_or_malformed_indexes() {
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, b"abc"),
            Err(OdbError::InvalidPackIndex(_))
        ));

        let mut bad_ver = SHA1_V2_IDX.to_vec();
        bad_ver[7] = 3;
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, &bad_ver),
            Err(OdbError::UnsupportedPackIndexVersion(3))
        ));
        bad_ver[7] = 1;
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, &bad_ver),
            Err(OdbError::UnsupportedPackIndexVersion(1))
        ));

        // Corrupt checksum.
        let mut bad_csum = SHA1_V2_IDX.to_vec();
        *bad_csum.last_mut().unwrap() ^= 0xff;
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, &bad_csum),
            Err(OdbError::PackIndexChecksumMismatch { .. })
        ));

        // Non-monotonic fanout (re-signed).
        let mut body = SHA1_V2_IDX[..SHA1_V2_IDX.len() - 20].to_vec();
        body[8 + 4] = 99;
        let bad_fanout = finalize_with_checksum(ObjectFormat::Sha1, body);
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, &bad_fanout),
            Err(OdbError::InvalidPackIndex("non-monotonic fanout table"))
        ));

        // Unsorted OIDs within same fanout bucket (re-signed).
        let mut oid_a = [0u8; 32];
        oid_a[0] = 0x20;
        oid_a[1] = 0x02;
        let mut oid_b = [0u8; 32];
        oid_b[0] = 0x20;
        oid_b[1] = 0x01;
        let unsorted =
            build_synthetic_v2(ObjectFormat::Sha1, &[(oid_a, 1, 12), (oid_b, 2, 24)], &[]);
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, &unsorted),
            Err(OdbError::InvalidPackIndex(
                "object IDs are not strictly sorted"
            ))
        ));

        // Out-of-bounds large offset index (re-signed).
        let mut bad_large_body = build_synthetic_v2(
            ObjectFormat::Sha1,
            &[(oid_b, 1, 0x0000_0001_0000_0000)],
            &[0x0000_0001_0000_0000],
        );
        let len = bad_large_body.len();
        bad_large_body.truncate(len - 20);
        // Set large_idx = 1 when only 1 entry exists (valid index 0 only).
        let off32_pos = 8 + 1024 + 20 + 4;
        bad_large_body[off32_pos..off32_pos + 4].copy_from_slice(&0x8000_0001u32.to_be_bytes());
        let bad_large = finalize_with_checksum(ObjectFormat::Sha1, bad_large_body);
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, &bad_large),
            Err(OdbError::InvalidPackIndex(
                "large offset index out of bounds"
            ))
        ));

        // Truncated / trailing length.
        let mut too_long = SHA1_V2_IDX.to_vec();
        too_long.push(0);
        assert!(matches!(
            PackIndex::parse(ObjectFormat::Sha1, &too_long),
            Err(OdbError::InvalidPackIndex("unexpected file length"))
        ));
    }

    #[test]
    fn prefix_matches_handles_empty_buckets_odd_prefixes_boundaries_and_format_mismatch() {
        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            let mut oid_before = [0u8; 32];
            oid_before[0] = 0xab;
            oid_before[1] = 0x10;
            oid_before[2] = 0xff;

            let mut oid_match1 = [0u8; 32];
            oid_match1[0] = 0xab;
            oid_match1[1] = 0x12;
            oid_match1[2] = 0x30;

            let mut oid_match2 = [0u8; 32];
            oid_match2[0] = 0xab;
            oid_match2[1] = 0x12;
            oid_match2[2] = 0x3f;

            let mut oid_after = [0u8; 32];
            oid_after[0] = 0xab;
            oid_after[1] = 0x12;
            oid_after[2] = 0x40;

            let raw = build_synthetic_v2(
                format,
                &[
                    (oid_before, 1, 12),
                    (oid_match1, 2, 24),
                    (oid_match2, 3, 36),
                    (oid_after, 4, 48),
                ],
                &[],
            );
            let idx = PackIndex::parse(format, &raw).unwrap();

            // Empty fanout bucket returns no matches.
            let empty_bucket = ShortId::from_hex(format, b"0011").unwrap();
            assert!(idx.prefix_matches(&empty_bucket).is_empty());

            // Odd-length prefix `ab123` matches both `oid_match1` and `oid_match2`,
            // excluding `oid_before` (`ab10f`) and `oid_after` (`ab124`).
            let odd_prefix = ShortId::from_hex(format, b"ab123").unwrap();
            let id1 = ObjectId::from_bytes(format, &oid_match1[..format.raw_len()]).unwrap();
            let id2 = ObjectId::from_bytes(format, &oid_match2[..format.raw_len()]).unwrap();
            assert_eq!(idx.prefix_matches(&odd_prefix), vec![id1, id2]);

            // Exact boundary non-match in non-empty bucket.
            let no_match = ShortId::from_hex(format, b"ab125").unwrap();
            assert!(idx.prefix_matches(&no_match).is_empty());

            // Cross-format prefix returns no matches.
            let other_format = match format {
                ObjectFormat::Sha1 => ObjectFormat::Sha256,
                ObjectFormat::Sha256 => ObjectFormat::Sha1,
            };
            let wrong_fmt = ShortId::from_hex(other_format, b"ab123").unwrap();
            assert!(idx.prefix_matches(&wrong_fmt).is_empty());
        }
    }
}
