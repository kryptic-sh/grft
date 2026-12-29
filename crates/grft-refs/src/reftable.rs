//! Binary reftable parser and stack reader (`reftable` backend).

mod block;
mod stack;

use std::sync::Arc;

use flate2::Crc;
use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use self::block::{
    BlockView,
    MAX_BLOCK_LEN,
    inflate_log_block,
    read_u24,
};
pub use self::stack::{
    ReftableStack,
    format_tz_offset,
    parse_tables_list,
};
use crate::RefError;

/// Maximum bytes read from a single reftable or `tables.list` file.
pub const MAX_TABLE_FILE_BYTES: usize = 64 * 1024 * 1024;

const REFTABLE_MAGIC: &[u8; 4] = b"REFT";
const V1_HEADER_LEN: usize = 24;
const V2_HEADER_LEN: usize = 28;
const V1_FOOTER_LEN: usize = 68;
const V2_FOOTER_LEN: usize = 72;
const MAX_INDEX_DEPTH: usize = 16;

/// Parsed header of a binary reftable file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReftableHeader {
    /// Format version (`1` for SHA-1 only, `2` for explicit hash ID).
    pub version: u8,
    /// Block alignment size in bytes (`0` for unaligned tables).
    pub block_size: u32,
    /// Minimum `update_index` covered by this table.
    pub min_update_index: u64,
    /// Maximum `update_index` covered by this table.
    pub max_update_index: u64,
    /// Object hash format (`Sha1` or `Sha256`).
    pub format: ObjectFormat,
}

/// Parsed footer of a binary reftable file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReftableFooter {
    /// Copy of the table header validated against the file start.
    pub header: ReftableHeader,
    /// Byte offset of the root ref index block, or `0` when absent.
    pub ref_index_position: u64,
    /// Byte offset of the first object block, or `0` when absent.
    pub obj_position: u64,
    /// Abbreviated object ID length in bytes used in object blocks.
    pub obj_id_len: u8,
    /// Byte offset of the root object index block, or `0` when absent.
    pub obj_index_position: u64,
    /// Byte offset of the first zlib-compressed log block, or `0` when absent.
    pub log_position: u64,
    /// Byte offset of the root log index block, or `0` when absent.
    pub log_index_position: u64,
}

/// Decoded value of a `ref_record` inside a reftable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReftableRefValue {
    /// Deletion tombstone (`0x0`) shadowing older tables in a stack.
    Deletion,
    /// Direct object ID (`0x1`).
    Direct(ObjectId),
    /// Direct object ID plus peeled target (`0x2`).
    Peeled {
        /// Object ID stored in the reference.
        oid: ObjectId,
        /// Peeled target object ID (for example, the commit of an annotated tag).
        peeled: ObjectId,
    },
    /// Symbolic reference (`0x3`) targeting another ref name.
    Symbolic(Vec<u8>),
}

/// A single `ref_record` parsed from a reftable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReftableRefRecord {
    /// Reference name bytes.
    pub name: Vec<u8>,
    /// Transaction update index of this record.
    pub update_index: u64,
    /// Reference value or deletion tombstone.
    pub value: ReftableRefValue,
}

/// Decoded value of a `log_record` inside a reftable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReftableLogValue {
    /// Deletion tombstone (`0x0`) for a reflog entry at `(ref_name, update_index)`.
    Deletion,
    /// Standard reflog update payload (`0x1`).
    Update {
        /// Previous object ID.
        old_oid: ObjectId,
        /// New object ID.
        new_oid: ObjectId,
        /// Committer display name bytes.
        name: Vec<u8>,
        /// Committer email bytes (without `<` or `>`).
        email: Vec<u8>,
        /// Unix timestamp in seconds.
        time_seconds: u64,
        /// Signed timezone offset encoded in git's `HHMM` integer form.
        tz_offset: i16,
        /// Raw reflog message bytes (as stored in reftable).
        message: Vec<u8>,
    },
}

