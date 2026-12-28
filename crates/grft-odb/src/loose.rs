//! Zlib-compressed loose git object decoding.

use std::io;

use flate2::bufread::ZlibDecoder;
use grft_hash::{
    Hasher,
    ObjectFormat,
    ObjectId,
};
use grft_object::ObjectType;

use crate::{
    HEADER_MAX_BYTES,
    ObjectHeader,
    OdbError,
    RawObject,
};

/// Upper bound on initial `Vec::with_capacity` when reading a loose object body,
/// so a hostile header claiming a huge size in a tiny stream cannot trigger OOM.
const INITIAL_BODY_CAPACITY_MAX_BYTES: usize = 64 * 1024;

/// Decodes only the `<type> <size>\0` header of a zlib-compressed loose object
/// without decompressing the full object payload.
///
/// # Errors
///
/// Returns [`OdbError`] if zlib decompression fails, the header exceeds
/// [`HEADER_MAX_BYTES`] without a NUL byte, the stream ends before NUL, or
/// the type or size in the header is malformed.
pub fn decode_loose_header<R: io::Read>(reader: R) -> Result<ObjectHeader, OdbError> {
    let mut decoder = ZlibDecoder::new(io::BufReader::new(reader));
    let mut header_buf = [0u8; HEADER_MAX_BYTES];
    let nul_idx = read_loose_header_bytes(&mut decoder, &mut header_buf)?;
    parse_loose_header(&header_buf[..nul_idx])
}

/// Decodes a zlib-compressed loose git object, validating its header, size
/// bound, exact payload length, zlib trailer, and content hash.
///
/// Rejects objects whose declared size exceeds `max_bytes` before allocating
/// payload storage, and caps initial buffer reservation to avoid OOM on
/// truncated hostile streams.
///
/// # Errors
///
/// Returns [`OdbError`] if zlib decompression fails, the header is malformed,
/// the declared size exceeds `max_bytes`, the decompressed body is shorter or
/// longer than declared, trailing bytes remain after the zlib stream, or
/// hashing detects a SHA-1 collision.
pub fn decode_loose_object<R: io::Read>(
    format: ObjectFormat,
    reader: R,
    max_bytes: usize,
) -> Result<(ObjectId, RawObject), OdbError> {
    let mut decoder = ZlibDecoder::new(io::BufReader::new(reader));
    let mut header_buf = [0u8; HEADER_MAX_BYTES];
    let nul_idx = read_loose_header_bytes(&mut decoder, &mut header_buf)?;
    let header = parse_loose_header(&header_buf[..nul_idx])?;

    if header.size > max_bytes as u64 {
        return Err(OdbError::TooLarge {
            size: header.size,
            max: max_bytes,
        });
    }
    let declared_size = usize::try_from(header.size).map_err(|_| OdbError::TooLarge {
        size: header.size,
        max: max_bytes,
    })?;

    let mut hasher = Hasher::new(format);
    hasher.update(&header_buf[..=nul_idx]);

    let mut data = Vec::with_capacity(declared_size.min(INITIAL_BODY_CAPACITY_MAX_BYTES));
    let mut chunk = [0u8; 8192];
    loop {
        let n = read_retry(&mut decoder, &mut chunk)?;
        if n == 0 {
            break;
        }
        let remaining = declared_size - data.len();
        if n > remaining {
            return Err(OdbError::TrailingData {
                expected: header.size,
            });
        }
        data.extend_from_slice(&chunk[..n]);
        hasher.update(&chunk[..n]);
    }

    if data.len() < declared_size {
        return Err(OdbError::Truncated {
            expected: header.size,
            actual: data.len() as u64,
        });
    }

    let mut inner = decoder.into_inner();
    if has_trailing_bytes(&mut inner)? {
        return Err(OdbError::TrailingStreamData);
    }

    let oid = hasher.finalize()?;
    Ok((
        oid,
        RawObject {
            kind: header.kind,
            data,
        },
    ))
}

