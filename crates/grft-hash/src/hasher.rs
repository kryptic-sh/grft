use sha1_checked::CollisionResult;
use sha2::Digest;

use crate::{
    ObjectFormat,
    ObjectId,
};

/// Why hashing gave no ID.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HashError {
    /// The input matches a known way of building SHA-1 collisions, so its
    /// SHA-1 cannot name it safely. The ID is the plain SHA-1 of the input,
    /// as git reports it.
    #[error("SHA-1 appears to be part of a collision attack: {0}")]
    Sha1Collision(ObjectId),
}

/// An incremental hash of one format, finalized into an [`ObjectId`].
#[derive(Clone, Debug)]
pub struct Hasher(State);

#[derive(Clone, Debug)]
enum State {
    // Boxed: collision detection makes its state far larger than SHA-256's.
    Sha1(Box<sha1_checked::Sha1>),
    Sha256(sha2::Sha256),
}

impl Hasher {
    /// A hasher for `format`. SHA-1 runs with collision detection, and
    /// reports a collision rather than computing a safe hash in its place,
    /// as git does.
    pub fn new(format: ObjectFormat) -> Self {
        Self(match format {
            ObjectFormat::Sha1 => State::Sha1(Box::new(
                sha1_checked::Sha1::builder().safe_hash(false).build(),
            )),
            ObjectFormat::Sha256 => State::Sha256(sha2::Sha256::new()),
        })
    }

    /// The format this hasher makes IDs of.
    pub const fn format(&self) -> ObjectFormat {
        match self.0 {
            State::Sha1(_) => ObjectFormat::Sha1,
            State::Sha256(_) => ObjectFormat::Sha256,
        }
    }

    /// Adds `data` to what is hashed.
    pub fn update(&mut self, data: &[u8]) {
        match &mut self.0 {
            State::Sha1(hasher) => hasher.update(data),
            State::Sha256(hasher) => hasher.update(data),
        }
    }

    /// The hash of everything added, or the SHA-1 collision found in it.
    pub fn finalize(self) -> Result<ObjectId, HashError> {
        match self.0 {
            State::Sha1(hasher) => match hasher.try_finalize() {
                CollisionResult::Ok(hash) => Ok(ObjectId::sha1(hash.into())),
                // Unreachable with safe_hash off, which `new` sets; a
                // mitigated hash is not the input's SHA-1, so it is a
                // collision all the same.
                CollisionResult::Collision(hash) | CollisionResult::Mitigated(hash) => {
                    Err(HashError::Sha1Collision(ObjectId::sha1(hash.into())))
                }
            },
            State::Sha256(hasher) => Ok(ObjectId::sha256(hasher.finalize().into())),
        }
    }
}

