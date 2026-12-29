//! Git multi-pack-index (`pack/multi-pack-index`) parser and lookup.

use std::path::Path;
use std::sync::Arc;

use grft_hash::{
    ObjectFormat,
    ObjectId,
    ShortId,
};

use crate::OdbError;
use crate::chunk::{
    FANOUT_BYTES,
    FANOUT_ENTRIES,
    bucket_bounds,
    compute_trailing_checksum,
    find_chunk,
    lookup_oid_index,
    parse_chunk_toc,
    parse_fanout,
    read_be_u32,
    read_be_u64,
    validate_sorted_oids,
};

const MIDX_MAGIC: &[u8; 4] = b"MIDX";
const MIDX_HEADER_LEN: usize = 12;

/// One object entry stored in a [`MultiPackIndex`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MidxEntry {
    /// The object ID of the indexed object.
    pub oid: ObjectId,
    /// Zero-based index into [`MultiPackIndex::pack_names`].
    pub pack_index: u32,
    /// Byte offset of the object within the packfile at `pack_index`.
    pub offset: u64,
}

/// A validated git `multi-pack-index` (`MIDX`) in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiPackIndex {
    format: ObjectFormat,
    version: u8,
    pack_names: Vec<Vec<u8>>,
    count: usize,
    fanout: [u32; FANOUT_ENTRIES],
    oids_offset: usize,
    ooff_offset: usize,
    loff_offset: Option<usize>,
    checksum: ObjectId,
    data: Arc<[u8]>,
}

struct ParsedMidx {
    version: u8,
    pack_names: Vec<Vec<u8>>,
    count: usize,
    fanout: [u32; FANOUT_ENTRIES],
    oids_offset: usize,
    ooff_offset: usize,
    loff_offset: Option<usize>,
    checksum: ObjectId,
}

impl MultiPackIndex {
    /// Opens and parses a `multi-pack-index` file from disk.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::Io`] if reading fails, or [`OdbError`] if the MIDX
    /// header, chunks, ordering, or checksum are invalid.
    pub fn open(format: ObjectFormat, path: impl AsRef<Path>) -> Result<Self, OdbError> {
        let bytes = std::fs::read(path.as_ref())?;
        let parsed = validate_midx(format, &bytes)?;
        Ok(Self::from_parsed(format, parsed, Arc::from(bytes)))
    }

    /// Parses and validates a `multi-pack-index` from an in-memory byte slice.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if the MIDX header, chunk table, pack names,
    /// fanout/OID tables, offsets, or trailing checksum are invalid.
    pub fn parse(format: ObjectFormat, data: &[u8]) -> Result<Self, OdbError> {
        let parsed = validate_midx(format, data)?;
        Ok(Self::from_parsed(format, parsed, Arc::from(data)))
    }

    fn from_parsed(format: ObjectFormat, parsed: ParsedMidx, data: Arc<[u8]>) -> Self {
        Self {
            format,
            version: parsed.version,
            pack_names: parsed.pack_names,
            count: parsed.count,
            fanout: parsed.fanout,
            oids_offset: parsed.oids_offset,
            ooff_offset: parsed.ooff_offset,
            loff_offset: parsed.loff_offset,
            checksum: parsed.checksum,
            data,
        }
    }

    /// The hash format used by this multi-pack-index.
    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    /// The MIDX format version (`1` or `2`).
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// The pack index filenames listed in `PNAM`, ordered by `pack_index`.
    pub fn pack_names(&self) -> &[Vec<u8>] {
        &self.pack_names
    }

    /// The total number of unique objects indexed by this MIDX.
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Whether this MIDX indexes zero objects.
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The trailing checksum recorded at the end of this MIDX file.
    pub const fn checksum(&self) -> ObjectId {
        self.checksum
    }

    /// Looks up `oid` using the `OIDF` fanout table and binary search over
    /// `OIDL`.
    ///
    /// Returns `None` if `oid` is absent or uses a different [`ObjectFormat`].
    pub fn lookup(&self, oid: &ObjectId) -> Option<MidxEntry> {
        if oid.format() != self.format {
            return None;
        }
        let idx = lookup_oid_index(
            &self.data,
            self.oids_offset,
            self.format.raw_len(),
            &self.fanout,
            oid.as_bytes(),
        )?;
        Some(self.entry_at(idx))
    }

