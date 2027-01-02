//! The permissions of what is written: read-only objects, and what
//! `core.sharedRepository` asks for.

use std::io;
use std::path::Path;

use super::{
    SharedRepository,
    WriteError,
};

/// Gives the file or directory `path` the permissions `shared` asks for.
///
/// # Errors
///
/// Returns [`WriteError::Shared`] for a setting git refuses, and
/// [`WriteError::Write`] if the permissions cannot be read or set.
pub(super) fn share(path: &Path, shared: &SharedRepository) -> Result<(), WriteError> {
    match shared {
        SharedRepository::Umask => Ok(()),
        SharedRepository::Refused(err) => Err(err.clone().into()),
        SharedRepository::Group | SharedRepository::Everybody | SharedRepository::Mode(_) => {
            apply(path, shared).map_err(WriteError::Write)
        }
    }
}

#[cfg(unix)]
fn apply(path: &Path, shared: &SharedRepository) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = std::fs::metadata(path)?;
    let mode = metadata.permissions().mode() & 0o7777;
    let wanted = shared_mode(mode, metadata.is_dir(), shared);
    if wanted != mode {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(wanted))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply(_: &Path, _: &SharedRepository) -> io::Result<()> {
    Ok(())
}

/// The mode a file or directory that has `mode` gets under `shared`.
#[cfg(unix)]
fn shared_mode(mode: u32, is_dir: bool, shared: &SharedRepository) -> u32 {
    let (mut bits, replaces) = match shared {
        SharedRepository::Umask | SharedRepository::Refused(_) => return mode,
        SharedRepository::Group => (0o660, false),
        SharedRepository::Everybody => (0o664, false),
        SharedRepository::Mode(bits) => (bits & 0o666, true),
    };
    // What the owner may not write, nobody may; what the owner may run,
    // whoever may read it may run too.
    if mode & 0o200 == 0 {
        bits &= !0o222;
    }
    if mode & 0o100 != 0 {
        bits |= (bits & 0o444) >> 2;
    }
    let mut wanted = if replaces {
        (mode & !0o777) | bits
    } else {
        mode | bits
    };
    if is_dir {
        wanted |= (wanted & 0o444) >> 2;
        // Linux needs the set-group-ID bit for new entries to take the
        // directory's group; the BSDs and macOS do that without it.
        if cfg!(target_os = "linux") && wanted & 0o060 != 0 {
            wanted |= 0o2000;
        }
    }
    wanted
}

/// Marks a finished object read-only where the mode it was created with
/// does not: Windows.
#[cfg(windows)]
pub(super) fn seal(path: &Path) -> io::Result<()> {
    set_read_only(path, true)
}

#[cfg(not(windows))]
pub(super) fn seal(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Lets a temporary file be removed, which Windows refuses of a read-only
/// one.
#[cfg(windows)]
pub(super) fn unseal(path: &Path) {
    // Failing, the removal fails too, and says nothing either.
    let _ = set_read_only(path, false);
}

#[cfg(not(windows))]
pub(super) const fn unseal(_: &Path) {}

#[cfg(windows)]
fn set_read_only(path: &Path, read_only: bool) -> io::Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(read_only);
    std::fs::set_permissions(path, permissions)
}
