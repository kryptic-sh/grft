//! Alternate object database (`info/alternates` and
//! `GIT_ALTERNATE_OBJECT_DIRECTORIES`) parsing and transitive discovery.

use std::collections::HashSet;
use std::fs::{
    self,
    File,
};
use std::io::{
    self,
    Read,
};
use std::path::{
    Path,
    PathBuf,
};

use crate::OdbError;

/// Maximum recursion depth for transitive `info/alternates` resolution,
/// matching git's `MAX_DEPTH = 5`.
pub const MAX_ALTERNATE_DEPTH: usize = 5;

/// Maximum byte size accepted for a single `info/alternates` file (1 MiB).
pub const ALTERNATES_MAX_BYTES: usize = 1024 * 1024;

/// Platform separator used by `GIT_ALTERNATE_OBJECT_DIRECTORIES`.
const ENV_ALT_SEPARATOR: u8 = if cfg!(windows) { b';' } else { b':' };

/// Parses the contents of an `info/alternates` file into raw path byte slices.
///
/// Empty lines and lines beginning with `#` are skipped. Lines starting with `"`
/// are decoded using git's C-style quoting rules.
///
/// # Errors
///
/// Returns [`OdbError::InvalidAlternates`] if a C-quoted path is unterminated,
/// contains an invalid escape sequence, or has trailing bytes after the closing
/// quote.
pub fn parse_alternates_file(data: &[u8]) -> Result<Vec<Vec<u8>>, OdbError> {
    let mut out = Vec::new();
    for raw_line in data.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let decoded = if line[0] == b'"' {
            let (path, rest) = unquote_c_path(line)?;
            if !rest.is_empty() {
                return Err(OdbError::InvalidAlternates(
                    "trailing characters after quoted alternate path",
                ));
            }
            path
        } else {
            line.to_vec()
        };
        if !decoded.is_empty() {
            out.push(decoded);
        }
    }
    Ok(out)
}

/// Parses a `GIT_ALTERNATE_OBJECT_DIRECTORIES` value using the platform path
/// list separator (`:` on Unix, `;` on Windows), respecting C-quoted entries
/// that may contain separators or escaped quotes.
///
/// # Errors
///
/// Returns [`OdbError::InvalidAlternates`] if a C-quoted entry is malformed or
/// not followed by a separator or end of input.
pub fn parse_alternate_env_list(data: &[u8]) -> Result<Vec<Vec<u8>>, OdbError> {
    parse_alternate_env_list_with_sep(data, ENV_ALT_SEPARATOR)
}

/// Parses a `GIT_ALTERNATE_OBJECT_DIRECTORIES`-formatted list with an explicit
/// separator byte.
pub(crate) fn parse_alternate_env_list_with_sep(
    data: &[u8],
    sep: u8,
) -> Result<Vec<Vec<u8>>, OdbError> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        if data[pos] == sep {
            pos += 1;
            continue;
        }
        if data[pos] == b'"' {
            let (path, rest) = unquote_c_path(&data[pos..])?;
            if let Some(&next) = rest.first()
                && next != sep
            {
                return Err(OdbError::InvalidAlternates(
                    "expected separator after quoted alternate directory",
                ));
            }
            if !path.is_empty() {
                out.push(path);
            }
            let consumed = data.len() - pos - rest.len();
            pos += consumed;
            if pos < data.len() && data[pos] == sep {
                pos += 1;
            }
        } else {
            let end = data[pos..]
                .iter()
                .position(|&b| b == sep)
                .map_or(data.len(), |i| pos + i);
            let entry = &data[pos..end];
            if !entry.is_empty() {
                out.push(entry.to_vec());
            }
            pos = end + usize::from(end < data.len());
        }
    }
    Ok(out)
}