impl std::io::Write for Hasher {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The ID git gives an object of type `kind` (`blob`, `tree`, `commit`,
/// `tag`) with `content`: the hash of `<kind> <size>\0<content>`, the size
/// in decimal.
pub fn hash_object(
    format: ObjectFormat,
    kind: &[u8],
    content: &[u8],
) -> Result<ObjectId, HashError> {
    let mut hasher = Hasher::new(format);
    hasher.update(kind);
    hasher.update(b" ");
    hasher.update(content.len().to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(content);
    hasher.finalize()
}

#[cfg(test)]
mod tests {
    use super::{
        HashError,
        Hasher,
        hash_object,
    };
    use crate::ObjectFormat::{
        self,
        Sha1,
        Sha256,
    };
    use crate::ObjectId;

    fn id(format: ObjectFormat, hex: &str) -> ObjectId {
        ObjectId::from_hex(format, hex.as_bytes()).unwrap()
    }

    // Each ID below is what git 2.56.1 printed for the input piped to
    // `git hash-object --stdin` (with `-t <type>` where shown), run in a
    // repository made by `git init` for sha1 and by
    // `git init --object-format=sha256` for sha256: `hash-object` has no
    // `--object-format` option.

    #[test]
    fn the_empty_blob() {
        // printf '' | git hash-object --stdin
        assert_eq!(
            hash_object(Sha1, b"blob", b""),
            Ok(id(Sha1, "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"))
        );
        assert_eq!(
            hash_object(Sha256, b"blob", b""),
            Ok(id(
                Sha256,
                "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
            ))
        );
    }

    #[test]
    fn a_small_blob() {
        // printf 'hello\n' | git hash-object --stdin
        assert_eq!(
            hash_object(Sha1, b"blob", b"hello\n"),
            Ok(id(Sha1, "ce013625030ba8dba906f756967f9e9ca394464a"))
        );
        assert_eq!(
            hash_object(Sha256, b"blob", b"hello\n"),
            Ok(id(
                Sha256,
                "2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4"
            ))
        );
    }

    #[test]
    fn a_blob_with_a_nul_byte() {
        // printf 'a\0b' | git hash-object --stdin
        assert_eq!(
            hash_object(Sha1, b"blob", b"a\0b"),
            Ok(id(Sha1, "20b5be91886d0b6f26dc98a225c0dac05fe2c86e"))
        );
        assert_eq!(
            hash_object(Sha256, b"blob", b"a\0b"),
            Ok(id(
                Sha256,
                "156f8d6ce2159c6f8d083e1e0386671ea6672a4af651e5998b11d02697a40647"
            ))
        );
    }

    #[test]
    fn the_empty_tree() {
        // printf '' | git hash-object -t tree --stdin
        assert_eq!(
            hash_object(Sha1, b"tree", b""),
            Ok(id(Sha1, "4b825dc642cb6eb9a060e54bf8d69288fbee4904"))
        );
        assert_eq!(
            hash_object(Sha256, b"tree", b""),
            Ok(id(
                Sha256,
                "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"
            ))
        );
    }

    fn commit_over(tree: &str) -> Vec<u8> {
        format!(
            "tree {tree}\n\
             author A U Thor <author@example.com> 0 +0000\n\
             committer A U Thor <author@example.com> 0 +0000\n\
             \n\
             msg\n"
        )
        .into_bytes()
    }

    #[test]
    fn a_commit() {
        // The content written to a file and run through
        // git hash-object -t commit --stdin < file
        assert_eq!(
            hash_object(
                Sha1,
                b"commit",
                &commit_over("4b825dc642cb6eb9a060e54bf8d69288fbee4904")
            ),
            Ok(id(Sha1, "28ce33cd971c75ff0050d386244c35d7dfaa80ab"))
        );
        assert_eq!(
            hash_object(
                Sha256,
                b"commit",
                &commit_over("6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321")
            ),
            Ok(id(
                Sha256,
                "e9e508207bddcec41a34019ce23d56a19afcf62b6874267f032360da66ad9136"
            ))
        );
    }

    #[test]
    fn updates_in_pieces_hash_as_one() {
        for format in [Sha1, Sha256] {
            let mut hasher = Hasher::new(format);
            assert_eq!(hasher.format(), format);
            for piece in [&b"blob 6"[..], b"\0", b"hel", b"", b"lo\n"] {
                hasher.update(piece);
            }
            assert_eq!(hasher.finalize(), hash_object(format, b"blob", b"hello\n"));
        }
    }

    #[test]
    fn io_copy_matches_hash_object() {
        use std::io::Write;

        let payload = vec![b'x'; 16 * 1024 + 3];
        let header = format!("blob {}\0", payload.len());
        for format in [Sha1, Sha256] {
            let mut hasher = Hasher::new(format);
            let mut stream = std::io::Read::chain(header.as_bytes(), payload.as_slice());
            let copied = std::io::copy(&mut stream, &mut hasher).unwrap();
            hasher.flush().unwrap();
            assert_eq!(copied as usize, header.len() + payload.len());
            assert_eq!(hasher.finalize(), hash_object(format, b"blob", &payload));
        }
    }

    #[test]
    fn a_sha1_collision_is_an_error_naming_the_input_s_sha1() {
        // The first file of the SHA-mbles chosen-prefix collision (Leurent
        // and Peyrin, 2020, https://sha-mbles.github.io/), as it ships in the
        // test data of the `sha1-checked` crate (MIT OR Apache-2.0), at
        // `tests/data/sha-mbles-1.bin` in sha1-checked 0.10.0. It is hashed
        // raw: behind an object header its colliding blocks no longer align,
        // and `git hash-object` of the file succeeds.
        let input = include_bytes!("../testdata/sha-mbles-1.bin");
        let mut hasher = Hasher::new(Sha1);
        hasher.update(input);
        // `sha1sum` of the file.
        let sha1 = id(Sha1, "8ac60ba76f1999a1ab70223f225aefdc78d4ddc0");
        assert_eq!(hasher.finalize(), Err(HashError::Sha1Collision(sha1)));
        assert_eq!(
            HashError::Sha1Collision(sha1).to_string(),
            "SHA-1 appears to be part of a collision attack: \
             8ac60ba76f1999a1ab70223f225aefdc78d4ddc0"
        );
        // SHA-256 has no such check, and takes the same input: `sha256sum`
        // of the file.
        let mut hasher = Hasher::new(Sha256);
        hasher.update(input);
        assert_eq!(
            hasher.finalize(),
            Ok(id(
                Sha256,
                "3ead211681cec93d265c8ac123dd062e105408cebf82fa6e2b126f4f40bcb88c"
            ))
        );
    }
}
