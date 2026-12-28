//! Git packfile (`.pack`) parsing, object reconstruction, and delta resolution.

pub mod delta;
pub mod index;
pub mod verify;

use std::io::{
    self,
    Read,
};
use std::path::Path;
use std::sync::Arc;

pub use delta::{
    apply_delta,
    read_delta_header,
};
use flate2::bufread::ZlibDecoder;
use grft_hash::{
    Hasher,
    ObjectFormat,
    ObjectId,
};
use grft_object::ObjectType;
pub use index::{
    PackIndex,
    PackIndexEntry,
};
pub use verify::{
    PackVerification,
    VerifiedPackEntry,
    verify_pack,
};

use crate::{
    ObjectHeader,
    OdbError,
    RawObject,
};

const PACK_MAGIC: &[u8; 4] = b"PACK";
const PACK_HEADER_LEN: usize = 12;
const INITIAL_BODY_CAPACITY_MAX_BYTES: usize = 64 * 1024;
const DELTA_INFLATE_SLACK_BYTES: usize = 4096;

/// Maximum depth of an `OFS_DELTA` / `REF_DELTA` chain accepted when
/// resolving a packed object.
pub const MAX_DELTA_DEPTH: usize = 500;

/// The raw object kind stored in a pack entry header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackObjectKind {
    /// A commit object (`OBJ_COMMIT`, 1).
    Commit,
    /// A tree object (`OBJ_TREE`, 2).
    Tree,
    /// A blob object (`OBJ_BLOB`, 3).
    Blob,
    /// An annotated tag object (`OBJ_TAG`, 4).
    Tag,
    /// An offset delta (`OBJ_OFS_DELTA`, 6).
    OfsDelta,
    /// A reference delta (`OBJ_REF_DELTA`, 7).
    RefDelta,
}

impl PackObjectKind {
    /// Returns the base [`ObjectType`] if this entry is not a delta.
    pub const fn as_object_type(self) -> Option<ObjectType> {
        match self {
            Self::Commit => Some(ObjectType::Commit),
            Self::Tree => Some(ObjectType::Tree),
            Self::Blob => Some(ObjectType::Blob),
            Self::Tag => Some(ObjectType::Tag),
            Self::OfsDelta | Self::RefDelta => None,
        }
    }
}

/// Metadata parsed from a packfile entry header without decompressing its
/// payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PackEntryInfo {
    /// Byte offset of this entry in the `.pack` file.
    pub offset: u64,
    /// Entry type from the variable-length entry header.
    pub kind: PackObjectKind,
    /// Uncompressed payload size (or delta size for deltas) declared in the header.
    pub size: u64,
    /// Resolved base offset in the same pack when `kind == PackObjectKind::OfsDelta`.
    pub base_offset: Option<u64>,
    /// Base object ID when `kind == PackObjectKind::RefDelta`.
    pub base_oid: Option<ObjectId>,
    /// Byte offset where the entry's zlib-compressed stream begins.
    pub data_offset: u64,
}

/// A validated git packfile (`.pack` v2) in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackFile {
    format: ObjectFormat,
    version: u32,
    object_count: u32,
    pack_checksum: ObjectId,
    data: Arc<[u8]>,
}

struct OfsDeltaStep<'a> {
    compressed: &'a [u8],
    declared_size: u64,
}

impl PackFile {
    /// Opens and parses a `.pack` file from disk.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::Io`] if reading fails, or [`OdbError`] if the pack
    /// header is invalid or the file is truncated.
    pub fn open(format: ObjectFormat, path: impl AsRef<Path>) -> Result<Self, OdbError> {
        let bytes = std::fs::read(path.as_ref())?;
        let (version, object_count, pack_checksum) = validate_header(format, &bytes)?;
        Ok(Self {
            format,
            version,
            object_count,
            pack_checksum,
            data: Arc::from(bytes),
        })
    }

    /// Parses and validates a `.pack` header from an in-memory byte slice.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if the magic, version, minimum length, or trailer
    /// layout are invalid.
    pub fn parse(format: ObjectFormat, data: &[u8]) -> Result<Self, OdbError> {
        let (version, object_count, pack_checksum) = validate_header(format, data)?;
        Ok(Self {
            format,
            version,
            object_count,
            pack_checksum,
            data: Arc::from(data),
        })
    }

    /// The hash format used by this packfile.
    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    /// The packfile format version (`2`).
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// The number of objects declared in the packfile header.
    pub const fn object_count(&self) -> u32 {
        self.object_count
    }

    /// The trailing packfile checksum stored at the end of the `.pack` file.
    pub const fn pack_checksum(&self) -> ObjectId {
        self.pack_checksum
    }

    /// The total byte length of the `.pack` file.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Whether the `.pack` file is empty (always `false` for a valid packfile).
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// The byte offset where the entry region ends and the trailing checksum begins.
    pub fn data_end(&self) -> usize {
        self.data.len() - self.format.raw_len()
    }

