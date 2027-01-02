//! An object that is already there: git does not write it again, but gives
//! the file holding it a new modification time, so that `git gc` does not
//! prune it from under its new user.

use std::fs::{
    self,
    File,
    FileTimes,
};
use std::io;
use std::path::Path;
use std::time::SystemTime;

use grft_hash::ObjectId;

use crate::Odb;

impl Odb {
    /// Whether `oid` is here or in an alternate, with the file that holds it
    /// freshened. Where it is and cannot be freshened, as someone else's
    /// read-only file cannot, git writes its own copy, so that is `false`.
    pub(super) fn freshen(&self, oid: &ObjectId) -> bool {
        // Alternates that cannot be read hold nothing; writing an object
        // they have is then a second copy, no more.
        std::iter::once(self)
            .chain(self.alternates().unwrap_or_default())
            .any(|store| store.freshen_here(oid))
    }

    fn freshen_here(&self, oid: &ObjectId) -> bool {
        // A cruft pack (one with `.mtimes`) keeps a time for each object,
        // so a new time on the pack keeps nothing.
        let packed = self
            .local_packs_holding(oid)
            .into_iter()
            .any(|pack| !pack.with_extension("mtimes").exists() && touch(pack));
        packed || touch(&self.loose_path(oid))
    }
}

/// Sets the times of `path` to now. Whether anything is there to use: a
/// dangling link is nothing; a special file, which opening could wait on for
/// ever, counts as the object git takes it for.
fn touch(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() && !metadata.is_dir() {
        return true;
    }
    let now = SystemTime::now();
    let times = FileTimes::new().set_accessed(now).set_modified(now);
    open_for_times(path).is_ok_and(|file| file.set_times(times).is_ok())
}

#[cfg(not(windows))]
fn open_for_times(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Windows sets times through a handle that may write attributes, which a
/// read-only file still grants, and opens a directory only when told it is
/// one.
#[cfg(windows)]
fn open_for_times(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}
