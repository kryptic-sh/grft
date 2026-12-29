//! Shared chunk-file table-of-contents, checksum, and fanout-indexed OID
//! helpers used by [`crate::midx`] and [`crate::commit_graph`].

use std::cmp::Ordering;

use grft_hash::{
    Hasher,
    ObjectFormat,
    ObjectId,
};

use crate::OdbError;

pub const FANOUT_ENTRIES: usize = 256;
pub const FANOUT_BYTES: usize = FANOUT_ENTRIES * 4;
const TOC_ENTRY_BYTES: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkSpan {
    pub id: [u8; 4],
    pub start: usize,
    pub end: usize,
}

/// Parses a `(chunk_count + 1) * 12` chunk lookup table starting at
/// `toc_offset`, validating monotonic offsets within `[toc_end..=body_end]`,
/// unique non-zero chunk IDs, and the terminating `0x00000000` sentinel at
/// `body_end`.
pub fn parse_chunk_toc(
    data: &[u8],
    toc_offset: usize,
    chunk_count: usize,
    body_end: usize,
) -> Result<Vec<ChunkSpan>, &'static str> {
    let toc_entries = chunk_count.checked_add(1).ok_or("chunk count overflow")?;
    let toc_len = toc_entries
        .checked_mul(TOC_ENTRY_BYTES)
        .ok_or("chunk table size overflow")?;
    let toc_end = toc_offset
        .checked_add(toc_len)
        .ok_or("chunk table offset overflow")?;
    if toc_end > body_end {
        return Err("truncated chunk lookup table");
    }

    let mut raw_entries: Vec<([u8; 4], usize)> = Vec::with_capacity(toc_entries);
    let mut prev_offset = toc_end;

    for idx in 0..chunk_count {
        let off = toc_offset + idx * TOC_ENTRY_BYTES;
        let id: [u8; 4] = data[off..off + 4]
            .try_into()
            .expect("4-byte chunk id slice");
        if id == [0, 0, 0, 0] {
            return Err("unexpected zero sentinel in chunk lookup table");
        }
        if raw_entries.iter().any(|(prev_id, _)| *prev_id == id) {
            return Err("duplicate chunk id in chunk lookup table");
        }
        let raw_off = read_be_u64(data, off + 4);
        let chunk_off =
            usize::try_from(raw_off).map_err(|_| "chunk offset exceeds addressable memory")?;
        if chunk_off < prev_offset || chunk_off > body_end {
            return Err("non-monotonic or out-of-bounds chunk offset");
        }
        raw_entries.push((id, chunk_off));
        prev_offset = chunk_off;
    }

    let sent_off = toc_offset + chunk_count * TOC_ENTRY_BYTES;
    let sent_id: [u8; 4] = data[sent_off..sent_off + 4]
        .try_into()
        .expect("4-byte sentinel slice");
    if sent_id != [0, 0, 0, 0] {
        return Err("missing terminating sentinel in chunk lookup table");
    }
    let end_u64 = read_be_u64(data, sent_off + 4);
    let end_offset =
        usize::try_from(end_u64).map_err(|_| "sentinel chunk offset exceeds addressable memory")?;
    if end_offset != body_end || end_offset < prev_offset {
        return Err("chunk table end offset does not match file body");
    }

    let mut spans = Vec::with_capacity(chunk_count);
    for idx in 0..chunk_count {
        let (id, start) = raw_entries[idx];
        let end = if idx + 1 < chunk_count {
            raw_entries[idx + 1].1
        } else {
            end_offset
        };
        spans.push(ChunkSpan { id, start, end });
    }
    Ok(spans)
}

pub fn find_chunk(chunks: &[ChunkSpan], id: &[u8; 4]) -> Option<ChunkSpan> {
    chunks.iter().copied().find(|c| &c.id == id)
}

pub fn compute_trailing_checksum(
    format: ObjectFormat,
    data: &[u8],
) -> Result<(usize, ObjectId, ObjectId), OdbError> {
    let hash_len = format.raw_len();
    let body_end = data.len() - hash_len;
    let expected = ObjectId::from_bytes(format, &data[body_end..])
        .expect("trailer slice matches format raw_len");
    let mut hasher = Hasher::new(format);
    hasher.update(&data[..body_end]);
    let actual = hasher.finalize()?;
    Ok((body_end, expected, actual))
}

pub fn parse_fanout(data: &[u8], offset: usize) -> Result<[u32; FANOUT_ENTRIES], &'static str> {
    let mut fanout = [0u32; FANOUT_ENTRIES];
    let mut prev = 0u32;
    for (idx, slot) in fanout.iter_mut().enumerate() {
        let val = read_be_u32(data, offset + idx * 4);
        if val < prev {
            return Err("non-monotonic fanout table");
        }
        *slot = val;
        prev = val;
    }
    Ok(fanout)
}

pub fn validate_sorted_oids(
    data: &[u8],
    oids_offset: usize,
    hash_len: usize,
    fanout: &[u32; FANOUT_ENTRIES],
) -> Result<(), &'static str> {
    let count = fanout[FANOUT_ENTRIES - 1] as usize;
    let mut prev_oid: Option<&[u8]> = None;
    let mut bucket_start = 0usize;
    for (bucket, &bucket_end_u32) in fanout.iter().enumerate() {
        let bucket_end = bucket_end_u32 as usize;
        if bucket_end > count {
            return Err("fanout entry exceeds object count");
        }
        for idx in bucket_start..bucket_end {
            let off = oids_offset + idx * hash_len;
            let oid_bytes = &data[off..off + hash_len];
            if usize::from(oid_bytes[0]) != bucket {
                return Err("fanout table does not match object IDs");
            }
            if let Some(prev) = prev_oid
                && prev >= oid_bytes
            {
                return Err("object IDs are not strictly sorted");
            }
            prev_oid = Some(oid_bytes);
        }
        bucket_start = bucket_end;
    }
    Ok(())
}

pub fn bucket_bounds(fanout: &[u32; FANOUT_ENTRIES], first_byte: u8) -> (usize, usize) {
    let bucket = usize::from(first_byte);
    let lo = if bucket == 0 {
        0
    } else {
        fanout[bucket - 1] as usize
    };
    let hi = fanout[bucket] as usize;
    (lo, hi)
}

pub fn lookup_oid_index(
    data: &[u8],
    oids_offset: usize,
    hash_len: usize,
    fanout: &[u32; FANOUT_ENTRIES],
    target: &[u8],
) -> Option<usize> {
    let (mut lo, mut hi) = bucket_bounds(fanout, target[0]);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let off = oids_offset + mid * hash_len;
        match data[off..off + hash_len].cmp(target) {
            Ordering::Less => lo = mid + 1,
            Ordering::Greater => hi = mid,
            Ordering::Equal => return Some(mid),
        }
    }
    None
}

pub fn read_be_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

pub fn read_be_u64(data: &[u8], offset: usize) -> u64 {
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