    /// The raw bytes of the entire `.pack` file.
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Recomputes the packfile checksum over the body and verifies it matches
    /// the trailing checksum.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::PackChecksumMismatch`] if the checksum differs, or
    /// [`OdbError::Hash`] if hashing fails.
    pub fn verify_checksum(&self) -> Result<(), OdbError> {
        let body_end = self.data_end();
        let mut hasher = Hasher::new(self.format);
        hasher.update(&self.data[..body_end]);
        let actual = hasher.finalize()?;
        if actual != self.pack_checksum {
            return Err(OdbError::PackChecksumMismatch {
                expected: self.pack_checksum,
                actual,
            });
        }
        Ok(())
    }

    /// Parses the entry header (and optional delta base reference) at `offset`
    /// without decompressing the entry payload.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::InvalidPackOffset`] if `offset` or an `OFS_DELTA`
    /// base offset is out of range, [`OdbError::InvalidPackObjectType`] if the
    /// entry type is `0` or `5`, or [`OdbError::InvalidPackFile`] if the
    /// header is truncated or overflows.
    pub fn entry_info_at(&self, offset: u64) -> Result<PackEntryInfo, OdbError> {
        let data_end = self.data_end();
        if offset < PACK_HEADER_LEN as u64 || offset >= data_end as u64 {
            return Err(OdbError::InvalidPackOffset(offset));
        }
        let body = &self.data[..data_end];
        let mut pos = offset as usize;

        let (kind, size) = decode_entry_header(body, &mut pos)?;
        let (base_offset, base_oid) = match kind {
            PackObjectKind::OfsDelta => {
                let base = decode_ofs_delta_offset(body, &mut pos, offset)?;
                (Some(base), None)
            }
            PackObjectKind::RefDelta => {
                let hash_len = self.format.raw_len();
                let oid_end = pos
                    .checked_add(hash_len)
                    .ok_or(OdbError::InvalidPackFile("truncated ref-delta base OID"))?;
                let oid_bytes = body
                    .get(pos..oid_end)
                    .ok_or(OdbError::InvalidPackFile("truncated ref-delta base OID"))?;
                let oid = ObjectId::from_bytes(self.format, oid_bytes)
                    .expect("slice length matches format raw_len");
                pos = oid_end;
                (None, Some(oid))
            }
            PackObjectKind::Commit
            | PackObjectKind::Tree
            | PackObjectKind::Blob
            | PackObjectKind::Tag => (None, None),
        };

        Ok(PackEntryInfo {
            offset,
            kind,
            size,
            base_offset,
            base_oid,
            data_offset: pos as u64,
        })
    }

    /// Parses the entry at `offset` and scans its compressed stream to find
    /// the byte offset immediately following the entry.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if the entry header is invalid, decompression
    /// fails, or the decompressed payload does not match the declared length.
    pub fn entry_span_at(
        &self,
        offset: u64,
        max_bytes: usize,
    ) -> Result<(PackEntryInfo, u64), OdbError> {
        let info = self.entry_info_at(offset)?;
        let cap = if info.kind.as_object_type().is_some() {
            max_bytes
        } else {
            max_bytes.saturating_add(DELTA_INFLATE_SLACK_BYTES)
        };
        let compressed = &self.data[info.data_offset as usize..self.data_end()];
        let (_, consumed) = inflate_bounded(compressed, info.size, cap)?;
        Ok((info, info.data_offset + consumed as u64))
    }

    /// Reads the resolved [`ObjectHeader`] (`kind` and `size`) of the entry at
    /// `offset` without reconstructing the full payload.
    ///
    /// For base objects, only the entry header is read. For deltas, only the
    /// delta target size header and base type chain are inspected.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if the entry or its delta chain is malformed,
    /// exceeds [`MAX_DELTA_DEPTH`], or a `REF_DELTA` base cannot be resolved.
    pub fn read_header_at(
        &self,
        offset: u64,
        resolve_ref_type: &mut dyn FnMut(&ObjectId, usize) -> Result<ObjectType, OdbError>,
    ) -> Result<ObjectHeader, OdbError> {
        self.read_header_at_depth(offset, 0, resolve_ref_type)
    }