/// Reads decompressed header bytes up to and including the NUL terminator.
fn read_loose_header_bytes<R: io::BufRead>(
    decoder: &mut ZlibDecoder<R>,
    buf: &mut [u8; HEADER_MAX_BYTES],
) -> Result<usize, OdbError> {
    for (idx, slot) in buf.iter_mut().enumerate() {
        let mut byte = [0u8; 1];
        if read_retry(decoder, &mut byte)? == 0 {
            return Err(OdbError::UnterminatedHeader);
        }
        *slot = byte[0];
        if byte[0] == b'\0' {
            return Ok(idx);
        }
    }
    Err(OdbError::HeaderTooLong {
        max: HEADER_MAX_BYTES,
    })
}

/// Parses `<type> <size>` (without the trailing NUL).
fn parse_loose_header(header: &[u8]) -> Result<ObjectHeader, OdbError> {
    let Some(space) = header.iter().position(|&b| b == b' ') else {
        return Err(OdbError::MalformedHeader);
    };
    let kind = ObjectType::from_bytes(&header[..space])?;
    let size = parse_decimal_u64(&header[space + 1..])?;
    Ok(ObjectHeader { kind, size })
}

/// Parses a canonical non-negative decimal integer (`0`, or `[1-9][0-9]*`).
fn parse_decimal_u64(bytes: &[u8]) -> Result<u64, OdbError> {
    if bytes.is_empty() {
        return Err(OdbError::InvalidSize);
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        return Err(OdbError::InvalidSize);
    }
    let mut value = 0u64;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return Err(OdbError::InvalidSize);
        }
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(b - b'0')))
            .ok_or(OdbError::InvalidSize)?;
    }
    Ok(value)
}

fn read_retry<R: io::Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, OdbError> {
    loop {
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(classify_read_error(err)),
        }
    }
}

fn has_trailing_bytes<R: io::BufRead>(reader: &mut R) -> Result<bool, OdbError> {
    loop {
        match reader.fill_buf() {
            Ok(buf) => return Ok(!buf.is_empty()),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(OdbError::Io(err)),
        }
    }
}

