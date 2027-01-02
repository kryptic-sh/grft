//! Writing loose objects into a store's own objects directory, never an
//! alternate's: into a temporary file, then moved into place, so that no
//! reader ever sees part of an object.

mod freshen;
mod permissions;
mod temp;

use std::fs;
use std::io::{
    self,
    Read,
    Write,
};
use std::path::{
    Path,
    PathBuf,
};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use grft_hash::{
    HashError,
    Hasher,
    ObjectFormat,
    ObjectId,
};
use grft_object::ObjectType;

use self::temp::TempFile;
use crate::Odb;

/// The zlib level git gives a loose object when no setting names one.
const DEFAULT_LOOSE_COMPRESSION_LEVEL: u32 = 1;

/// How much of a reader is held at once.
const CHUNK_BYTES: usize = 64 * 1024;

/// Who else may use what is written (`core.sharedRepository`). Unix only:
/// elsewhere it changes nothing, as in git.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SharedRepository {
    /// What the umask leaves (`umask`, `false`).
    #[default]
    Umask,
    /// Writable by the group too (`group`, `true`).
    Group,
    /// Writable by the group and readable by all (`all`).
    Everybody,
    /// These read and write bits, whatever the umask says (`0640`).
    Mode(u32),
    /// A setting git cannot read. As git, the writer refuses it only once
    /// it has a directory or a file to set permissions on.
    Refused(SharedRepositoryError),
}

/// Why `core.sharedRepository` is refused, with git's message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SharedRepositoryError {
    /// Neither a word git knows, a number, nor a boolean.
    #[error(
        "bad boolean config value '{}' for 'core.sharedrepository'",
        String::from_utf8_lossy(.0)
    )]
    NotBoolean(Vec<u8>),
    /// A mode that would keep the owner from their own files.
    #[error(
        "problem with core.sharedRepository filemode value (0{0:03o}).\nThe owner of files must always have read and write permissions."
    )]
    OwnerShutOut(u32),
}

/// The settings a write takes from the repository's config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteOptions {
    /// The zlib level, 0 to 9 (`core.looseCompression`,
    /// `core.compression`).
    pub compression_level: u32,
    /// `core.sharedRepository`.
    pub shared: SharedRepository,
    /// Flush the object to disk before it gets its name (`core.fsync`,
    /// `core.fsyncObjectFiles`).
    pub fsync: bool,
    /// Give the object its name by renaming only (`core.createObject=
    /// rename`), without trying a hard link first. Windows always renames.
    pub rename_only: bool,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self {
            compression_level: DEFAULT_LOOSE_COMPRESSION_LEVEL,
            shared: SharedRepository::Umask,
            fsync: false,
            rename_only: false,
        }
    }
}

