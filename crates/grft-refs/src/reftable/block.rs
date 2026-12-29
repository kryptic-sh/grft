//! Block-level parsing and binary search for binary reftables.

use std::io::Read;

use flate2::bufread::ZlibDecoder;
use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use super::{
    ReftableLogRecord,
    ReftableLogValue,
    ReftableRefRecord,
    ReftableRefValue,
};
use crate::RefError;

/// Maximum block length permitted by the reftable format (`2^24 - 1`).
pub(super) const MAX_BLOCK_LEN: usize = 16_777_215;

/// Minimum bytes in a standalone block (`type(1) + len(3) + restart(3) + count(2)`).
const MIN_STANDALONE_BLOCK_LEN: usize = 9;

/// Reads a 24-bit big-endian unsigned integer.
pub(super) fn read_u24(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 3 {
        return None;
    }
    Some(((bytes[0] as usize) << 16) | ((bytes[1] as usize) << 8) | (bytes[2] as usize))
}

/// Decodes a reftable/ofs-delta varint (`((val + 1) << 7) | (b & 0x7f)`)
/// with overflow protection, returning `(value, bytes_consumed)`.
pub(super) fn read_varint(data: &[u8]) -> Option<(u64, usize)> {
    let &first = data.first()?;
    let mut val = u64::from(first & 0x7f);
    let mut idx = 1usize;
    let mut byte = first;
    while byte & 0x80 != 0 {
        byte = *data.get(idx)?;
        idx += 1;
        val = val.checked_add(1)?.checked_mul(128)? | u64::from(byte & 0x7f);
    }
    Some((val, idx))
}

fn read_varint_at(buf: &[u8], cur: &mut usize, end: usize) -> Result<u64, RefError> {
    let (val, used) =
        read_varint(buf.get(*cur..end).unwrap_or_default()).ok_or(RefError::InvalidReftable {
            reason: "truncated or overflowing varint in reftable record",
        })?;
    *cur += used;
    Ok(val)
}

fn read_bytes_at<'a>(
    buf: &'a [u8],
    cur: &mut usize,
    end: usize,
    len: usize,
) -> Result<&'a [u8], RefError> {
    let next = cur.checked_add(len).ok_or(RefError::InvalidReftable {
        reason: "record field length overflow",
    })?;
    if next > end {
        return Err(RefError::InvalidReftable {
            reason: "truncated reftable record field",
        });
    }
    let slice = &buf[*cur..next];
    *cur = next;
    Ok(slice)
}

/// Validated view over a single reftable block (`'r'`, `'i'`, or inflated `'g'`).
pub(super) struct BlockView<'a> {
    buf: &'a [u8],
    records_start: usize,
    records_end: usize,
    restarts_start: usize,
    restart_count: usize,
}

impl<'a> BlockView<'a> {
    /// Parses a raw uncompressed block (`'r'` or `'i'`) starting at `pos` in `data`.
    ///
    /// Returns the validated view and the block's declared `block_len`.
    pub(super) fn parse_at(
        data: &'a [u8],
        pos: usize,
        section_end: usize,
        header_len: usize,
        expected_type: u8,
        max_block_size: Option<usize>,
    ) -> Result<(Self, usize), RefError> {
        if pos >= section_end || section_end > data.len() || section_end - pos < 4 {
            return Err(RefError::InvalidReftable {
                reason: "truncated reftable block header",
            });
        }
        if data[pos] != expected_type {
            return Err(RefError::InvalidReftable {
                reason: "unexpected reftable block type",
            });
        }
        let block_len = read_u24(&data[pos + 1..pos + 4]).ok_or(RefError::InvalidReftable {
            reason: "truncated reftable block length",
        })?;
        if block_len > MAX_BLOCK_LEN {
            return Err(RefError::InvalidReftable {
                reason: "reftable block exceeds maximum length",
            });
        }
        if let Some(max_size) = max_block_size
            && block_len > max_size
        {
            return Err(RefError::InvalidReftable {
                reason: "reftable block exceeds configured block size",
            });
        }

        let is_first = pos == header_len;
        let records_start = if is_first { header_len + 4 } else { 4 };
        let block_end = if is_first {
            if block_len < records_start + 5 {
                return Err(RefError::InvalidReftable {
                    reason: "first reftable block too small",
                });
            }
            block_len
        } else {
            if block_len < MIN_STANDALONE_BLOCK_LEN {
                return Err(RefError::InvalidReftable {
                    reason: "reftable block too small",
                });
            }
            pos.checked_add(block_len)
                .ok_or(RefError::InvalidReftable {
                    reason: "reftable block end overflow",
                })?
        };
        if block_end > section_end {
            return Err(RefError::InvalidReftable {
                reason: "reftable block extends past section boundary",
            });
        }

        let block_slice = if is_first {
            &data[..block_end]
        } else {
            &data[pos..block_end]
        };
        let view = Self::from_slice(block_slice, records_start)?;
        Ok((view, block_len))
    }