    /// Reads the resolved [`ObjectHeader`] starting at delta chain `depth`.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::DeltaDepthExceeded`] if `depth >= MAX_DELTA_DEPTH`,
    /// or [`OdbError`] if the entry header or delta base chain is invalid.
    pub fn read_header_at_depth(
        &self,
        offset: u64,
        depth: usize,
        resolve_ref_type: &mut dyn FnMut(&ObjectId, usize) -> Result<ObjectType, OdbError>,
    ) -> Result<ObjectHeader, OdbError> {
        if depth >= MAX_DELTA_DEPTH {
            return Err(OdbError::DeltaDepthExceeded {
                max: MAX_DELTA_DEPTH,
            });
        }
        let info = self.entry_info_at(offset)?;
        if let Some(kind) = info.kind.as_object_type() {
            return Ok(ObjectHeader {
                kind,
                size: info.size,
            });
        }

        let compressed = &self.data[info.data_offset as usize..self.data_end()];
        let (_, result_size) = delta::read_delta_header_from_reader(ZlibDecoder::new(compressed))?;

        let kind = match info.kind {
            PackObjectKind::OfsDelta => {
                let mut cur_offset = info.base_offset.expect("OfsDelta always has base_offset");
                let mut cur_depth = depth + 1;
                loop {
                    if cur_depth >= MAX_DELTA_DEPTH {
                        return Err(OdbError::DeltaDepthExceeded {
                            max: MAX_DELTA_DEPTH,
                        });
                    }
                    let base_info = self.entry_info_at(cur_offset)?;
                    if let Some(base_kind) = base_info.kind.as_object_type() {
                        break base_kind;
                    }
                    match base_info.kind {
                        PackObjectKind::OfsDelta => {
                            cur_offset = base_info
                                .base_offset
                                .expect("OfsDelta always has base_offset");
                            cur_depth += 1;
                        }
                        PackObjectKind::RefDelta => {
                            let oid = base_info.base_oid.expect("RefDelta always has base_oid");
                            break resolve_ref_type(&oid, cur_depth + 1)?;
                        }
                        _ => unreachable!(),
                    }
                }
            }
            PackObjectKind::RefDelta => {
                let oid = info.base_oid.expect("RefDelta always has base_oid");
                resolve_ref_type(&oid, depth + 1)?
            }
            _ => unreachable!(),
        };

        Ok(ObjectHeader {
            kind,
            size: result_size,
        })
    }

    /// Reconstructs the [`RawObject`] stored at `offset`, resolving any
    /// `OFS_DELTA` and `REF_DELTA` chains up to [`MAX_DELTA_DEPTH`].
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if the entry or delta chain is invalid, exceeds
    /// `max_bytes` or [`MAX_DELTA_DEPTH`], decompression fails, or a
    /// `REF_DELTA` base cannot be resolved.
    pub fn read_object_at(
        &self,
        offset: u64,
        max_bytes: usize,
        resolve_ref: &mut dyn FnMut(&ObjectId, usize) -> Result<RawObject, OdbError>,
    ) -> Result<RawObject, OdbError> {
        self.read_object_at_depth(offset, max_bytes, 0, resolve_ref)
    }

    /// Reconstructs the [`RawObject`] at `offset`, starting at delta chain
    /// `depth`.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::DeltaDepthExceeded`] if `depth >= MAX_DELTA_DEPTH`,
    /// or [`OdbError`] if decompression, delta application, or base lookup
    /// fails.
    pub fn read_object_at_depth(
        &self,
        offset: u64,
        max_bytes: usize,
        depth: usize,
        resolve_ref: &mut dyn FnMut(&ObjectId, usize) -> Result<RawObject, OdbError>,
    ) -> Result<RawObject, OdbError> {
        let data_end = self.data_end();
        let mut chain: Vec<OfsDeltaStep<'_>> = Vec::new();
        let mut cur_offset = offset;
        let mut cur_depth = depth;

        enum ChainBase {
            Local {
                kind: ObjectType,
                data_offset: usize,
                declared_size: u64,
            },
            External {
                base_oid: ObjectId,
                next_depth: usize,
            },
        }

        let chain_base = loop {
            if cur_depth >= MAX_DELTA_DEPTH {
                return Err(OdbError::DeltaDepthExceeded {
                    max: MAX_DELTA_DEPTH,
                });
            }
            let info = self.entry_info_at(cur_offset)?;
            if let Some(kind) = info.kind.as_object_type() {
                break ChainBase::Local {
                    kind,
                    data_offset: info.data_offset as usize,
                    declared_size: info.size,
                };
            }

            let compressed = &self.data[info.data_offset as usize..data_end];
            chain.push(OfsDeltaStep {
                compressed,
                declared_size: info.size,
            });

            match info.kind {
                PackObjectKind::OfsDelta => {
                    cur_offset = info.base_offset.expect("OfsDelta always has base_offset");
                    cur_depth += 1;
                }
                PackObjectKind::RefDelta => {
                    let base_oid = info.base_oid.expect("RefDelta always has base_oid");
                    break ChainBase::External {
                        base_oid,
                        next_depth: cur_depth + 1,
                    };
                }
                _ => unreachable!(),
            }
        };

        let mut current = match chain_base {
            ChainBase::Local {
                kind,
                data_offset,
                declared_size,
            } => {
                let (data, _) =
                    inflate_bounded(&self.data[data_offset..data_end], declared_size, max_bytes)?;
                RawObject { kind, data }
            }
            ChainBase::External {
                base_oid,
                next_depth,
            } => resolve_ref(&base_oid, next_depth)?,
        };

        let delta_cap = max_bytes.saturating_add(DELTA_INFLATE_SLACK_BYTES);
        for step in chain.into_iter().rev() {
            let (delta_bytes, _) = inflate_bounded(step.compressed, step.declared_size, delta_cap)?;
            let next_data = apply_delta(&current.data, &delta_bytes, max_bytes)?;
            current.data = next_data;
        }

        Ok(current)
    }