/// Why no object was written. Nothing is left behind, but for an empty
/// fan-out directory where git leaves one too.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// The objects directory or a fan-out directory may not be written to.
    #[error("insufficient permission for adding an object to repository database")]
    InsufficientPermission(#[source] io::Error),
    /// The temporary file could not be made for another reason.
    #[error("unable to create temporary file")]
    CreateTemp(#[source] io::Error),
    /// Writing the temporary file failed.
    #[error("unable to write loose object file")]
    Write(#[source] io::Error),
    /// The temporary file could not be flushed to disk.
    #[error("fsync error on '{}'", .path.display())]
    Sync {
        /// The temporary file.
        path: PathBuf,
        /// What the OS said.
        source: io::Error,
    },
    /// The finished file could not be given the object's name.
    #[error("unable to write file {}", .path.display())]
    Publish {
        /// The object's path.
        path: PathBuf,
        /// What the OS said.
        source: io::Error,
    },
    /// The object is in place, and could not be given the permissions it is
    /// to be shared with.
    #[error("unable to set permission to '{}'", .path.display())]
    SetPermissions {
        /// The object's path.
        path: PathBuf,
        /// What the OS said.
        source: io::Error,
    },
    /// The reader of the content failed.
    #[error("unable to read the object's content")]
    Read(#[source] io::Error),
    /// The reader gave another number of bytes than it was said to hold.
    #[error("the object's content is not the {expected} bytes it was said to be")]
    SizeMismatch {
        /// The size the caller gave.
        expected: u64,
    },
    /// Hashing failed (SHA-1 collision detection).
    #[error(transparent)]
    Hash(#[from] HashError),
    /// `core.sharedRepository` is refused.
    #[error(transparent)]
    Shared(#[from] SharedRepositoryError),
}

/// The ID of the `size` bytes `reader` gives as an object of type `kind`,
/// holding only a part of them in memory at a time.
///
/// # Errors
///
/// Returns [`WriteError::SizeMismatch`] if `reader` holds more or less than
/// `size` bytes, [`WriteError::Read`] if it fails, and [`WriteError::Hash`]
/// for a SHA-1 collision.
pub fn hash_object_from(
    format: ObjectFormat,
    kind: ObjectType,
    size: u64,
    reader: &mut dyn Read,
) -> Result<ObjectId, WriteError> {
    let mut hasher = Hasher::new(format);
    hasher.update(&header(kind, size));
    copy_content(size, reader, &mut hasher, &mut io::sink())?;
    Ok(hasher.finalize()?)
}

impl Odb {
    /// Writes `data` as a loose object of type `kind` and returns its ID.
    ///
    /// An object that is already there, loose or packed, here or in an
    /// alternate, is not written again: as git does, the file holding it
    /// gets a new modification time instead.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError`] if the content cannot be hashed or the object
    /// cannot be written.
    pub fn write_object(
        &self,
        kind: ObjectType,
        data: &[u8],
        options: &WriteOptions,
    ) -> Result<ObjectId, WriteError> {
        let header = header(kind, data.len() as u64);
        let mut hasher = Hasher::new(self.format());
        hasher.update(&header);
        hasher.update(data);
        let oid = hasher.finalize()?;
        if self.freshen(&oid) {
            return Ok(oid);
        }
        let path = self.loose_path(&oid);
        let fanout = parent_of(&path);
        let (temp, file) = match TempFile::create(fanout) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                create_fanout(fanout, &options.shared)?;
                TempFile::create(fanout)
            }
            other => other,
        }
        .map_err(create_error)?;
        let mut encoder = ZlibEncoder::new(file, Compression::new(options.compression_level));
        encoder.write_all(&header).map_err(WriteError::Write)?;
        encoder.write_all(data).map_err(WriteError::Write)?;
        let file = encoder.finish().map_err(WriteError::Write)?;
        temp.publish(file, &path, options)?;
        Ok(oid)
    }

    /// Writes what `reader` gives, which must be exactly `size` bytes, as a
    /// loose object of type `kind`, holding only a part of it in memory at
    /// a time. Otherwise as [`Self::write_object`].
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::SizeMismatch`] if `reader` holds more or less
    /// than `size` bytes, [`WriteError::Read`] if it fails, and otherwise as
    /// [`Self::write_object`].
    pub fn write_object_from(
        &self,
        kind: ObjectType,
        size: u64,
        reader: &mut dyn Read,
        options: &WriteOptions,
    ) -> Result<ObjectId, WriteError> {
        let header = header(kind, size);
        let mut hasher = Hasher::new(self.format());
        hasher.update(&header);
        // The name is not known yet, so the temporary file goes in the
        // objects directory itself.
        let (temp, file) = match TempFile::create(self.objects_dir()) {
            Ok(created) => created,
            Err(err) => {
                // An object already there needs nothing written.
                copy_content(size, reader, &mut hasher, &mut io::sink())?;
                let oid = hasher.finalize()?;
                return if self.freshen(&oid) {
                    Ok(oid)
                } else {
                    Err(create_error(err))
                };
            }
        };
        let mut encoder = ZlibEncoder::new(file, Compression::new(options.compression_level));
        encoder.write_all(&header).map_err(WriteError::Write)?;
        copy_content(size, reader, &mut hasher, &mut encoder)?;
        let file = encoder.finish().map_err(WriteError::Write)?;
        let oid = hasher.finalize()?;
        if self.freshen(&oid) {
            return Ok(oid);
        }
        let path = self.loose_path(&oid);
        create_fanout(parent_of(&path), &options.shared)?;
        // What keeps the object out of its fan-out directory is what would
        // have kept a temporary file out of it, as [`Self::write_object`]
        // and git report it.
        temp.publish(file, &path, options)
            .map_err(|err| match err {
                WriteError::Publish { source, .. }
                    if matches!(
                        source.kind(),
                        io::ErrorKind::PermissionDenied
                            | io::ErrorKind::NotADirectory
                            | io::ErrorKind::NotFound
                    ) =>
                {
                    create_error(source)
                }
                other => other,
            })?;
        Ok(oid)
    }
}

/// `<type> <size>\0`, which is hashed and stored before the content.
fn header(kind: ObjectType, size: u64) -> Vec<u8> {
    let mut header = kind.as_bytes().to_vec();
    header.push(b' ');
    header.extend_from_slice(size.to_string().as_bytes());
    header.push(0);
    header
}

/// The fan-out directory of a loose object's path.
fn parent_of(path: &Path) -> &Path {
    path.parent()
        .expect("a loose object's path is below its fan-out directory")
}

/// Passes `size` bytes of `reader` to `hasher` and `out`.
fn copy_content(
    size: u64,
    reader: &mut dyn Read,
    hasher: &mut Hasher,
    out: &mut dyn Write,
) -> Result<(), WriteError> {
    let mismatch = || WriteError::SizeMismatch { expected: size };
    let mut chunk = vec![0; CHUNK_BYTES];
    let mut left = size;
    loop {
        let n = match reader.read(&mut chunk) {
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(WriteError::Read(err)),
        };
        if n == 0 {
            return if left == 0 { Ok(()) } else { Err(mismatch()) };
        }
        left = left.checked_sub(n as u64).ok_or_else(mismatch)?;
        hasher.update(&chunk[..n]);
        out.write_all(&chunk[..n]).map_err(WriteError::Write)?;
    }
}

/// Makes the fan-out directory, unless it is there; one made here is
/// shared as `shared` says.
fn create_fanout(fanout: &Path, shared: &SharedRepository) -> Result<(), WriteError> {
    match fs::create_dir(fanout) {
        Ok(()) => permissions::share(fanout, shared).map_err(|err| match err {
            // git says this of a directory it cannot share too.
            permissions::ShareError::Io(err) => WriteError::CreateTemp(err),
            permissions::ShareError::Refused(err) => err.into(),
        }),
        // Something else there shows when the file is made in it.
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(create_error(err)),
    }
}

fn create_error(err: io::Error) -> WriteError {
    if err.kind() == io::ErrorKind::PermissionDenied {
        WriteError::InsufficientPermission(err)
    } else {
        WriteError::CreateTemp(err)
    }
}

#[cfg(test)]
mod tests;