    /// Wraps an already-framed block slice (`buf[..block_len]`) with `records_start`.
    pub(super) fn from_slice(buf: &'a [u8], records_start: usize) -> Result<Self, RefError> {
        if buf.len() < records_start + 5 {
            return Err(RefError::InvalidReftable {
                reason: "reftable block shorter than minimum layout",
            });
        }
        let restart_count =
            usize::from(u16::from_be_bytes([buf[buf.len() - 2], buf[buf.len() - 1]]));
        if restart_count == 0 {
            return Err(RefError::InvalidReftable {
                reason: "reftable block has zero restarts",
            });
        }
        let restarts_bytes = restart_count
            .checked_mul(3)
            .and_then(|n| n.checked_add(2))
            .ok_or(RefError::InvalidReftable {
                reason: "restart table size overflow",
            })?;
        let restarts_start =
            buf.len()
                .checked_sub(restarts_bytes)
                .ok_or(RefError::InvalidReftable {
                    reason: "restart table exceeds block size",
                })?;
        if restarts_start <= records_start {
            return Err(RefError::InvalidReftable {
                reason: "restart table overlaps block header",
            });
        }

        let mut prev_off = None;
        for idx in 0..restart_count {
            let entry_pos = restarts_start + idx * 3;
            let off =
                read_u24(&buf[entry_pos..entry_pos + 3]).ok_or(RefError::InvalidReftable {
                    reason: "truncated restart offset",
                })?;
            if idx == 0 && off != records_start {
                return Err(RefError::InvalidReftable {
                    reason: "first restart offset does not point to first record",
                });
            }
            if off < records_start || off >= restarts_start {
                return Err(RefError::InvalidReftable {
                    reason: "restart offset out of block record bounds",
                });
            }
            if let Some(prev) = prev_off
                && off <= prev
            {
                return Err(RefError::InvalidReftable {
                    reason: "restart offsets are not strictly ascending",
                });
            }
            prev_off = Some(off);
        }

        Ok(Self {
            buf,
            records_start,
            records_end: restarts_start,
            restarts_start,
            restart_count,
        })
    }

    fn restart_offset(&self, idx: usize) -> usize {
        let pos = self.restarts_start + idx * 3;
        read_u24(&self.buf[pos..pos + 3]).unwrap_or(self.records_end)
    }