/// A single `log_record` parsed from a reftable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReftableLogRecord {
    /// Reference name bytes.
    pub ref_name: Vec<u8>,
    /// Transaction update index of this log record.
    pub update_index: u64,
    /// Log update payload or deletion tombstone.
    pub value: ReftableLogValue,
}

/// A validated binary reftable file in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reftable {
    data: Arc<[u8]>,
    footer: ReftableFooter,
    header_len: usize,
    ref_end: usize,
    footer_offset: usize,
}

impl Reftable {
    /// Parses and validates a binary reftable for `format` from raw bytes.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if the data exceeds
    /// [`MAX_TABLE_FILE_BYTES`], has an invalid header/footer or CRC-32, has
    /// an unexpected object format, or contains invalid section positions.
    pub fn parse(format: ObjectFormat, data: &[u8]) -> Result<Self, RefError> {
        Self::from_arc(format, Arc::from(data))
    }

    /// Parses and validates a binary reftable from an owned byte buffer.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] under the same conditions as
    /// [`Self::parse`].
    pub fn from_bytes(format: ObjectFormat, data: impl Into<Arc<[u8]>>) -> Result<Self, RefError> {
        Self::from_arc(format, data.into())
    }

    fn from_arc(format: ObjectFormat, data: Arc<[u8]>) -> Result<Self, RefError> {
        if data.len() > MAX_TABLE_FILE_BYTES {
            return Err(RefError::InvalidReftable {
                reason: "reftable exceeds maximum allowed file size",
            });
        }
        let (header, header_len, footer_len) = parse_header(&data)?;
        if header.format != format {
            return Err(RefError::InvalidReftable {
                reason: "reftable object format mismatch",
            });
        }
        let min_len = header_len + footer_len;
        if data.len() < min_len {
            return Err(RefError::InvalidReftable {
                reason: "reftable file shorter than header plus footer",
            });
        }
        let footer_offset = data.len() - footer_len;
        let footer = parse_footer(&data[footer_offset..], &data[..header_len], &header)?;
        let first_block_type = (footer_offset > header_len).then(|| data[header_len]);
        let ref_end =
            validate_section_layout(&footer, header_len, footer_offset, first_block_type)?;

        Ok(Self {
            data,
            footer,
            header_len,
            ref_end,
            footer_offset,
        })
    }

    fn is_log_only(&self) -> bool {
        self.footer_offset > self.header_len && self.data[self.header_len] == b'g'
    }

    /// Returns the parsed table header.
    pub const fn header(&self) -> &ReftableHeader {
        &self.footer.header
    }

    /// Returns the parsed table footer.
    pub const fn footer(&self) -> &ReftableFooter {
        &self.footer
    }

    /// Returns the table's object format.
    pub const fn format(&self) -> ObjectFormat {
        self.footer.header.format
    }

    /// Returns `true` if the table has neither ref blocks nor log blocks.
    pub const fn is_empty(&self) -> bool {
        self.footer_offset == self.header_len
    }

    /// Looks up a reference record by exact name.
    ///
    /// Uses the ref index when present, or scans ref blocks when unindexed.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if any traversed index or ref
    /// block is malformed.
    pub fn lookup_ref(&self, name: &[u8]) -> Result<Option<ReftableRefRecord>, RefError> {
        if self.ref_end == self.header_len {
            return Ok(None);
        }

        let max_bs = self.ref_max_block_size();
        if self.footer.ref_index_position != 0 {
            let block_pos = self.search_ref_index(name)?;
            let Some(pos) = block_pos else {
                return Ok(None);
            };
            let (block, _) =
                BlockView::parse_at(&self.data, pos, self.ref_end, self.header_len, b'r', max_bs)?;
            return block.lookup_ref(self.format(), self.header().min_update_index, name);
        }

        let mut pos = self.header_len;
        while pos < self.ref_end {
            let (block, block_len) =
                BlockView::parse_at(&self.data, pos, self.ref_end, self.header_len, b'r', max_bs)?;
            if let Some(rec) =
                block.lookup_ref(self.format(), self.header().min_update_index, name)?
            {
                return Ok(Some(rec));
            }
            let Some(next) = self.next_ref_block_pos(pos, block_len)? else {
                break;
            };
            pos = next;
        }

        Ok(None)
    }

