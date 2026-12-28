//! Git packfile delta header parsing and delta application.

use std::io;

use crate::OdbError;

/// Upper bound on initial `Vec::with_capacity` when constructing a delta target,
/// so a truncated delta claiming a large result size cannot trigger OOM.
const INITIAL_DELTA_CAPACITY_MAX_BYTES: usize = 64 * 1024;

/// Parses the `(base_size, result_size)` varint pair at the start of an
/// uncompressed git delta buffer.
///
/// # Errors
///
/// Returns [`OdbError::InvalidDelta`] if either varint is truncated or
/// overflows `u64`.
pub fn read_delta_header(delta: &[u8]) -> Result<(u64, u64), OdbError> {
    let mut pos = 0;
    let base_size = read_varint(delta, &mut pos)?;
    let result_size = read_varint(delta, &mut pos)?;
    Ok((base_size, result_size))
}

/// Reads the `(base_size, result_size)` varint pair from a streaming reader
/// without reading the rest of the delta instructions.
pub(crate) fn read_delta_header_from_reader<R: io::Read>(
    mut reader: R,
) -> Result<(u64, u64), OdbError> {
    let base_size = read_varint_reader(&mut reader)?;
    let result_size = read_varint_reader(&mut reader)?;
    Ok((base_size, result_size))
}