    fn key_at_restart(&self, idx: usize) -> Result<&'a [u8], RefError> {
        let mut cur = self.restart_offset(idx);
        let prefix_len = read_varint_at(self.buf, &mut cur, self.records_end)?;
        if prefix_len != 0 {
            return Err(RefError::InvalidReftable {
                reason: "restart record must have zero prefix length",
            });
        }
        let tag = read_varint_at(self.buf, &mut cur, self.records_end)?;
        let suffix_len = usize::try_from(tag >> 3).map_err(|_| RefError::InvalidReftable {
            reason: "restart suffix length overflow",
        })?;
        read_bytes_at(self.buf, &mut cur, self.records_end, suffix_len)
    }

    /// Returns the largest restart index whose key is `<= target`, or `0` if
    /// all restart keys exceed `target`.
    fn find_restart_floor(&self, target: &[u8]) -> Result<usize, RefError> {
        let mut lo = 0usize;
        let mut hi = self.restart_count;
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if self.key_at_restart(mid)? <= target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    }

    /// Looks up an exact reference name inside this `'r'` block.
    pub(super) fn lookup_ref(
        &self,
        format: ObjectFormat,
        min_update_index: u64,
        target: &[u8],
    ) -> Result<Option<ReftableRefRecord>, RefError> {
        let restart_idx = self.find_restart_floor(target)?;
        let mut cur = self.restart_offset(restart_idx);
        let mut prev_key = Vec::new();
        let mut has_prev = false;

        while cur < self.records_end {
            let rec = decode_ref_record(
                self.buf,
                &mut cur,
                self.records_end,
                format,
                min_update_index,
                &prev_key,
                has_prev,
            )?;
            match rec.name.as_slice().cmp(target) {
                std::cmp::Ordering::Equal => return Ok(Some(rec)),
                std::cmp::Ordering::Greater => return Ok(None),
                std::cmp::Ordering::Less => {
                    prev_key = rec.name;
                    has_prev = true;
                }
            }
        }

        Ok(None)
    }

    /// Decodes every reference record in this `'r'` block in sorted order.
    pub(super) fn iter_refs(
        &self,
        format: ObjectFormat,
        min_update_index: u64,
        prev_block_last: Option<&[u8]>,
        out: &mut Vec<ReftableRefRecord>,
    ) -> Result<(), RefError> {
        let mut cur = self.records_start;
        let mut prev_key = Vec::new();
        let mut has_prev = false;

        while cur < self.records_end {
            let rec = decode_ref_record(
                self.buf,
                &mut cur,
                self.records_end,
                format,
                min_update_index,
                &prev_key,
                has_prev,
            )?;
            if !has_prev
                && let Some(prev) = prev_block_last
                && rec.name.as_slice() <= prev
            {
                return Err(RefError::InvalidReftable {
                    reason: "reftable ref blocks are not strictly ordered",
                });
            }
            prev_key.clone_from(&rec.name);
            has_prev = true;
            out.push(rec);
        }

        Ok(())
    }

    /// Looks up the child block position for `target` in an `'i'` index block.
    pub(super) fn lookup_index(&self, target: &[u8]) -> Result<Option<u64>, RefError> {
        let restart_idx = self.find_restart_floor(target)?;
        let mut cur = self.restart_offset(restart_idx);
        let mut prev_key = Vec::new();
        let mut has_prev = false;

        while cur < self.records_end {
            let (key, rec_type) =
                decode_key(self.buf, &mut cur, self.records_end, &prev_key, has_prev)?;
            if rec_type != 0 {
                return Err(RefError::InvalidReftable {
                    reason: "unexpected record type in index block",
                });
            }
            let block_pos = read_varint_at(self.buf, &mut cur, self.records_end)?;
            if key.as_slice() >= target {
                return Ok(Some(block_pos));
            }
            prev_key = key;
            has_prev = true;
        }

        Ok(None)
    }

    /// Reads log records from this inflated `'g'` block.
    ///
    /// When `target_ref` is `Some(name)`, returns matching entries and sets
    /// `*passed_target = true` once a key sorting after `name` is encountered.
    pub(super) fn read_logs(
        &self,
        format: ObjectFormat,
        target_ref: Option<&[u8]>,
        prev_block_last: Option<&[u8]>,
        out: &mut Vec<ReftableLogRecord>,
        passed_target: &mut bool,
    ) -> Result<Option<Vec<u8>>, RefError> {
        let mut cur = if let Some(name) = target_ref {
            let mut min_key = Vec::with_capacity(name.len() + 9);
            min_key.extend_from_slice(name);
            min_key.extend_from_slice(&[0u8; 9]);
            let restart_idx = self.find_restart_floor(&min_key)?;
            self.restart_offset(restart_idx)
        } else {
            self.records_start
        };

        let mut prev_key = Vec::new();
        let mut has_prev = false;
        let check_cross_block = cur == self.records_start;

        while cur < self.records_end {
            let (key, log_type) =
                decode_key(self.buf, &mut cur, self.records_end, &prev_key, has_prev)?;
            if !has_prev
                && check_cross_block
                && let Some(prev) = prev_block_last
                && key.as_slice() <= prev
            {
                return Err(RefError::InvalidReftable {
                    reason: "reftable log blocks are not strictly ordered",
                });
            }
            let rec =
                decode_log_payload(self.buf, &mut cur, self.records_end, format, &key, log_type)?;

            if let Some(target) = target_ref {
                match rec.ref_name.as_slice().cmp(target) {
                    std::cmp::Ordering::Less => {}
                    std::cmp::Ordering::Equal => out.push(rec),
                    std::cmp::Ordering::Greater => {
                        *passed_target = true;
                        prev_key = key;
                        return Ok(Some(prev_key));
                    }
                }
            } else {
                out.push(rec);
            }

            prev_key = key;
            has_prev = true;
        }

        Ok(has_prev.then_some(prev_key))
    }
}