    /// Returns all object IDs in this MIDX matching `prefix`.
    pub fn prefix_matches(&self, prefix: &ShortId) -> Vec<ObjectId> {
        if prefix.format() != self.format {
            return Vec::new();
        }
        let (lo, hi) = bucket_bounds(&self.fanout, prefix.prefix_byte());
        if lo >= hi {
            return Vec::new();
        }
        let hash_len = self.format.raw_len();
        let target_min = prefix.as_padded_bytes();
        let mut start = lo;
        let mut end = hi;
        while start < end {
            let mid = start + (end - start) / 2;
            let off = self.oids_offset + mid * hash_len;
            if &self.data[off..off + hash_len] < target_min {
                start = mid + 1;
            } else {
                end = mid;
            }
        }

        let mut matches = Vec::new();
        for idx in start..hi {
            let off = self.oids_offset + idx * hash_len;
            let raw = &self.data[off..off + hash_len];
            if !prefix.matches_raw(raw) {
                break;
            }
            let oid = ObjectId::from_bytes(self.format, raw)
                .expect("MIDX OID length validated during parse");
            matches.push(oid);
        }
        matches
    }

    /// Iterates over all object IDs in the fanout bucket for `first_byte`.
    pub(crate) fn bucket_oids(&self, first_byte: u8) -> impl Iterator<Item = ObjectId> + '_ {
        let (lo, hi) = bucket_bounds(&self.fanout, first_byte);
        let hash_len = self.format.raw_len();
        (lo..hi).map(move |idx| {
            let off = self.oids_offset + idx * hash_len;
            ObjectId::from_bytes(self.format, &self.data[off..off + hash_len])
                .expect("MIDX OID length validated during parse")
        })
    }

    /// Iterates over all entries in sorted OID order.
    pub fn entries(&self) -> impl Iterator<Item = MidxEntry> + '_ {
        (0..self.count).map(|idx| self.entry_at(idx))
    }

    fn entry_at(&self, idx: usize) -> MidxEntry {
        let hash_len = self.format.raw_len();
        let oid_off = self.oids_offset + idx * hash_len;
        let oid = ObjectId::from_bytes(self.format, &self.data[oid_off..oid_off + hash_len])
            .expect("MIDX OID length validated during parse");
        let ooff_pos = self.ooff_offset + idx * 8;
        let pack_index = read_be_u32(&self.data, ooff_pos);
        let raw_off = read_be_u32(&self.data, ooff_pos + 4);
        let offset = match self.loff_offset {
            Some(loff_base) if raw_off & 0x8000_0000 != 0 => {
                let large_idx = (raw_off & 0x7fff_ffff) as usize;
                read_be_u64(&self.data, loff_base + large_idx * 8)
            }
            _ => u64::from(raw_off),
        };
        MidxEntry {
            oid,
            pack_index,
            offset,
        }
    }
}