    /// Iterates all reference records in this table in sorted name order.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if any ref block or record is
    /// malformed or out of order.
    pub fn iter_refs(&self) -> Result<Vec<ReftableRefRecord>, RefError> {
        let mut records = Vec::new();
        if self.ref_end == self.header_len {
            return Ok(records);
        }

        let max_bs = self.ref_max_block_size();
        let mut pos = self.header_len;
        let mut prev_last: Option<Vec<u8>> = None;

        while pos < self.ref_end {
            if pos > self.header_len
                && self.footer.ref_index_position != 0
                && self.data[pos] == b'i'
            {
                break;
            }
            let (block, block_len) =
                BlockView::parse_at(&self.data, pos, self.ref_end, self.header_len, b'r', max_bs)?;
            block.iter_refs(
                self.format(),
                self.header().min_update_index,
                prev_last.as_deref(),
                &mut records,
            )?;
            if let Some(last) = records.last() {
                prev_last = Some(last.name.clone());
            }
            let Some(next) = self.next_ref_block_pos(pos, block_len)? else {
                break;
            };
            pos = next;
        }

        Ok(records)
    }

    /// Reads all log records for `ref_name` in this table (ordered newest
    /// `update_index` first, as stored in reftable).
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if the log index or any visited
    /// log block is malformed.
    pub fn read_log(&self, ref_name: &[u8]) -> Result<Vec<ReftableLogRecord>, RefError> {
        self.read_log_inner(Some(ref_name))
    }

    /// Reads all log records across all log blocks in this table.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if any log block is malformed.
    pub fn iter_logs(&self) -> Result<Vec<ReftableLogRecord>, RefError> {
        self.read_log_inner(None)
    }

    fn read_log_inner(
        &self,
        target_ref: Option<&[u8]>,
    ) -> Result<Vec<ReftableLogRecord>, RefError> {
        let is_log_only = self.is_log_only();
        if !is_log_only && self.footer.log_position == 0 {
            return Ok(Vec::new());
        }
        let log_start = if is_log_only {
            self.header_len
        } else {
            usize::try_from(self.footer.log_position).map_err(|_| RefError::InvalidReftable {
                reason: "log_position overflow",
            })?
        };
        let log_end = if self.footer.log_index_position != 0 {
            usize::try_from(self.footer.log_index_position).map_err(|_| {
                RefError::InvalidReftable {
                    reason: "log_index_position overflow",
                }
            })?
        } else {
            self.footer_offset
        };

        let start_pos = if let Some(name) = target_ref
            && self.footer.log_index_position != 0
        {
            let Some(pos) = self.search_log_index(name, log_start, log_end)? else {
                return Ok(Vec::new());
            };
            pos
        } else {
            log_start
        };

        let mut records = Vec::new();
        let mut pos = start_pos;
        let mut prev_last: Option<Vec<u8>> = None;
        let mut passed_target = false;

        while pos < log_end {
            if self.footer.log_index_position != 0 && self.data[pos] == b'i' {
                break;
            }
            let header_off = if pos == self.header_len {
                self.header_len
            } else {
                0
            };
            let (framed, consumed) = inflate_log_block(&self.data, pos, log_end, header_off)?;
            let block = BlockView::from_slice(&framed, header_off + 4)?;
            let last_key = block.read_logs(
                self.format(),
                target_ref,
                prev_last.as_deref(),
                &mut records,
                &mut passed_target,
            )?;
            if passed_target {
                break;
            }
            if last_key.is_some() {
                prev_last = last_key;
            }
            pos += consumed;
        }

        if target_ref.is_none()
            && pos != log_end
            && !(self.footer.log_index_position != 0 && self.data.get(pos) == Some(&b'i'))
        {
            return Err(RefError::InvalidReftable {
                reason: "trailing bytes after final log block",
            });
        }

        Ok(records)
    }

