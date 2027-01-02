//! The temporary file an object is written into, and its move into place.

use std::fs::{
    self,
    File,
    OpenOptions,
};
use std::io;
use std::path::{
    Path,
    PathBuf,
};
use std::sync::atomic::{
    AtomicU64,
    Ordering,
};
use std::time::{
    SystemTime,
    UNIX_EPOCH,
};

use super::{
    SharedRepository,
    WriteError,
    WriteOptions,
    permissions,
};

/// How many taken names are passed over before giving up.
const NAME_ATTEMPTS: u32 = 64;

/// A temporary file, removed when dropped. Its name starts `tmp_obj_`, as
/// git's do, so that `git gc` clears one a killed process left.
pub(super) struct TempFile(PathBuf);

impl TempFile {
    /// A new file in `dir`, read-only to everybody once closed, and open for
    /// writing. It is created exclusively, so nothing planted at its name,
    /// link or file, is ever written to.
    pub(super) fn create(dir: &Path) -> io::Result<(Self, File)> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o444);
        let mut attempts = 0;
        loop {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let path = dir.join(format!(
                "tmp_obj_{:x}_{:x}_{nanos:x}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed),
            ));
            match options.open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(err)
                    if err.kind() == io::ErrorKind::AlreadyExists && attempts < NAME_ATTEMPTS =>
                {
                    attempts += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// Closes `file`, gives it the name `path` and then the permissions the
    /// repository shares with, in git's order: a setting git refuses is said
    /// with the object already in place. Another writer having got there
    /// first is no error: the name says what the content is.
    pub(super) fn publish(
        self,
        file: File,
        path: &Path,
        options: &WriteOptions,
    ) -> Result<(), WriteError> {
        if options.fsync {
            file.sync_all().map_err(|source| WriteError::Sync {
                path: self.0.clone(),
                source,
            })?;
        }
        drop(file);
        permissions::seal(&self.0).map_err(WriteError::Write)?;
        // A link does not replace an object that is there. On Windows the
        // read-only mark is the file's, not the name's, so removing the
        // temporary name would fail: rename there, as Git for Windows does.
        if cfg!(unix) && !options.rename_only {
            match fs::hard_link(&self.0, path) {
                Ok(()) => return share(path, &options.shared),
                // git shares what has the name already, too.
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    return share(path, &options.shared);
                }
                // A filesystem without hard links.
                Err(_) => {}
            }
        }
        rename(&self.0, path).map_err(|source| WriteError::Publish {
            path: path.to_owned(),
            source,
        })?;
        share(path, &options.shared)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // Gone already when it was renamed. Nothing can act on a failure.
        permissions::unseal(&self.0);
        let _ = fs::remove_file(&self.0);
    }
}

/// Gives the published object `path` the permissions `shared` asks for.
fn share(path: &Path, shared: &SharedRepository) -> Result<(), WriteError> {
    permissions::share(path, shared).map_err(|err| match err {
        permissions::ShareError::Refused(err) => err.into(),
        permissions::ShareError::Io(source) => WriteError::SetPermissions {
            path: path.to_owned(),
            source,
        },
    })
}

#[cfg(not(windows))]
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Windows refuses to replace a read-only file, and any file another process
/// holds open without sharing its deletion, such as a virus scanner.
#[cfg(windows)]
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    /// `ERROR_SHARING_VIOLATION`.
    const SHARING_VIOLATION: i32 = 32;
    const RETRY_DELAYS_MILLIS: [u64; 6] = [1, 2, 4, 8, 16, 32];
    let mut delays = RETRY_DELAYS_MILLIS.into_iter();
    loop {
        let Err(err) = fs::rename(from, to) else {
            return Ok(());
        };
        // Somebody else's copy of the same object.
        if fs::symlink_metadata(to).is_ok_and(|m| m.is_file()) {
            return Ok(());
        }
        let busy = err.kind() == io::ErrorKind::PermissionDenied
            || err.raw_os_error() == Some(SHARING_VIOLATION);
        match delays.next() {
            Some(millis) if busy => {
                std::thread::sleep(std::time::Duration::from_millis(millis));
            }
            _ => return Err(err),
        }
    }
}