    /// Returns the delta chain depth for the entry at `offset` (`0` for a
    /// non-delta base object).
    ///
    /// `resolve_ref_depth` is invoked with `(base_oid, next_depth)` when a
    /// `REF_DELTA` is encountered and should return the total resolved depth
    /// (for example, `Ok(next_depth)` for a non-delta base or delegating to
    /// [`Self::delta_chain_depth_at_depth`] with `next_depth`).
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if any entry in the chain is malformed, exceeds
    /// [`MAX_DELTA_DEPTH`], or a `REF_DELTA` base depth lookup fails.
    pub fn delta_chain_depth_at(
        &self,
        offset: u64,
        resolve_ref_depth: &mut dyn FnMut(&ObjectId, usize) -> Result<usize, OdbError>,
    ) -> Result<usize, OdbError> {
        self.delta_chain_depth_at_depth(offset, 0, resolve_ref_depth)
    }

    /// Returns the delta chain depth for the entry at `offset`, starting from
    /// caller-supplied `depth`.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::DeltaDepthExceeded`] if `depth >= MAX_DELTA_DEPTH`,
    /// or [`OdbError`] if any entry in the chain is malformed or a `REF_DELTA`
    /// base depth lookup fails.
    pub fn delta_chain_depth_at_depth(
        &self,
        offset: u64,
        depth: usize,
        resolve_ref_depth: &mut dyn FnMut(&ObjectId, usize) -> Result<usize, OdbError>,
    ) -> Result<usize, OdbError> {
        let mut cur_offset = offset;
        let mut cur_depth = depth;
        loop {
            if cur_depth >= MAX_DELTA_DEPTH {
                return Err(OdbError::DeltaDepthExceeded {
                    max: MAX_DELTA_DEPTH,
                });
            }
            let info = self.entry_info_at(cur_offset)?;
            if info.kind.as_object_type().is_some() {
                return Ok(cur_depth);
            }
            match info.kind {
                PackObjectKind::OfsDelta => {
                    cur_offset = info.base_offset.expect("OfsDelta always has base_offset");
                    cur_depth += 1;
                }
                PackObjectKind::RefDelta => {
                    let oid = info.base_oid.expect("RefDelta always has base_oid");
                    return resolve_ref_depth(&oid, cur_depth + 1);
                }
                _ => unreachable!(),
            }
        }
    }
}

fn validate_header(format: ObjectFormat, data: &[u8]) -> Result<(u32, u32, ObjectId), OdbError> {
    let hash_len = format.raw_len();
    let min_len = PACK_HEADER_LEN + hash_len;
    if data.len() < min_len {
        return Err(OdbError::InvalidPackFile("truncated packfile"));
    }
    if &data[..4] != PACK_MAGIC {
        return Err(OdbError::InvalidPackFile("invalid PACK signature"));
    }
    let version = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    if version != 2 {
        return Err(OdbError::UnsupportedPackVersion(version));
    }
    let object_count = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
    let pack_checksum = ObjectId::from_bytes(format, &data[data.len() - hash_len..])
        .expect("trailer slice matches format raw_len");
    Ok((version, object_count, pack_checksum))
}

fn decode_entry_header(data: &[u8], pos: &mut usize) -> Result<(PackObjectKind, u64), OdbError> {
    let &first = data
        .get(*pos)
        .ok_or(OdbError::InvalidPackFile("truncated entry header"))?;
    *pos += 1;

    let type_bits = (first >> 4) & 0x07;
    let kind = match type_bits {
        1 => PackObjectKind::Commit,
        2 => PackObjectKind::Tree,
        3 => PackObjectKind::Blob,
        4 => PackObjectKind::Tag,
        6 => PackObjectKind::OfsDelta,
        7 => PackObjectKind::RefDelta,
        other => return Err(OdbError::InvalidPackObjectType(other)),
    };

    let mut size = u64::from(first & 0x0f);
    let mut shift = 4u32;
    let mut c = first;
    while c & 0x80 != 0 {
        c = *data
            .get(*pos)
            .ok_or(OdbError::InvalidPackFile("truncated entry size"))?;
        *pos += 1;
        let chunk = u64::from(c & 0x7f);
        let shifted = chunk
            .checked_shl(shift)
            .filter(|&s| (s >> shift) == chunk)
            .ok_or(OdbError::InvalidPackFile("entry size overflow"))?;
        size |= shifted;
        shift += 7;
    }

    Ok((kind, size))
}