/// Inflates a zlib-compressed `'g'` log block at `pos` up to `log_end`.
///
/// When the log block is the first block in a log-only table (`header_off ==
/// header_len`), `block_len` and internal `restart_offset` values include the
/// file header bytes. Returns `(framed_block, compressed_total_bytes)` where
/// `framed_block` is prefixed with `header_off + 4` bytes so offsets inside the
/// block match the spec directly.
pub(super) fn inflate_log_block(
    data: &[u8],
    pos: usize,
    log_end: usize,
    header_off: usize,
) -> Result<(Vec<u8>, usize), RefError> {
    if pos >= log_end || log_end > data.len() || log_end - pos < 5 {
        return Err(RefError::InvalidReftable {
            reason: "truncated log block header",
        });
    }
    if data[pos] != b'g' {
        return Err(RefError::InvalidReftable {
            reason: "expected log block type 'g'",
        });
    }
    let block_len = read_u24(&data[pos + 1..pos + 4]).ok_or(RefError::InvalidReftable {
        reason: "truncated log block length",
    })?;
    let prefix_len = header_off + 4;
    if block_len < prefix_len + 5 || block_len > MAX_BLOCK_LEN {
        return Err(RefError::InvalidReftable {
            reason: "invalid inflated log block length",
        });
    }

    let payload_len = block_len - prefix_len;
    let compressed = &data[pos + 4..log_end];
    let mut framed = Vec::with_capacity(prefix_len + payload_len.min(64 * 1024));
    if header_off > 0 {
        let start = pos
            .checked_sub(header_off)
            .ok_or(RefError::InvalidReftable {
                reason: "log block header offset out of bounds",
            })?;
        framed.extend_from_slice(&data[start..pos]);
    }
    framed.extend_from_slice(&data[pos..pos + 4]);

    let mut decoder = ZlibDecoder::new(compressed);
    let read_limit = (payload_len as u64).saturating_add(1);
    if decoder
        .by_ref()
        .take(read_limit)
        .read_to_end(&mut framed)
        .is_err()
    {
        return Err(RefError::InvalidReftable {
            reason: "corrupt zlib stream in reftable log block",
        });
    }
    if framed.len() != block_len {
        return Err(RefError::InvalidReftable {
            reason: "reftable log block inflated length mismatch",
        });
    }

    let total_in = usize::try_from(decoder.total_in()).map_err(|_| RefError::InvalidReftable {
        reason: "log block compressed size overflow",
    })?;
    if total_in == 0 || total_in > compressed.len() {
        return Err(RefError::InvalidReftable {
            reason: "invalid compressed span in reftable log block",
        });
    }

    Ok((framed, 4 + total_in))
}

fn decode_key(
    buf: &[u8],
    cur: &mut usize,
    end: usize,
    prev_key: &[u8],
    has_prev: bool,
) -> Result<(Vec<u8>, u8), RefError> {
    let prefix_len =
        usize::try_from(read_varint_at(buf, cur, end)?).map_err(|_| RefError::InvalidReftable {
            reason: "prefix length overflow",
        })?;
    if !has_prev && prefix_len != 0 {
        return Err(RefError::InvalidReftable {
            reason: "first record at restart must have zero prefix length",
        });
    }
    if prefix_len > prev_key.len() {
        return Err(RefError::InvalidReftable {
            reason: "prefix length exceeds previous record key",
        });
    }

    let tag = read_varint_at(buf, cur, end)?;
    let suffix_len = usize::try_from(tag >> 3).map_err(|_| RefError::InvalidReftable {
        reason: "suffix length overflow",
    })?;
    let record_type = (tag & 0x7) as u8;
    let suffix = read_bytes_at(buf, cur, end, suffix_len)?;

    let total_len = prefix_len
        .checked_add(suffix_len)
        .filter(|&len| len <= MAX_BLOCK_LEN)
        .ok_or(RefError::InvalidReftable {
            reason: "reftable key length overflow",
        })?;
    let mut key = Vec::with_capacity(total_len);
    key.extend_from_slice(&prev_key[..prefix_len]);
    key.extend_from_slice(suffix);

    if has_prev && key.as_slice() <= prev_key {
        return Err(RefError::InvalidReftable {
            reason: "reftable record keys are not strictly ascending",
        });
    }

    Ok((key, record_type))
}

