//! What `hash-object` reads: files and standard input.

use std::fs::File;
use std::io::{
    self,
    Read,
    Seek,
    SeekFrom,
};

/// The largest regular file git reads rather than maps.
const SMALL_FILE_MAX_BYTES: u64 = 32 << 10;

/// An open input.
pub(super) struct Source {
    pub file: File,
    /// How long a regular file is, all of it; `None` for a pipe or a
    /// device, which is read to its end.
    pub size: Option<u64>,
    /// Where a regular file is to be read from: past its start where the
    /// one who started git has read of it.
    pub offset: u64,
    pub is_dir: bool,
}

impl Source {
    pub(super) fn new(mut file: File) -> Self {
        let metadata = file.metadata().ok();
        let is_dir = metadata.as_ref().is_some_and(std::fs::Metadata::is_dir);
        let size = metadata.filter(std::fs::Metadata::is_file).map(|m| m.len());
        let offset = size.map_or(0, |_| file.stream_position().unwrap_or(0));
        Self {
            file,
            size,
            offset,
            is_dir,
        }
    }

    /// Reads what git takes of a regular file of `size` bytes, and whether
    /// that many were there. git reads a small file from where it stands, as
    /// many bytes as the whole file has; a larger one it takes whole and
    /// leaves the position alone ([`Self::leave_mapped`]).
    pub(super) fn read_regular(&mut self, size: u64, data: &mut Vec<u8>) -> io::Result<bool> {
        if self.offset > 0 && size > SMALL_FILE_MAX_BYTES {
            self.file.seek(SeekFrom::Start(0))?;
        }
        let read = (&mut self.file).take(size).read_to_end(data)?;
        self.leave_mapped(size)?;
        Ok(read as u64 == size)
    }

    /// Puts the position back where git, having mapped a file of `size`
    /// bytes rather than read it, leaves it.
    pub(super) fn leave_mapped(&mut self, size: u64) -> io::Result<()> {
        if size > SMALL_FILE_MAX_BYTES {
            self.file.seek(SeekFrom::Start(self.offset))?;
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// As `git hash-object --stdin` took a file read up to its tenth byte.
    #[test]
    fn a_file_read_past_its_start_is_taken_as_git_takes_it() {
        for (size, there) in [(100, false), (32 << 10, false), (40_000, true)] {
            let name = format!("grft-hash-object-input-{}-{size}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let mut file = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)
                .unwrap();
            file.write_all(&vec![b'x'; size]).unwrap();
            file.seek(SeekFrom::Start(10)).unwrap();
            let mut source = Source::new(file);
            let mut data = Vec::new();
            let all = source.read_regular(size as u64, &mut data).unwrap();
            assert_eq!(all, there, "{size}");
            assert_eq!(data.len(), if there { size } else { size - 10 });
            let after = source.file.stream_position().unwrap();
            assert_eq!(after, if there { 10 } else { size as u64 }, "{size}");
            drop(source);
            std::fs::remove_file(path).unwrap();
        }
    }
}
