//! What `hash-object` reads: files and standard input.

use std::fs::File;
use std::io::{
    self,
    Seek,
};

/// An open input.
pub(super) struct Source {
    pub file: File,
    /// How many bytes are left in a regular file; `None` for a pipe or a
    /// device, which is read to its end.
    pub size: Option<u64>,
    pub is_dir: bool,
}

impl Source {
    pub(super) fn new(mut file: File) -> Self {
        let metadata = file.metadata().ok();
        let is_dir = metadata.as_ref().is_some_and(std::fs::Metadata::is_dir);
        let size = metadata
            .filter(std::fs::Metadata::is_file)
            .map(|m| m.len().saturating_sub(file.stream_position().unwrap_or(0)));
        Self { file, size, is_dir }
    }
}

/// The process's standard input as a file of its own, so that what it is
/// can be asked and nothing is read ahead of what is wanted.
pub(super) fn standard_input() -> io::Result<Source> {
    #[cfg(unix)]
    let owned = std::os::fd::AsFd::as_fd(&io::stdin()).try_clone_to_owned()?;
    #[cfg(windows)]
    let owned = std::os::windows::io::AsHandle::as_handle(&io::stdin()).try_clone_to_owned()?;
    Ok(Source::new(File::from(owned)))
}