    fn ref_max_block_size(&self) -> Option<usize> {
        let bs = self.header().block_size as usize;
        (bs > 0).then_some(bs)
    }

    fn next_ref_block_pos(&self, pos: usize, block_len: usize) -> Result<Option<usize>, RefError> {
        let bs = self.header().block_size as usize;
        let next = if bs > 0 {
            if pos == self.header_len {
                bs
            } else {
                pos.checked_add(bs).ok_or(RefError::InvalidReftable {
                    reason: "ref block offset overflow",
                })?
            }
        } else if pos == self.header_len {
            block_len
        } else {
            pos.checked_add(block_len)
                .ok_or(RefError::InvalidReftable {
                    reason: "ref block offset overflow",
                })?
        };
        if next <= pos {
            return Err(RefError::InvalidReftable {
                reason: "ref block offset failed to advance",
            });
        }
        Ok((next < self.ref_end).then_some(next))
    }

    fn ref_index_end(&self) -> usize {
        let mut end = self.footer_offset;
        for &pos in &[self.footer.obj_position, self.footer.log_position] {
            if pos != 0
                && let Ok(p) = usize::try_from(pos)
            {
                end = end.min(p);
            }
        }
        end
    }

    fn search_ref_index(&self, target: &[u8]) -> Result<Option<usize>, RefError> {
        let idx_start = usize::try_from(self.footer.ref_index_position).map_err(|_| {
            RefError::InvalidReftable {
                reason: "ref_index_position overflow",
            }
        })?;
        let idx_end = self.ref_index_end();
        let mut pos = idx_start;

        for _ in 0..MAX_INDEX_DEPTH {
            let (block, _) =
                BlockView::parse_at(&self.data, pos, idx_end, self.header_len, b'i', None)?;
            let Some(child_u64) = block.lookup_index(target)? else {
                return Ok(None);
            };
            let child = usize::try_from(child_u64).map_err(|_| RefError::InvalidReftable {
                reason: "ref index child position overflow",
            })?;
            let child = if child == 0 { self.header_len } else { child };
            if child < self.header_len || child >= idx_end || child == pos {
                return Err(RefError::InvalidReftable {
                    reason: "ref index child position out of bounds",
                });
            }
            match self.data[child] {
                b'r' => return Ok(Some(child)),
                b'i' => pos = child,
                _ => {
                    return Err(RefError::InvalidReftable {
                        reason: "unexpected block type in ref index",
                    });
                }
            }
        }

        Err(RefError::InvalidReftable {
            reason: "ref index depth exceeded",
        })
    }

    fn search_log_index(
        &self,
        ref_name: &[u8],
        log_start: usize,
        log_end: usize,
    ) -> Result<Option<usize>, RefError> {
        let idx_start = log_end;
        let idx_end = self.footer_offset;
        let mut min_key = Vec::with_capacity(ref_name.len() + 9);
        min_key.extend_from_slice(ref_name);
        min_key.extend_from_slice(&[0u8; 9]);

        let mut pos = idx_start;
        for _ in 0..MAX_INDEX_DEPTH {
            let (block, _) =
                BlockView::parse_at(&self.data, pos, idx_end, self.header_len, b'i', None)?;
            let Some(child_u64) = block.lookup_index(&min_key)? else {
                return Ok(None);
            };
            let child = usize::try_from(child_u64).map_err(|_| RefError::InvalidReftable {
                reason: "log index child position overflow",
            })?;
            let child = if child == 0 && self.is_log_only() {
                self.header_len
            } else {
                child
            };
            if child < log_start || child >= idx_end || child == pos {
                return Err(RefError::InvalidReftable {
                    reason: "log index child position out of bounds",
                });
            }
            match self.data[child] {
                b'g' => return Ok(Some(child)),
                b'i' => pos = child,
                _ => {
                    return Err(RefError::InvalidReftable {
                        reason: "unexpected block type in log index",
                    });
                }
            }
        }

        Err(RefError::InvalidReftable {
            reason: "log index depth exceeded",
        })
    }
}

