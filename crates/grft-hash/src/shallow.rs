//! The shallow file: the commits whose parents a shallow clone left out, one
//! object ID to a line.

use std::collections::HashSet;
use std::fs::File;
use std::io::{
    self,
    BufRead,
    Read,
};
use std::path::Path;

use crate::{
    ObjectFormat,
    ObjectId,
};

/// The longest piece of the shallow file git reads at once: its line
/// buffer's size, less the NUL. `git rev-parse --is-shallow-repository`
/// refuses a shallow file whose line is an ID and 1000 more letters `z`,
/// and takes one with 900.
pub const SHALLOW_PIECE_MAX: u64 = 1023;

/// The most of a shallow file that is read. git has no limit; this one holds
/// over a million IDs.
pub const SHALLOW_FILE_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Why a shallow file is refused. For a bad line, `Display` is git's
/// message, the line with its newline.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ShallowError {
    /// A line does not start with an object ID.
    #[error("bad shallow line: {}", String::from_utf8_lossy(.0))]
    BadLine(Vec<u8>),
    /// The file is longer than [`SHALLOW_FILE_MAX_BYTES`].
    #[error("shallow file is larger than {SHALLOW_FILE_MAX_BYTES} bytes")]
    TooLarge,
}

/// The commits a shallow file names, whether or not they exist or are
/// commits.
///
/// Each line starts with an ID of `format`, in either case of hex digit, and
/// what follows it is passed over. The file is read as git reads it, in
/// pieces of at most [`SHALLOW_PIECE_MAX`] bytes, each ending at a newline if
/// one comes first, so a longer line is several pieces and each must start
/// with an ID. A read that fails ends the file.
///
/// # Errors
///
/// Returns [`ShallowError`] for a piece that does not start with an ID, or a
/// file over [`SHALLOW_FILE_MAX_BYTES`].
pub fn parse_shallow(
    format: ObjectFormat,
    mut reader: impl BufRead,
) -> Result<HashSet<ObjectId>, ShallowError> {
    let mut ids = HashSet::new();
    let mut piece = Vec::new();
    let mut total = 0u64;
    loop {
        piece.clear();
        let read = (&mut reader)
            .take(SHALLOW_PIECE_MAX)
            .read_until(b'\n', &mut piece);
        match read {
            Ok(0) | Err(_) => return Ok(ids),
            Ok(_) => {}
        }
        total = total.saturating_add(piece.len() as u64);
        if total > SHALLOW_FILE_MAX_BYTES {
            return Err(ShallowError::TooLarge);
        }
        let id = piece
            .get(..format.hex_len())
            .and_then(|hex| ObjectId::from_hex(format, hex).ok());
        let Some(id) = id else {
            // git prints the piece as a C string.
            let shown = piece.split(|&b| b == 0).next().unwrap_or_default();
            return Err(ShallowError::BadLine(shown.to_vec()));
        };
        ids.insert(id);
    }
}

/// [`parse_shallow`] of the file at `path`, or `None` where there is no file
/// to open: the repository is then not shallow. An empty file names no
/// commits, and the repository is shallow all the same.
///
/// # Errors
///
/// As [`parse_shallow`].
pub fn read_shallow_file(
    format: ObjectFormat,
    path: &Path,
) -> Result<Option<HashSet<ObjectId>>, ShallowError> {
    let Ok(file) = File::open(path) else {
        return Ok(None);
    };
    // A directory is no shallow file to git, which cannot open one.
    if file.metadata().is_ok_and(|meta| meta.is_dir()) {
        return Ok(None);
    }
    parse_shallow(format, io::BufReader::new(file)).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(content: &[u8]) -> Result<HashSet<ObjectId>, ShallowError> {
        parse_shallow(ObjectFormat::Sha1, content)
    }

    fn id(digit: char) -> (String, ObjectId) {
        let hex = digit.to_string().repeat(ObjectFormat::Sha1.hex_len());
        let id = ObjectId::from_hex(ObjectFormat::Sha1, hex.as_bytes()).unwrap();
        (hex, id)
    }

    /// git 2.56.1 takes each of these lines for the ID it starts with.
    #[test]
    fn what_follows_an_id_is_passed_over() {
        let (hex, a) = id('a');
        for line in [
            format!("{hex}\n"),
            hex.clone(),
            format!("{hex}\r\n"),
            format!("{hex} junk\n"),
            format!("{hex}{hex}\n"),
            format!("{hex}\0junk\n"),
            format!("{}\n{hex}\n", hex.to_uppercase()),
        ] {
            assert_eq!(parse(line.as_bytes()), Ok(HashSet::from([a])), "{line:?}");
        }
        let (other, b) = id('b');
        assert_eq!(
            parse(format!("{other}\n{hex}\n{other}\n").as_bytes()),
            Ok(HashSet::from([a, b]))
        );
        assert_eq!(parse(b""), Ok(HashSet::new()));
    }

    #[test]
    fn a_line_without_an_id_is_refused_as_git_shows_it() {
        let (hex, _) = id('a');
        for (content, shown) in [
            ("\n".to_owned(), "\n".to_owned()),
            (format!(" {hex}\n"), format!(" {hex}\n")),
            (format!("{hex}\n\n"), "\n".to_owned()),
            (format!("{hex}\ngarbage"), "garbage".to_owned()),
            ("xyz\0abc\n".to_owned(), "xyz".to_owned()),
        ] {
            assert_eq!(
                parse(content.as_bytes()),
                Err(ShallowError::BadLine(shown.into_bytes())),
                "{content:?}"
            );
        }
        assert_eq!(
            parse_shallow(ObjectFormat::Sha256, format!("{hex}\n").as_bytes()),
            Err(ShallowError::BadLine(format!("{hex}\n").into_bytes()))
        );
    }

    #[test]
    fn a_file_over_the_limit_is_refused() {
        let (hex, _) = id('a');
        let line = format!("{hex}\n");
        // Endless valid lines: only the limit ends them.
        let endless = io::BufReader::new(Repeat(line.into_bytes(), 0));
        assert_eq!(
            parse_shallow(ObjectFormat::Sha1, endless),
            Err(ShallowError::TooLarge)
        );
    }

    struct Repeat(Vec<u8>, usize);

    impl Read for Repeat {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            for byte in buf.iter_mut() {
                *byte = self.0[self.1];
                self.1 = (self.1 + 1) % self.0.len();
            }
            Ok(buf.len())
        }
    }
}