/// Applies an uncompressed git `delta` to `base`, enforcing `max_bytes`
/// before allocating target storage.
///
/// # Errors
///
/// Returns [`OdbError::DeltaBaseSizeMismatch`] if the delta's recorded base size
/// differs from `base.len()`, [`OdbError::TooLarge`] if the recorded result
/// size exceeds `max_bytes`, or [`OdbError::InvalidDelta`] if the delta stream
/// is truncated, overflows, contains an invalid opcode, copies out of bounds,
/// or produces the wrong number of bytes.
pub fn apply_delta(base: &[u8], delta: &[u8], max_bytes: usize) -> Result<Vec<u8>, OdbError> {
    let mut pos = 0;
    let base_size = read_varint(delta, &mut pos)?;
    let result_size = read_varint(delta, &mut pos)?;

    if base_size != base.len() as u64 {
        return Err(OdbError::DeltaBaseSizeMismatch {
            expected: base_size,
            actual: base.len(),
        });
    }
    if result_size > max_bytes as u64 {
        return Err(OdbError::TooLarge {
            size: result_size,
            max: max_bytes,
        });
    }
    let target_len = usize::try_from(result_size).map_err(|_| OdbError::TooLarge {
        size: result_size,
        max: max_bytes,
    })?;

    let mut out = Vec::with_capacity(target_len.min(INITIAL_DELTA_CAPACITY_MAX_BYTES));

    while pos < delta.len() {
        let cmd = delta[pos];
        pos += 1;

        if cmd == 0 {
            return Err(OdbError::InvalidDelta("reserved opcode 0"));
        }

        if cmd & 0x80 != 0 {
            let mut cp_off = 0u64;
            let mut cp_size = 0u64;

            for bit in 0..4u32 {
                if cmd & (1 << bit) != 0 {
                    let &b = delta
                        .get(pos)
                        .ok_or(OdbError::InvalidDelta("truncated copy offset"))?;
                    pos += 1;
                    cp_off |= u64::from(b) << (bit * 8);
                }
            }
            for bit in 0..3u32 {
                if cmd & (1 << (4 + bit)) != 0 {
                    let &b = delta
                        .get(pos)
                        .ok_or(OdbError::InvalidDelta("truncated copy size"))?;
                    pos += 1;
                    cp_size |= u64::from(b) << (bit * 8);
                }
            }
            if cp_size == 0 {
                cp_size = 0x10000;
            }

            let end_off = cp_off
                .checked_add(cp_size)
                .ok_or(OdbError::InvalidDelta("copy range overflow"))?;
            if end_off > base.len() as u64 {
                return Err(OdbError::InvalidDelta("copy range exceeds base object"));
            }
            let next_len = (out.len() as u64)
                .checked_add(cp_size)
                .ok_or(OdbError::InvalidDelta("output size overflow"))?;
            if next_len > result_size {
                return Err(OdbError::InvalidDelta(
                    "output exceeds declared result size",
                ));
            }
            out.extend_from_slice(&base[cp_off as usize..end_off as usize]);
        } else {
            let len = usize::from(cmd);
            let end_pos = pos
                .checked_add(len)
                .ok_or(OdbError::InvalidDelta("literal length overflow"))?;
            let literal = delta
                .get(pos..end_pos)
                .ok_or(OdbError::InvalidDelta("truncated literal insert"))?;
            pos = end_pos;

            if out.len() + len > target_len {
                return Err(OdbError::InvalidDelta(
                    "output exceeds declared result size",
                ));
            }
            out.extend_from_slice(literal);
        }
    }

    if out.len() != target_len {
        return Err(OdbError::InvalidDelta(
            "delta ended before reaching declared result size",
        ));
    }

    Ok(out)
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64, OdbError> {
    let mut val = 0u64;
    let mut shift = 0u32;
    loop {
        let &b = bytes
            .get(*pos)
            .ok_or(OdbError::InvalidDelta("truncated varint"))?;
        *pos += 1;
        let chunk = u64::from(b & 0x7f);
        let shifted = chunk
            .checked_shl(shift)
            .filter(|&s| (s >> shift) == chunk)
            .ok_or(OdbError::InvalidDelta("varint overflow"))?;
        val |= shifted;
        if b & 0x80 == 0 {
            return Ok(val);
        }
        shift += 7;
    }
}

fn read_varint_reader<R: io::Read>(reader: &mut R) -> Result<u64, OdbError> {
    let mut val = 0u64;
    let mut shift = 0u32;
    loop {
        let mut byte = [0u8; 1];
        let n = loop {
            match reader.read(&mut byte) {
                Ok(n) => break n,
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
        };
        if n == 0 {
            return Err(OdbError::InvalidDelta("truncated delta header"));
        }
        let b = byte[0];
        let chunk = u64::from(b & 0x7f);
        let shifted = chunk
            .checked_shl(shift)
            .filter(|&s| (s >> shift) == chunk)
            .ok_or(OdbError::InvalidDelta("varint overflow"))?;
        val |= shifted;
        if b & 0x80 == 0 {
            return Ok(val);
        }
        shift += 7;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_delta,
        read_delta_header,
    };
    use crate::{
        DEFAULT_OBJECT_MAX_BYTES,
        OdbError,
    };

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    #[test]
    fn applies_mixed_copy_and_insert_instructions() {
        let base = b"hello world from git pack delta!";
        let mut delta = Vec::new();
        encode_varint(base.len() as u64, &mut delta);
        encode_varint(20, &mut delta);
        // Copy 6 bytes at offset 0 ("hello "): cmd = 0x80 | 0x10 (size0) = 0x90, size0 = 6.
        delta.push(0x90);
        delta.push(6);
        // Insert 5 bytes ("rust ").
        delta.push(5);
        delta.extend_from_slice(b"rust ");
        // Copy 9 bytes at offset 12 ("from git "): cmd = 0x80 | 0x01 (off0) | 0x10 (size0) = 0x91.
        delta.push(0x91);
        delta.push(12);
        delta.push(9);

        assert_eq!(read_delta_header(&delta).unwrap(), (base.len() as u64, 20));
        let result = apply_delta(base, &delta, DEFAULT_OBJECT_MAX_BYTES).unwrap();
        assert_eq!(result, b"hello rust from git ");
    }

    #[test]
    fn copy_with_omitted_size_copies_64_kib() {
        let mut base = vec![0x42u8; 0x10000 + 10];
        base[5] = 0x99;
        let mut delta = Vec::new();
        encode_varint(base.len() as u64, &mut delta);
        encode_varint(0x10000, &mut delta);
        // cmd = 0x80: offset=0, size=0 -> 0x10000 bytes.
        delta.push(0x80);

        let result = apply_delta(&base, &delta, DEFAULT_OBJECT_MAX_BYTES).unwrap();
        assert_eq!(result.len(), 0x10000);
        assert_eq!(result[..], base[..0x10000]);
    }

    #[test]
    fn copy_with_sparse_offset_and_size_bytes_decodes_in_place() {
        let mut base = vec![b'.'; 0x1_0005];
        base[0x1_0000..0x1_0003].copy_from_slice(b"XYZ");
        let mut delta = Vec::new();
        encode_varint(base.len() as u64, &mut delta);
        encode_varint(3, &mut delta);
        // offset3 (bit 2 = 0x04) = 0x01 -> offset 0x0001_0000; size0 (bit 4 = 0x10) = 3.
        delta.push(0x80 | 0x04 | 0x10);
        delta.push(0x01);
        delta.push(3);

        let result = apply_delta(&base, &delta, DEFAULT_OBJECT_MAX_BYTES).unwrap();
        assert_eq!(result, b"XYZ");
    }

    #[test]
    fn rejects_invalid_deltas_and_prevents_oom() {
        // Base size mismatch.
        assert!(matches!(
            apply_delta(b"abc", &[4, 0], DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::DeltaBaseSizeMismatch {
                expected: 4,
                actual: 3
            })
        ));

        // Result size exceeds max_bytes before allocating (including u64::MAX).
        let mut hostile = Vec::new();
        encode_varint(0, &mut hostile);
        encode_varint(u64::MAX, &mut hostile);
        assert!(matches!(
            apply_delta(b"", &hostile, DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::TooLarge {
                size: u64::MAX,
                max: DEFAULT_OBJECT_MAX_BYTES
            })
        ));

        // Truncated delta claiming 64 MiB must not OOM and reports InvalidDelta.
        let mut truncated_huge = Vec::new();
        encode_varint(0, &mut truncated_huge);
        encode_varint(64 * 1024 * 1024, &mut truncated_huge);
        truncated_huge.extend_from_slice(&[1, b'a']);
        assert!(matches!(
            apply_delta(b"", &truncated_huge, DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::InvalidDelta(_))
        ));

        // Reserved opcode 0.
        assert!(matches!(
            apply_delta(b"", &[0, 1, 0], DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::InvalidDelta("reserved opcode 0"))
        ));

        // Varint overflow (10 continuation bytes).
        assert!(matches!(
            apply_delta(b"", &[0x80; 11], DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::InvalidDelta("varint overflow"))
        ));

        // Copy out of bounds.
        assert!(matches!(
            apply_delta(b"ab", &[2, 3, 0x90, 3], DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::InvalidDelta("copy range exceeds base object"))
        ));

        // Output exceeds declared result size.
        assert!(matches!(
            apply_delta(b"", &[0, 1, 2, b'a', b'b'], DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::InvalidDelta(
                "output exceeds declared result size"
            ))
        ));
    }
}