/// Discovers all alternate object directories reachable from
/// `primary_objects_dir` and `extra_dirs` (such as from
/// `GIT_ALTERNATE_OBJECT_DIRECTORIES`), following `info/alternates`
/// transitively up to [`MAX_ALTERNATE_DEPTH`] with canonical-path cycle
/// deduplication.
///
/// Missing or non-directory alternate targets are skipped, matching git.
///
/// # Errors
///
/// Returns [`OdbError`] if an existing `info/alternates` file exceeds
/// [`ALTERNATES_MAX_BYTES`], cannot be read, or contains malformed C-quoted
/// paths.
pub(crate) fn discover_alternates(
    primary_objects_dir: &Path,
    extra_dirs: &[PathBuf],
) -> Result<Vec<PathBuf>, OdbError> {
    let mut visited = HashSet::new();
    visited.insert(canonical_or_clean(primary_objects_dir));
    let mut out = Vec::new();

    for dir in extra_dirs {
        visit_alternate_dir(dir.clone(), 1, &mut visited, &mut out)?;
    }

    read_info_alternates(primary_objects_dir, 1, &mut visited, &mut out)?;
    Ok(out)
}

fn read_info_alternates(
    objects_dir: &Path,
    next_depth: usize,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) -> Result<(), OdbError> {
    let alt_file = objects_dir.join("info").join("alternates");
    let file = match File::open(&alt_file) {
        Ok(file) => file,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(());
        }
        Err(err) => return Err(OdbError::Io(err)),
    };

    let mut data = Vec::new();
    file.take(ALTERNATES_MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > ALTERNATES_MAX_BYTES {
        return Err(OdbError::InvalidAlternates(
            "info/alternates exceeds maximum file size",
        ));
    }

    for raw in parse_alternates_file(&data)? {
        let resolved = resolve_alternate_path(objects_dir, &raw)?;
        visit_alternate_dir(resolved, next_depth, visited, out)?;
    }
    Ok(())
}

fn visit_alternate_dir(
    dir: PathBuf,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) -> Result<(), OdbError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let canon = canonical_or_clean(&dir);
    if !visited.insert(canon) {
        return Ok(());
    }
    out.push(dir.clone());
    if depth > MAX_ALTERNATE_DEPTH {
        return Ok(());
    }
    read_info_alternates(&dir, depth + 1, visited, out)
}

fn resolve_alternate_path(base_objects_dir: &Path, raw: &[u8]) -> Result<PathBuf, OdbError> {
    let path = bytes_to_path(raw)?;
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(base_objects_dir.join(path))
    }
}

fn canonical_or_clean(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn bytes_to_path(raw: &[u8]) -> Result<PathBuf, OdbError> {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        Ok(PathBuf::from(OsStr::from_bytes(raw)))
    }
    #[cfg(windows)]
    {
        std::str::from_utf8(raw)
            .map(PathBuf::from)
            .map_err(|_| OdbError::InvalidAlternates("alternate path is not valid UTF-8"))
    }
    #[cfg(not(any(unix, windows)))]
    compile_error!("grft-odb converts alternate paths on Unix and Windows only");
}

fn unquote_c_path(input: &[u8]) -> Result<(Vec<u8>, &[u8]), OdbError> {
    debug_assert!(input.starts_with(b"\""));
    let mut out = Vec::new();
    let mut i = 1usize;
    while i < input.len() {
        match input[i] {
            b'"' => return Ok((out, &input[i + 1..])),
            b'\\' => {
                i += 1;
                let &esc = input
                    .get(i)
                    .ok_or(OdbError::InvalidAlternates("unterminated escape sequence"))?;
                match esc {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'a' => out.push(0x07),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'v' => out.push(0x0b),
                    b'0'..=b'3' => {
                        let d1 = *input
                            .get(i + 1)
                            .ok_or(OdbError::InvalidAlternates("truncated octal escape"))?;
                        let d2 = *input
                            .get(i + 2)
                            .ok_or(OdbError::InvalidAlternates("truncated octal escape"))?;
                        if !matches!(d1, b'0'..=b'7') || !matches!(d2, b'0'..=b'7') {
                            return Err(OdbError::InvalidAlternates("invalid octal escape"));
                        }
                        let val = ((esc - b'0') << 6) | ((d1 - b'0') << 3) | (d2 - b'0');
                        out.push(val);
                        i += 2;
                    }
                    _ => return Err(OdbError::InvalidAlternates("invalid C escape sequence")),
                }
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    Err(OdbError::InvalidAlternates("unterminated quoted path"))
}

#[cfg(test)]
mod tests;