fn parse_header(data: &[u8]) -> Result<(ReftableHeader, usize, usize), RefError> {
    if data.len() < V1_HEADER_LEN {
        return Err(RefError::InvalidReftable {
            reason: "reftable shorter than header",
        });
    }
    if &data[..4] != REFTABLE_MAGIC {
        return Err(RefError::InvalidReftable {
            reason: "invalid reftable magic bytes",
        });
    }
    let version = data[4];
    let (header_len, footer_len, format) = match version {
        1 => (V1_HEADER_LEN, V1_FOOTER_LEN, ObjectFormat::Sha1),
        2 => {
            if data.len() < V2_HEADER_LEN {
                return Err(RefError::InvalidReftable {
                    reason: "reftable v2 shorter than 28-byte header",
                });
            }
            let fmt = match &data[24..28] {
                b"sha1" => ObjectFormat::Sha1,
                b"s256" => ObjectFormat::Sha256,
                _ => {
                    return Err(RefError::InvalidReftable {
                        reason: "unknown reftable v2 hash_id",
                    });
                }
            };
            (V2_HEADER_LEN, V2_FOOTER_LEN, fmt)
        }
        _ => {
            return Err(RefError::InvalidReftable {
                reason: "unsupported reftable version",
            });
        }
    };

    let block_size = u32::try_from(read_u24(&data[5..8]).ok_or(RefError::InvalidReftable {
        reason: "truncated block_size",
    })?)
    .map_err(|_| RefError::InvalidReftable {
        reason: "block_size overflow",
    })?;
    let min_update_index =
        u64::from_be_bytes(
            data[8..16]
                .try_into()
                .map_err(|_| RefError::InvalidReftable {
                    reason: "truncated min_update_index",
                })?,
        );
    let max_update_index =
        u64::from_be_bytes(
            data[16..24]
                .try_into()
                .map_err(|_| RefError::InvalidReftable {
                    reason: "truncated max_update_index",
                })?,
        );
    if min_update_index > max_update_index {
        return Err(RefError::InvalidReftable {
            reason: "min_update_index exceeds max_update_index",
        });
    }

    Ok((
        ReftableHeader {
            version,
            block_size,
            min_update_index,
            max_update_index,
            format,
        },
        header_len,
        footer_len,
    ))
}

fn parse_footer(
    footer: &[u8],
    file_header: &[u8],
    header: &ReftableHeader,
) -> Result<ReftableFooter, RefError> {
    let header_len = file_header.len();
    if &footer[..header_len] != file_header {
        return Err(RefError::InvalidReftable {
            reason: "footer header copy does not match file header",
        });
    }

    let crc_offset = footer.len() - 4;
    let mut crc = Crc::new();
    crc.update(&footer[..crc_offset]);
    let expected_crc = u32::from_be_bytes(footer[crc_offset..].try_into().map_err(|_| {
        RefError::InvalidReftable {
            reason: "truncated footer CRC-32",
        }
    })?);
    if crc.sum() != expected_crc {
        return Err(RefError::InvalidReftable {
            reason: "footer CRC-32 mismatch",
        });
    }

    let fields = &footer[header_len..crc_offset];
    let read_u64 = |idx: usize| -> u64 {
        let start = idx * 8;
        u64::from_be_bytes(fields[start..start + 8].try_into().unwrap_or([0; 8]))
    };
    let ref_index_position = read_u64(0);
    let obj_field = read_u64(1);
    let obj_position = obj_field >> 5;
    let obj_id_len = (obj_field & 0x1f) as u8;
    let obj_index_position = read_u64(2);
    let log_position = read_u64(3);
    let log_index_position = read_u64(4);

    Ok(ReftableFooter {
        header: header.clone(),
        ref_index_position,
        obj_position,
        obj_id_len,
        obj_index_position,
        log_position,
        log_index_position,
    })
}