fn decode_ofs_delta_offset(
    data: &[u8],
    pos: &mut usize,
    entry_offset: u64,
) -> Result<u64, OdbError> {
    let mut c = *data
        .get(*pos)
        .ok_or(OdbError::InvalidPackFile("truncated ofs-delta base offset"))?;
    *pos += 1;
    let mut neg_ofs = u64::from(c & 0x7f);
    while c & 0x80 != 0 {
        c = *data
            .get(*pos)
            .ok_or(OdbError::InvalidPackFile("truncated ofs-delta base offset"))?;
        *pos += 1;
        neg_ofs = neg_ofs
            .checked_add(1)
            .and_then(|v| v.checked_mul(128))
            .and_then(|v| v.checked_add(u64::from(c & 0x7f)))
            .ok_or(OdbError::InvalidPackFile("ofs-delta base offset overflow"))?;
    }
    if neg_ofs == 0 || neg_ofs > entry_offset {
        return Err(OdbError::InvalidPackOffset(entry_offset));
    }
    let base_offset = entry_offset - neg_ofs;
    if base_offset < PACK_HEADER_LEN as u64 {
        return Err(OdbError::InvalidPackOffset(base_offset));
    }
    Ok(base_offset)
}

fn inflate_bounded(
    compressed: &[u8],
    declared_size: u64,
    max_bytes: usize,
) -> Result<(Vec<u8>, usize), OdbError> {
    if compressed.is_empty() {
        return Err(OdbError::InvalidPackFile("truncated compressed stream"));
    }
    if declared_size > max_bytes as u64 {
        return Err(OdbError::TooLarge {
            size: declared_size,
            max: max_bytes,
        });
    }
    let target = usize::try_from(declared_size).map_err(|_| OdbError::TooLarge {
        size: declared_size,
        max: max_bytes,
    })?;

    let mut decoder = ZlibDecoder::new(compressed);
    let mut out = Vec::with_capacity(target.min(INITIAL_BODY_CAPACITY_MAX_BYTES));
    let mut chunk = [0u8; 8192];

    loop {
        let n = read_retry(&mut decoder, &mut chunk)?;
        if n == 0 {
            break;
        }
        let remaining = target - out.len();
        if n > remaining {
            return Err(OdbError::TrailingData {
                expected: declared_size,
            });
        }
        out.extend_from_slice(&chunk[..n]);
    }

    if out.len() < target {
        return Err(OdbError::Truncated {
            expected: declared_size,
            actual: out.len() as u64,
        });
    }

    let consumed = usize::try_from(decoder.total_in())
        .map_err(|_| OdbError::InvalidPackFile("compressed stream length overflow"))?;
    if consumed == 0 {
        return Err(OdbError::InvalidPackFile("truncated compressed stream"));
    }
    Ok((out, consumed))
}