fn validate_midx(format: ObjectFormat, data: &[u8]) -> Result<ParsedMidx, OdbError> {
    let hash_len = format.raw_len();
    let min_len = MIDX_HEADER_LEN + 12 + hash_len;
    if data.len() < min_len {
        return Err(OdbError::InvalidMidx("truncated multi-pack-index header"));
    }
    if &data[..4] != MIDX_MAGIC {
        return Err(OdbError::InvalidMidx("invalid MIDX signature"));
    }
    let version = data[4];
    if !matches!(version, 1 | 2) {
        return Err(OdbError::UnsupportedMidxVersion(version));
    }
    let hash_version = data[5];
    let expected_hash_version = match format {
        ObjectFormat::Sha1 => 1,
        ObjectFormat::Sha256 => 2,
    };
    if hash_version != expected_hash_version {
        return Err(OdbError::MidxHashMismatch(hash_version));
    }

    let chunk_count = usize::from(data[6]);
    let base_midx_count = data[7];
    if base_midx_count != 0 {
        return Err(OdbError::InvalidMidx(
            "non-zero base multi-pack-index count is not supported",
        ));
    }
    let pack_count = read_be_u32(data, 8);

    let (body_end, expected, actual) = compute_trailing_checksum(format, data)?;
    if actual != expected {
        return Err(OdbError::MidxChecksumMismatch { expected, actual });
    }

    let chunks = parse_chunk_toc(data, MIDX_HEADER_LEN, chunk_count, body_end)
        .map_err(OdbError::InvalidMidx)?;

    let pnam =
        find_chunk(&chunks, b"PNAM").ok_or(OdbError::InvalidMidx("missing required PNAM chunk"))?;
    let oidf =
        find_chunk(&chunks, b"OIDF").ok_or(OdbError::InvalidMidx("missing required OIDF chunk"))?;
    let oidl =
        find_chunk(&chunks, b"OIDL").ok_or(OdbError::InvalidMidx("missing required OIDL chunk"))?;
    let ooff =
        find_chunk(&chunks, b"OOFF").ok_or(OdbError::InvalidMidx("missing required OOFF chunk"))?;
    let loff = find_chunk(&chunks, b"LOFF");

    let pack_names = parse_pnam(&data[pnam.start..pnam.end], pack_count, version)?;

    if oidf.end - oidf.start != FANOUT_BYTES {
        return Err(OdbError::InvalidMidx("invalid OIDF chunk size"));
    }
    let fanout = parse_fanout(data, oidf.start).map_err(OdbError::InvalidMidx)?;
    let count = usize::try_from(fanout[FANOUT_ENTRIES - 1])
        .map_err(|_| OdbError::InvalidMidx("object count exceeds addressable memory"))?;

    let expected_oidl_len = count
        .checked_mul(hash_len)
        .ok_or(OdbError::InvalidMidx("OIDL chunk size overflow"))?;
    if oidl.end - oidl.start != expected_oidl_len {
        return Err(OdbError::InvalidMidx("OIDL chunk length mismatch"));
    }
    validate_sorted_oids(data, oidl.start, hash_len, &fanout).map_err(OdbError::InvalidMidx)?;

    let expected_ooff_len = count
        .checked_mul(8)
        .ok_or(OdbError::InvalidMidx("OOFF chunk size overflow"))?;
    if ooff.end - ooff.start != expected_ooff_len {
        return Err(OdbError::InvalidMidx("OOFF chunk length mismatch"));
    }

    let loff_offset = match loff {
        Some(span) => {
            let loff_len = span.end - span.start;
            if !loff_len.is_multiple_of(8) {
                return Err(OdbError::InvalidMidx("LOFF chunk length not multiple of 8"));
            }
            Some((span.start, loff_len / 8))
        }
        None => None,
    };

    for idx in 0..count {
        let pos = ooff.start + idx * 8;
        let pack_int_id = read_be_u32(data, pos);
        if pack_int_id >= pack_count {
            return Err(OdbError::InvalidMidx("OOFF pack_int_id out of bounds"));
        }
        let raw_off = read_be_u32(data, pos + 4);
        if let Some((_, loff_count)) = loff_offset
            && raw_off & 0x8000_0000 != 0
        {
            let large_idx = (raw_off & 0x7fff_ffff) as usize;
            if large_idx >= loff_count {
                return Err(OdbError::InvalidMidx(
                    "LOFF large offset index out of bounds",
                ));
            }
        }
    }

    Ok(ParsedMidx {
        version,
        pack_names,
        count,
        fanout,
        oids_offset: oidl.start,
        ooff_offset: ooff.start,
        loff_offset: loff_offset.map(|(off, _)| off),
        checksum: expected,
    })
}

fn parse_pnam(pnam: &[u8], pack_count: u32, version: u8) -> Result<Vec<Vec<u8>>, OdbError> {
    if !pnam.len().is_multiple_of(4) {
        return Err(OdbError::InvalidMidx(
            "PNAM chunk length is not a multiple of 4",
        ));
    }
    let count = usize::try_from(pack_count)
        .map_err(|_| OdbError::InvalidMidx("pack count exceeds addressable memory"))?;
    // Each valid PNAM entry is at least 1 byte plus a NUL terminator.
    if count > pnam.len() / 2 {
        return Err(OdbError::InvalidMidx(
            "truncated packfile name in PNAM chunk",
        ));
    }
    let mut names = Vec::with_capacity(count);
    let mut pos = 0usize;
    for _ in 0..count {
        let Some(rel_nul) = pnam[pos..].iter().position(|&b| b == 0) else {
            return Err(OdbError::InvalidMidx(
                "truncated packfile name in PNAM chunk",
            ));
        };
        if rel_nul == 0 {
            return Err(OdbError::InvalidMidx("empty packfile name in PNAM chunk"));
        }
        names.push(pnam[pos..pos + rel_nul].to_vec());
        pos += rel_nul + 1;
    }

    let trailing = &pnam[pos..];
    if trailing.len() > 3 || trailing.iter().any(|&b| b != 0) {
        return Err(OdbError::InvalidMidx(
            "unexpected trailing bytes in PNAM chunk",
        ));
    }
    if version == 1 && names.windows(2).any(|w| w[0] >= w[1]) {
        return Err(OdbError::InvalidMidx(
            "PNAM packfile names are not strictly sorted in v1 MIDX",
        ));
    }
    Ok(names)
}

#[cfg(test)]
mod tests;