fn validate_section_layout(
    footer: &ReftableFooter,
    header_len: usize,
    footer_offset: usize,
    first_block_type: Option<u8>,
) -> Result<usize, RefError> {
    if footer_offset == header_len {
        if footer.ref_index_position != 0
            || footer.obj_position != 0
            || footer.obj_id_len != 0
            || footer.obj_index_position != 0
            || footer.log_position != 0
            || footer.log_index_position != 0
        {
            return Err(RefError::InvalidReftable {
                reason: "empty reftable has non-zero section positions",
            });
        }
        return Ok(header_len);
    }

    let check_pos = |pos: u64| -> Result<Option<usize>, RefError> {
        if pos == 0 {
            return Ok(None);
        }
        let p = usize::try_from(pos).map_err(|_| RefError::InvalidReftable {
            reason: "section position overflow",
        })?;
        if p < header_len || p >= footer_offset {
            return Err(RefError::InvalidReftable {
                reason: "section position out of file bounds",
            });
        }
        Ok(Some(p))
    };

    let ref_idx = check_pos(footer.ref_index_position)?;
    let obj_pos = check_pos(footer.obj_position)?;
    let obj_idx = check_pos(footer.obj_index_position)?;
    let log_pos = check_pos(footer.log_position)?;
    let log_idx = check_pos(footer.log_index_position)?;

    if obj_pos.is_some() {
        let max_id_len = u8::try_from(footer.header.format.raw_len().min(31)).unwrap_or(31);
        if footer.obj_id_len < 2 || footer.obj_id_len > max_id_len {
            return Err(RefError::InvalidReftable {
                reason: "invalid obj_id_len in footer",
            });
        }
    } else if footer.obj_id_len != 0 || obj_idx.is_some() {
        return Err(RefError::InvalidReftable {
            reason: "unexpected object index metadata without object blocks",
        });
    }

    if let (Some(o), Some(oi)) = (obj_pos, obj_idx)
        && oi <= o
    {
        return Err(RefError::InvalidReftable {
            reason: "obj_index_position must follow obj_position",
        });
    }

    if first_block_type == Some(b'g') {
        if ref_idx.is_some() || obj_pos.is_some() {
            return Err(RefError::InvalidReftable {
                reason: "log-only reftable cannot contain ref or obj index",
            });
        }
        if let Some(l) = log_pos
            && l != header_len
        {
            return Err(RefError::InvalidReftable {
                reason: "log-only reftable log_position must be zero or header_len",
            });
        }
        if let Some(li) = log_idx
            && li <= header_len
        {
            return Err(RefError::InvalidReftable {
                reason: "log_index_position must follow log_position",
            });
        }
        return Ok(header_len);
    }

    if log_idx.is_some() && log_pos.is_none() {
        return Err(RefError::InvalidReftable {
            reason: "log_index_position set without log_position",
        });
    }
    if let (Some(l), Some(li)) = (log_pos, log_idx)
        && li <= l
    {
        return Err(RefError::InvalidReftable {
            reason: "log_index_position must follow log_position",
        });
    }

    if let (Some(ri), Some(o)) = (ref_idx, obj_pos)
        && o <= ri
    {
        return Err(RefError::InvalidReftable {
            reason: "obj_position must follow ref_index_position",
        });
    }
    if let Some(l) = log_pos {
        for prev in [ref_idx, obj_pos, obj_idx].into_iter().flatten() {
            if l <= prev {
                return Err(RefError::InvalidReftable {
                    reason: "log_position must follow earlier sections",
                });
            }
        }
    }

    let mut ref_end = footer_offset;
    for pos in [ref_idx, obj_pos, log_pos].into_iter().flatten() {
        ref_end = ref_end.min(pos);
    }

    if ref_end == header_len && (ref_idx.is_some() || obj_pos.is_some()) {
        return Err(RefError::InvalidReftable {
            reason: "log-only reftable cannot contain ref or obj index",
        });
    }

    let bs = footer.header.block_size as usize;
    if ref_end > header_len && bs > 0 && (bs < header_len + 9 || bs > MAX_BLOCK_LEN) {
        return Err(RefError::InvalidReftable {
            reason: "invalid block_size for ref blocks",
        });
    }

    Ok(ref_end)
}

#[cfg(test)]
mod tests;