fn read_retry<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, OdbError> {
    loop {
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::InvalidData
                        | io::ErrorKind::InvalidInput
                        | io::ErrorKind::UnexpectedEof
                ) =>
            {
                return Err(OdbError::Decompress(err));
            }
            Err(err) => return Err(OdbError::Io(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use grft_hash::{
        Hasher,
        ObjectFormat,
        ObjectId,
    };
    use grft_object::{
        ObjectType,
        hash_object,
    };

    use super::{
        MAX_DELTA_DEPTH,
        PackFile,
        PackIndex,
        PackObjectKind,
    };
    use crate::{
        DEFAULT_OBJECT_MAX_BYTES,
        OdbError,
    };

    const SHA1_V1_IDX: &[u8] = include_bytes!("../../testdata/sha1-v1.idx");
    const SHA1_V1_PACK: &[u8] = include_bytes!("../../testdata/sha1-v1.pack");
    const SHA1_V2_IDX: &[u8] = include_bytes!("../../testdata/sha1-v2.idx");
    const SHA1_V2_PACK: &[u8] = include_bytes!("../../testdata/sha1-v2.pack");
    const SHA256_OFS_IDX: &[u8] = include_bytes!("../../testdata/sha256-v2.idx");
    const SHA256_OFS_PACK: &[u8] = include_bytes!("../../testdata/sha256-v2.pack");
    const SHA256_REF_IDX: &[u8] = include_bytes!("../../testdata/sha256-ref.idx");
    const SHA256_REF_PACK: &[u8] = include_bytes!("../../testdata/sha256-ref.pack");

    fn compress(raw: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }

    fn encode_entry_header(kind: u8, mut size: u64, out: &mut Vec<u8>) {
        let mut byte = (kind << 4) | ((size & 0x0f) as u8);
        size >>= 4;
        if size != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        while size != 0 {
            let mut next = (size & 0x7f) as u8;
            size >>= 7;
            if size != 0 {
                next |= 0x80;
            }
            out.push(next);
        }
    }

    fn encode_ofs_distance(mut dist: u64) -> Vec<u8> {
        let mut bytes = vec![(dist & 0x7f) as u8];
        dist >>= 7;
        while dist > 0 {
            dist -= 1;
            bytes.push(0x80 | (dist & 0x7f) as u8);
            dist >>= 7;
        }
        bytes.reverse();
        bytes
    }

    fn finalize_pack(format: ObjectFormat, count: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"PACK");
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&count.to_be_bytes());
        out.extend_from_slice(body);
        let mut hasher = Hasher::new(format);
        hasher.update(&out);
        let csum = hasher.finalize().unwrap();
        out.extend_from_slice(csum.as_bytes());
        out
    }

    fn verify_all_pack_entries(format: ObjectFormat, idx_bytes: &[u8], pack_bytes: &[u8]) {
        let idx = PackIndex::parse(format, idx_bytes).unwrap();
        let pack = PackFile::parse(format, pack_bytes).unwrap();
        assert_eq!(pack.version(), 2);
        assert_eq!(pack.format(), format);
        assert_eq!(pack.object_count() as usize, idx.len());
        assert_eq!(pack.pack_checksum(), idx.pack_checksum());
        pack.verify_checksum().unwrap();

        // Walk entries sequentially via entry_span_at.
        let mut cursor = 12u64;
        for _ in 0..pack.object_count() {
            let (_info, next) = pack
                .entry_span_at(cursor, DEFAULT_OBJECT_MAX_BYTES)
                .unwrap();
            cursor = next;
        }
        assert_eq!(cursor as usize, pack.data_end());

        // Read every object and header, and verify hashes match the index OIDs.
        for entry in idx.entries() {
            let hdr = pack
                .read_header_at(entry.offset, &mut |base_oid, depth| {
                    let base_entry = idx.lookup(base_oid).ok_or(OdbError::NotFound(*base_oid))?;
                    let base_hdr =
                        pack.read_header_at_depth(base_entry.offset, depth, &mut |_, _| {
                            unreachable!("test packs have depth 1")
                        })?;
                    Ok(base_hdr.kind)
                })
                .unwrap();

            let obj = pack
                .read_object_at(
                    entry.offset,
                    DEFAULT_OBJECT_MAX_BYTES,
                    &mut |base_oid, depth| {
                        let base_entry =
                            idx.lookup(base_oid).ok_or(OdbError::NotFound(*base_oid))?;
                        pack.read_object_at_depth(
                            base_entry.offset,
                            DEFAULT_OBJECT_MAX_BYTES,
                            depth,
                            &mut |_, _| unreachable!("test packs have depth 1"),
                        )
                    },
                )
                .unwrap();

            assert_eq!(obj.kind, hdr.kind);
            assert_eq!(obj.data.len() as u64, hdr.size);
            let actual_oid = hash_object(format, obj.kind, &obj.data).unwrap();
            assert_eq!(actual_oid, entry.oid);
        }
    }

    #[test]
    fn reads_real_git_packs_in_sha1_and_sha256_with_ofs_and_ref_deltas() {
        verify_all_pack_entries(ObjectFormat::Sha1, SHA1_V1_IDX, SHA1_V1_PACK);
        verify_all_pack_entries(ObjectFormat::Sha1, SHA1_V2_IDX, SHA1_V2_PACK);
        verify_all_pack_entries(ObjectFormat::Sha256, SHA256_OFS_IDX, SHA256_OFS_PACK);
        verify_all_pack_entries(ObjectFormat::Sha256, SHA256_REF_IDX, SHA256_REF_PACK);
    }

    #[test]
    fn inspects_delta_chain_depth_and_types() {
        let idx = PackIndex::parse(ObjectFormat::Sha1, SHA1_V2_IDX).unwrap();
        let pack = PackFile::parse(ObjectFormat::Sha1, SHA1_V2_PACK).unwrap();
        let mut saw_ofs_delta = false;
        for entry in idx.entries() {
            let info = pack.entry_info_at(entry.offset).unwrap();
            let depth = pack
                .delta_chain_depth_at(entry.offset, &mut |_, _| Ok(0))
                .unwrap();
            if info.kind == PackObjectKind::OfsDelta {
                saw_ofs_delta = true;
                assert_eq!(depth, 1);
            } else {
                assert_eq!(depth, 0);
            }
        }
        assert!(saw_ofs_delta);
    }

    #[test]
    fn enforces_max_delta_depth_on_ofs_and_ref_chains() {
        // Build a synthetic pack with MAX_DELTA_DEPTH + 1 chained OFS_DELTA entries.
        let mut body = Vec::new();
        let base_off = 12u64;
        encode_entry_header(3, 2, &mut body);
        body.extend_from_slice(&compress(b"hi"));

        // Delta that copies 2 bytes from base (base_size=2, result_size=2, cmd=0x90, size=2).
        let delta_raw = [2u8, 2, 0x90, 2];
        let delta_z = compress(&delta_raw);

        let mut prev_off = base_off;
        for _ in 0..=MAX_DELTA_DEPTH {
            let cur_off = 12u64 + body.len() as u64;
            encode_entry_header(6, delta_raw.len() as u64, &mut body);
            body.extend_from_slice(&encode_ofs_distance(cur_off - prev_off));
            body.extend_from_slice(&delta_z);
            prev_off = cur_off;
        }

        let pack_bytes = finalize_pack(ObjectFormat::Sha1, (MAX_DELTA_DEPTH + 2) as u32, &body);
        let pack = PackFile::parse(ObjectFormat::Sha1, &pack_bytes).unwrap();
        pack.verify_checksum().unwrap();

        // Depth MAX_DELTA_DEPTH - 1 (one step below prev_off) succeeds.
        // prev_off is at depth MAX_DELTA_DEPTH (500 hops from base).
        let err = pack
            .read_object_at(
                prev_off,
                DEFAULT_OBJECT_MAX_BYTES,
                &mut |_, _| unreachable!(),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            OdbError::DeltaDepthExceeded {
                max: MAX_DELTA_DEPTH
            }
        ));

        let hdr_err = pack
            .read_header_at(prev_off, &mut |_, _| unreachable!())
            .unwrap_err();
        assert!(matches!(
            hdr_err,
            OdbError::DeltaDepthExceeded {
                max: MAX_DELTA_DEPTH
            }
        ));

        // REF_DELTA cycle also terminates at MAX_DELTA_DEPTH.
        let dummy_oid = ObjectId::sha1([0x11; 20]);
        let mut ref_body = Vec::new();
        encode_entry_header(7, delta_raw.len() as u64, &mut ref_body);
        ref_body.extend_from_slice(dummy_oid.as_bytes());
        ref_body.extend_from_slice(&delta_z);
        let ref_pack_bytes = finalize_pack(ObjectFormat::Sha1, 1, &ref_body);
        let ref_pack = PackFile::parse(ObjectFormat::Sha1, &ref_pack_bytes).unwrap();

        fn resolve_cycle(
            pack: &PackFile,
            oid: &ObjectId,
            depth: usize,
        ) -> Result<crate::RawObject, OdbError> {
            pack.read_object_at_depth(12, DEFAULT_OBJECT_MAX_BYTES, depth, &mut |next_oid, d| {
                assert_eq!(next_oid, oid);
                resolve_cycle(pack, next_oid, d)
            })
        }

        let cycle_err = resolve_cycle(&ref_pack, &dummy_oid, 0).unwrap_err();
        assert!(matches!(
            cycle_err,
            OdbError::DeltaDepthExceeded {
                max: MAX_DELTA_DEPTH
            }
        ));
    }

    #[test]
    fn rejects_invalid_headers_types_offsets_and_checksums() {
        assert!(matches!(
            PackFile::parse(ObjectFormat::Sha1, b"PACK\0\0\0\x02"),
            Err(OdbError::InvalidPackFile("truncated packfile"))
        ));
        assert!(matches!(
            PackFile::parse(ObjectFormat::Sha1, &[0u8; 32]),
            Err(OdbError::InvalidPackFile("invalid PACK signature"))
        ));

        let mut bad_ver = SHA1_V2_PACK.to_vec();
        bad_ver[7] = 3;
        assert!(matches!(
            PackFile::parse(ObjectFormat::Sha1, &bad_ver),
            Err(OdbError::UnsupportedPackVersion(3))
        ));

        let mut bad_csum = SHA1_V2_PACK.to_vec();
        *bad_csum.last_mut().unwrap() ^= 0xff;
        let pack_bad_csum = PackFile::parse(ObjectFormat::Sha1, &bad_csum).unwrap();
        assert!(matches!(
            pack_bad_csum.verify_checksum(),
            Err(OdbError::PackChecksumMismatch { .. })
        ));

        let pack = PackFile::parse(ObjectFormat::Sha1, SHA1_V2_PACK).unwrap();
        assert!(matches!(
            pack.entry_info_at(0),
            Err(OdbError::InvalidPackOffset(0))
        ));
        assert!(matches!(
            pack.entry_info_at(pack.data_end() as u64),
            Err(OdbError::InvalidPackOffset(_))
        ));

        // Reserved/invalid packed object types 0 and 5.
        for bad_type in [0u8, 5u8] {
            let mut body = Vec::new();
            encode_entry_header(bad_type, 1, &mut body);
            body.extend_from_slice(&compress(b"x"));
            let bytes = finalize_pack(ObjectFormat::Sha1, 1, &body);
            let p = PackFile::parse(ObjectFormat::Sha1, &bytes).unwrap();
            assert!(matches!(
                p.entry_info_at(12),
                Err(OdbError::InvalidPackObjectType(t)) if t == bad_type
            ));
        }

        // Hostile declared size must fail with TooLarge before allocating.
        let mut hostile_body = Vec::new();
        encode_entry_header(3, u64::MAX >> 4, &mut hostile_body);
        hostile_body.extend_from_slice(&compress(b"tiny"));
        let hostile_pack_bytes = finalize_pack(ObjectFormat::Sha1, 1, &hostile_body);
        let hostile_pack = PackFile::parse(ObjectFormat::Sha1, &hostile_pack_bytes).unwrap();
        assert!(matches!(
            hostile_pack.read_object_at(12, DEFAULT_OBJECT_MAX_BYTES, &mut |_, _| unreachable!()),
            Err(OdbError::TooLarge { .. })
        ));
    }

    #[test]
    fn read_header_at_ignores_truncated_delta_body_and_reads_target_size() {
        // Base blob of size 6, followed by an OFS_DELTA whose zlib stream has
        // valid delta header (base=6, result=1234) then truncated compressed data.
        let mut body = Vec::new();
        encode_entry_header(3, 6, &mut body);
        body.extend_from_slice(&compress(b"hello\n"));

        let delta_off = 12u64 + body.len() as u64;
        let mut delta_raw = vec![6u8, 0xd2, 0x09]; // varint(6), varint(1234)
        delta_raw.extend(std::iter::repeat_n(b'a', 100));
        let mut delta_z = compress(&delta_raw);
        delta_z.truncate(delta_z.len() - 4); // drop Adler-32 trailer

        encode_entry_header(6, delta_raw.len() as u64, &mut body);
        body.extend_from_slice(&encode_ofs_distance(delta_off - 12));
        body.extend_from_slice(&delta_z);

        let bytes = finalize_pack(ObjectFormat::Sha1, 2, &body);
        let pack = PackFile::parse(ObjectFormat::Sha1, &bytes).unwrap();
        let hdr = pack
            .read_header_at(delta_off, &mut |_, _| unreachable!())
            .unwrap();
        assert_eq!(hdr.kind, ObjectType::Blob);
        assert_eq!(hdr.size, 1234);
    }

    #[test]
    fn rejects_overflowing_ofs_delta_offset_varint() {
        let mut body = Vec::new();
        // Type 6 (OFS_DELTA), size 0, followed by 11 continuation bytes 0xff ... 0x00.
        encode_entry_header(6, 0, &mut body);
        body.extend(std::iter::repeat_n(0xffu8, 10));
        body.push(0x00);
        let bytes = finalize_pack(ObjectFormat::Sha1, 1, &body);
        let pack = PackFile::parse(ObjectFormat::Sha1, &bytes).unwrap();
        assert!(matches!(
            pack.entry_info_at(12),
            Err(OdbError::InvalidPackFile("ofs-delta base offset overflow"))
        ));
    }

    #[test]
    fn rejects_zero_byte_entry_with_missing_compressed_stream() {
        let mut body = Vec::new();
        // Type 3 (Blob), size 0, with zero compressed bytes before the pack checksum.
        encode_entry_header(3, 0, &mut body);
        let bytes = finalize_pack(ObjectFormat::Sha1, 1, &body);
        let pack = PackFile::parse(ObjectFormat::Sha1, &bytes).unwrap();
        assert!(matches!(
            pack.read_object_at(12, DEFAULT_OBJECT_MAX_BYTES, &mut |_, _| unreachable!()),
            Err(OdbError::InvalidPackFile("truncated compressed stream"))
        ));
        assert!(matches!(
            pack.entry_span_at(12, DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::InvalidPackFile("truncated compressed stream"))
        ));
    }

    #[test]
    fn inspects_ref_delta_chain_depth_with_depth_helper() {
        let idx = PackIndex::parse(ObjectFormat::Sha1, SHA1_V1_IDX).unwrap();
        let pack = PackFile::parse(ObjectFormat::Sha1, SHA1_V1_PACK).unwrap();
        let mut saw_ref_delta = false;
        for entry in idx.entries() {
            let info = pack.entry_info_at(entry.offset).unwrap();
            let depth = pack
                .delta_chain_depth_at(entry.offset, &mut |base_oid, next_depth| {
                    let base_entry = idx.lookup(base_oid).unwrap();
                    pack.delta_chain_depth_at_depth(
                        base_entry.offset,
                        next_depth,
                        &mut |_, _| unreachable!(),
                    )
                })
                .unwrap();
            if info.kind == PackObjectKind::RefDelta {
                saw_ref_delta = true;
                assert_eq!(depth, 1);
            } else {
                assert_eq!(depth, 0);
            }
        }
        assert!(saw_ref_delta);
    }
}