fn decode_ref_record(
    buf: &[u8],
    cur: &mut usize,
    end: usize,
    format: ObjectFormat,
    min_update_index: u64,
    prev_key: &[u8],
    has_prev: bool,
) -> Result<ReftableRefRecord, RefError> {
    let (name, value_type) = decode_key(buf, cur, end, prev_key, has_prev)?;
    if name.is_empty() {
        return Err(RefError::InvalidReftable {
            reason: "empty reference name in ref record",
        });
    }
    let delta = read_varint_at(buf, cur, end)?;
    let update_index = min_update_index
        .checked_add(delta)
        .ok_or(RefError::InvalidReftable {
            reason: "update_index overflow in ref record",
        })?;

    let raw_len = format.raw_len();
    let value = match value_type {
        0x0 => ReftableRefValue::Deletion,
        0x1 => {
            let bytes = read_bytes_at(buf, cur, end, raw_len)?;
            let oid = ObjectId::from_bytes(format, bytes)?;
            ReftableRefValue::Direct(oid)
        }
        0x2 => {
            let oid_bytes = read_bytes_at(buf, cur, end, raw_len)?;
            let peeled_bytes = read_bytes_at(buf, cur, end, raw_len)?;
            let oid = ObjectId::from_bytes(format, oid_bytes)?;
            let peeled = ObjectId::from_bytes(format, peeled_bytes)?;
            ReftableRefValue::Peeled { oid, peeled }
        }
        0x3 => {
            let target_len = usize::try_from(read_varint_at(buf, cur, end)?).map_err(|_| {
                RefError::InvalidReftable {
                    reason: "symbolic ref target length overflow",
                }
            })?;
            if target_len == 0 {
                return Err(RefError::InvalidReftable {
                    reason: "empty symbolic ref target",
                });
            }
            let target = read_bytes_at(buf, cur, end, target_len)?;
            ReftableRefValue::Symbolic(target.to_vec())
        }
        _ => {
            return Err(RefError::InvalidReftable {
                reason: "unsupported ref value type in reftable",
            });
        }
    };

    Ok(ReftableRefRecord {
        name,
        update_index,
        value,
    })
}

fn decode_log_payload(
    buf: &[u8],
    cur: &mut usize,
    end: usize,
    format: ObjectFormat,
    key: &[u8],
    log_type: u8,
) -> Result<ReftableLogRecord, RefError> {
    if key.len() < 10 {
        return Err(RefError::InvalidReftable {
            reason: "log record key too short",
        });
    }
    let sep_pos = key.len() - 9;
    if key[sep_pos] != 0 || key[..sep_pos].contains(&0) {
        return Err(RefError::InvalidReftable {
            reason: "invalid refname/update_index separator in log key",
        });
    }
    let ref_name = key[..sep_pos].to_vec();
    let rev_bytes: [u8; 8] =
        key[sep_pos + 1..]
            .try_into()
            .map_err(|_| RefError::InvalidReftable {
                reason: "invalid reverse update_index in log key",
            })?;
    let update_index = !u64::from_be_bytes(rev_bytes);

    let raw_len = format.raw_len();
    let value = match log_type {
        0x0 => ReftableLogValue::Deletion,
        0x1 => {
            let old_bytes = read_bytes_at(buf, cur, end, raw_len)?;
            let new_bytes = read_bytes_at(buf, cur, end, raw_len)?;
            let old_oid = ObjectId::from_bytes(format, old_bytes)?;
            let new_oid = ObjectId::from_bytes(format, new_bytes)?;

            let name_len = usize::try_from(read_varint_at(buf, cur, end)?).map_err(|_| {
                RefError::InvalidReftable {
                    reason: "log committer name length overflow",
                }
            })?;
            let name = read_bytes_at(buf, cur, end, name_len)?.to_vec();

            let email_len = usize::try_from(read_varint_at(buf, cur, end)?).map_err(|_| {
                RefError::InvalidReftable {
                    reason: "log committer email length overflow",
                }
            })?;
            let email = read_bytes_at(buf, cur, end, email_len)?.to_vec();

            let time_seconds = read_varint_at(buf, cur, end)?;
            let tz_bytes = read_bytes_at(buf, cur, end, 2)?;
            let tz_offset = i16::from_be_bytes([tz_bytes[0], tz_bytes[1]]);

            let msg_len = usize::try_from(read_varint_at(buf, cur, end)?).map_err(|_| {
                RefError::InvalidReftable {
                    reason: "log message length overflow",
                }
            })?;
            let message = read_bytes_at(buf, cur, end, msg_len)?.to_vec();

            ReftableLogValue::Update {
                old_oid,
                new_oid,
                name,
                email,
                time_seconds,
                tz_offset,
                message,
            }
        }
        _ => {
            return Err(RefError::InvalidReftable {
                reason: "unsupported log record type in reftable",
            });
        }
    };

    Ok(ReftableLogRecord {
        ref_name,
        update_index,
        value,
    })
}