fn classify_read_error(err: io::Error) -> OdbError {
    match err.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof => {
            OdbError::Decompress(err)
        }
        _ => OdbError::Io(err),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use grft_hash::{
        ObjectFormat,
        ObjectId,
    };
    use grft_object::ObjectType;

    use super::{
        decode_loose_header,
        decode_loose_object,
    };
    use crate::{
        DEFAULT_OBJECT_MAX_BYTES,
        HEADER_MAX_BYTES,
        ObjectHeader,
        OdbError,
    };

    fn compress(raw: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }

    fn oid(format: ObjectFormat, hex: &str) -> ObjectId {
        ObjectId::from_hex(format, hex.as_bytes()).unwrap()
    }

    #[test]
    fn decodes_all_four_object_types_in_both_formats() {
        let sha1_tree_oid = oid(
            ObjectFormat::Sha1,
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        );
        let sha256_tree_oid = oid(
            ObjectFormat::Sha256,
            "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
        );

        let sha1_commit_body = format!(
            "tree {sha1_tree_oid}\n\
             author A U Thor <author@example.com> 0 +0000\n\
             committer A U Thor <author@example.com> 0 +0000\n\
             \n\
             msg\n"
        );
        let sha256_commit_body = format!(
            "tree {sha256_tree_oid}\n\
             author A U Thor <author@example.com> 0 +0000\n\
             committer A U Thor <author@example.com> 0 +0000\n\
             \n\
             msg\n"
        );
        let sha1_tag_body = format!(
            "object {sha1_tree_oid}\n\
             type tree\n\
             tag v1\n\
             tagger A U Thor <author@example.com> 0 +0000\n\
             \n\
             tag msg\n"
        );
        let sha256_tag_body = format!(
            "object {sha256_tree_oid}\n\
             type tree\n\
             tag v1\n\
             tagger A U Thor <author@example.com> 0 +0000\n\
             \n\
             tag msg\n"
        );

        let cases: Vec<(ObjectFormat, ObjectType, &[u8], ObjectId)> = vec![
            (
                ObjectFormat::Sha1,
                ObjectType::Blob,
                b"hello\n",
                oid(
                    ObjectFormat::Sha1,
                    "ce013625030ba8dba906f756967f9e9ca394464a",
                ),
            ),
            (
                ObjectFormat::Sha256,
                ObjectType::Blob,
                b"hello\n",
                oid(
                    ObjectFormat::Sha256,
                    "2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4",
                ),
            ),
            (ObjectFormat::Sha1, ObjectType::Tree, b"", sha1_tree_oid),
            (ObjectFormat::Sha256, ObjectType::Tree, b"", sha256_tree_oid),
            (
                ObjectFormat::Sha1,
                ObjectType::Commit,
                sha1_commit_body.as_bytes(),
                oid(
                    ObjectFormat::Sha1,
                    "28ce33cd971c75ff0050d386244c35d7dfaa80ab",
                ),
            ),
            (
                ObjectFormat::Sha256,
                ObjectType::Commit,
                sha256_commit_body.as_bytes(),
                oid(
                    ObjectFormat::Sha256,
                    "e9e508207bddcec41a34019ce23d56a19afcf62b6874267f032360da66ad9136",
                ),
            ),
            (
                ObjectFormat::Sha1,
                ObjectType::Tag,
                sha1_tag_body.as_bytes(),
                grft_object::hash_object(
                    ObjectFormat::Sha1,
                    ObjectType::Tag,
                    sha1_tag_body.as_bytes(),
                )
                .unwrap(),
            ),
            (
                ObjectFormat::Sha256,
                ObjectType::Tag,
                sha256_tag_body.as_bytes(),
                grft_object::hash_object(
                    ObjectFormat::Sha256,
                    ObjectType::Tag,
                    sha256_tag_body.as_bytes(),
                )
                .unwrap(),
            ),
        ];

        for (format, kind, payload, expected_oid) in cases {
            let mut raw = format!("{} {}\0", kind.as_str(), payload.len()).into_bytes();
            raw.extend_from_slice(payload);
            let z = compress(&raw);

            let header = decode_loose_header(z.as_slice()).unwrap();
            assert_eq!(
                header,
                ObjectHeader {
                    kind,
                    size: payload.len() as u64,
                }
            );

            let (actual_oid, obj) =
                decode_loose_object(format, z.as_slice(), DEFAULT_OBJECT_MAX_BYTES).unwrap();
            assert_eq!(actual_oid, expected_oid);
            assert_eq!(obj.kind, kind);
            assert_eq!(obj.data, payload);
        }
    }

    #[test]
    fn corrupt_zlib_and_bad_adler32_fail() {
        assert!(matches!(
            decode_loose_header(&b"not zlib"[..]),
            Err(OdbError::Decompress(_))
        ));
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                &b"not zlib"[..],
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::Decompress(_))
        ));

        let mut bad_adler = compress(b"blob 6\0hello\n");
        let last = bad_adler.last_mut().unwrap();
        *last ^= 0xff;
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                bad_adler.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::Decompress(_))
        ));

        let trunc_trailer = compress(b"blob 6\0hello\n");
        let trunc_trailer = &trunc_trailer[..trunc_trailer.len() - 2];
        assert!(matches!(
            decode_loose_object(ObjectFormat::Sha1, trunc_trailer, DEFAULT_OBJECT_MAX_BYTES),
            Err(OdbError::Decompress(_))
        ));
    }

    #[test]
    fn header_validation_rejects_malformed_headers() {
        let no_nul = compress(b"blob 5");
        assert!(matches!(
            decode_loose_header(no_nul.as_slice()),
            Err(OdbError::UnterminatedHeader)
        ));

        let too_long = compress(&[b'a'; HEADER_MAX_BYTES]);
        assert!(matches!(
            decode_loose_header(too_long.as_slice()),
            Err(OdbError::HeaderTooLong {
                max: HEADER_MAX_BYTES
            })
        ));

        let mut at_limit = vec![b'a'; HEADER_MAX_BYTES - 1];
        at_limit.push(b'\0');
        let at_limit_z = compress(&at_limit);
        assert!(matches!(
            decode_loose_header(at_limit_z.as_slice()),
            Err(OdbError::MalformedHeader)
        ));

        let no_space = compress(b"blob5\0hello");
        assert!(matches!(
            decode_loose_header(no_space.as_slice()),
            Err(OdbError::MalformedHeader)
        ));

        let bad_type = compress(b"bogus 1\0a");
        assert!(matches!(
            decode_loose_header(bad_type.as_slice()),
            Err(OdbError::InvalidObjectType(_))
        ));

        for bad_size in [
            &b"blob \0"[..],
            b"blob +1\0a",
            b"blob -1\0",
            b"blob 01\0a",
            b"blob 00\0",
            b"blob  1\0a",
            b"blob 1a\0",
            b"blob 18446744073709551616\0",
        ] {
            let z = compress(bad_size);
            assert!(
                matches!(
                    decode_loose_header(z.as_slice()),
                    Err(OdbError::InvalidSize)
                ),
                "expected InvalidSize for {bad_size:?}"
            );
        }
    }

    #[test]
    fn payload_length_mismatch_is_rejected() {
        let shorter = compress(b"blob 5\0hi");
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                shorter.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::Truncated {
                expected: 5,
                actual: 2
            })
        ));

        let longer = compress(b"blob 1\0ab");
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                longer.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::TrailingData { expected: 1 })
        ));

        let non_empty_zero = compress(b"blob 0\0x");
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                non_empty_zero.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::TrailingData { expected: 0 })
        ));
    }

    #[test]
    fn oversize_and_hostile_declared_size_do_not_oom() {
        let empty_blob = compress(b"blob 0\0");
        let (empty_oid, empty_obj) =
            decode_loose_object(ObjectFormat::Sha1, empty_blob.as_slice(), 0).unwrap();
        assert_eq!(
            empty_oid,
            oid(
                ObjectFormat::Sha1,
                "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
            )
        );
        assert_eq!(empty_obj.kind, ObjectType::Blob);
        assert!(empty_obj.data.is_empty());

        let hostile = compress(b"blob 18446744073709551615\0x");
        let header = decode_loose_header(hostile.as_slice()).unwrap();
        assert_eq!(header.size, u64::MAX);
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                hostile.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::TooLarge {
                size: u64::MAX,
                max: DEFAULT_OBJECT_MAX_BYTES
            })
        ));

        // Even when the cap allows a large size, a tiny truncated stream must
        // fail cleanly with Truncated without attempting a huge reservation.
        let truncated_huge = compress(b"blob 67108864\0tiny");
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                truncated_huge.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::Truncated {
                expected: 67_108_864,
                actual: 4
            })
        ));
    }

    #[test]
    fn decode_loose_header_does_not_need_valid_full_body() {
        // Compress a 128 KiB payload and corrupt the end of the zlib stream.
        // Header decoding stops at the NUL byte and succeeds.
        let mut raw = b"blob 131072\0".to_vec();
        raw.extend(std::iter::repeat_n(b'x', 131_072));
        let mut z = compress(&raw);
        let cut = z.len() / 2;
        z.truncate(cut);

        let header = decode_loose_header(z.as_slice()).unwrap();
        assert_eq!(
            header,
            ObjectHeader {
                kind: ObjectType::Blob,
                size: 131_072,
            }
        );
    }

    #[test]
    fn trailing_bytes_after_zlib_stream_are_rejected() {
        let valid = compress(b"blob 6\0hello\n");

        // 1 trailing byte sits inside BufReader's already-filled buffer.
        let mut one_extra = valid.clone();
        one_extra.push(0x00);
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                one_extra.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::TrailingStreamData)
        ));

        // >8 KiB trailing bytes exercises refilling BufReader past the first chunk.
        let mut many_extra = valid;
        many_extra.extend(std::iter::repeat_n(b'z', 16 * 1024));
        assert!(matches!(
            decode_loose_object(
                ObjectFormat::Sha1,
                many_extra.as_slice(),
                DEFAULT_OBJECT_MAX_BYTES
            ),
            Err(OdbError::TrailingStreamData)
        ));
    }
}
