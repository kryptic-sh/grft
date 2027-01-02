//! Whether git would convert a file's content on its way into an object:
//! line ends, `ident`, `working-tree-encoding` and filter drivers. grft
//! does none of that yet, so where it could happen the file is refused
//! rather than given a wrong ID. The refusal is wider than git's
//! conversion, never narrower.

use std::fs::{
    self,
    File,
};
use std::io::{
    self,
    Read,
};

use grft_core::config::parse_bool;
use grft_core::object::{
    AttributesScan,
    scan_attributes,
};
use grft_core::repo::config::{
    PLATFORM_SYSTEM_CONFIG,
    vars as config_vars,
};
use grft_core::repo::safe::Interpolation;
use grft_core::repo::{
    Repository,
    path,
};

use super::config::{
    AutoCrlf,
    Settings,
};
use crate::Context;

/// The most of an attributes file that is looked at; a longer one is taken
/// to convert.
const ATTRIBUTES_MAX_BYTES: u64 = 1 << 20;

/// What git has before a path that it passes over when nothing is there.
const OPTIONAL: &[u8] = b":(optional)";

/// The longest path whose directories are searched for attributes.
const PATH_MAX_BYTES: usize = 4096;

const ATTRIBUTES: &str = "hash-object of a file that attributes may convert (use --no-filters)";
const ATTRIBUTES_WARNING: &str =
    "hash-object where git warns about an attributes file (use --no-filters)";
const ATTRIBUTE_SOURCE: &str = "hash-object with attributes read from a tree (use --no-filters)";
const ATTRIBUTE_FILES_UNKNOWN: &str =
    "hash-object where git's system-wide files are not known (set GRFT_GIT, or use --no-filters)";
const BROKEN_FILTER: &str = "hash-object with a filter configuration git refuses";
const CRLF: &str = "hash-object of CRLF line ends under core.autocrlf (use --no-filters)";
const SAFECRLF: &str = "hash-object -w's line-end warning under core.autocrlf (use --no-filters)";

/// The line ends `core.autocrlf` acts on in a file with no attributes.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Guard {
    /// `\r\n` would become `\n`.
    crlf: bool,
    /// git would warn that `\n` will become `\r\n` in the work tree.
    lf: bool,
}

impl Guard {
    pub(super) fn new(settings: &Settings, writes: bool) -> Self {
        let autocrlf = settings.autocrlf();
        Self {
            crlf: autocrlf != AutoCrlf::False,
            lf: writes && autocrlf == AutoCrlf::True && settings.safecrlf(),
        }
    }

    /// Why `data`, which follows a `\r` if `after_cr`, is refused.
    fn check(self, data: &[u8], after_cr: bool) -> Option<&'static str> {
        if !self.crlf && !self.lf {
            return None;
        }
        let mut cr = after_cr;
        for &byte in data {
            if byte == b'\n' {
                if self.crlf && cr {
                    return Some(CRLF);
                }
                if self.lf {
                    return Some(SAFECRLF);
                }
            }
            cr = byte == b'\r';
        }
        None
    }

    /// Why the whole content `data` is refused.
    pub(super) fn refusal(self, data: &[u8]) -> Option<&'static str> {
        self.check(data, false)
    }
}

/// A reader that fails at the first line end [`Guard`] refuses, so that a
/// writer reading from it leaves nothing behind.
pub(super) struct Guarded<R> {
    inner: R,
    guard: Guard,
    after_cr: bool,
    refusal: Option<&'static str>,
}

impl<R: Read> Guarded<R> {
    pub(super) const fn new(inner: R, guard: Guard) -> Self {
        Self {
            inner,
            guard,
            after_cr: false,
            refusal: None,
        }
    }

    pub(super) const fn refusal(&self) -> Option<&'static str> {
        self.refusal
    }
}

impl<R: Read> Read for Guarded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let data = &buf[..n];
        self.refusal = self
            .refusal
            .or_else(|| self.guard.check(data, self.after_cr));
        if self.refusal.is_some() {
            return Err(io::Error::other("git would convert this content"));
        }
        if let Some(&last) = data.last() {
            self.after_cr = last == b'\r';
        }
        Ok(n)
    }
}

/// Where attributes come from, for one command.
pub(super) struct Conversion<'a> {
    cx: &'a Context,
    repo: Option<&'a Repository>,
    settings: &'a Settings,
    /// Where git runs.
    cwd: Vec<u8>,
    /// Why every path is refused, looked up once.
    everywhere: Option<Option<&'static str>>,
}

impl<'a> Conversion<'a> {
    pub(super) const fn new(
        cx: &'a Context,
        repo: Option<&'a Repository>,
        settings: &'a Settings,
        cwd: Vec<u8>,
    ) -> Self {
        Self {
            cx,
            repo,
            settings,
            cwd,
            everywhere: None,
        }
    }

    /// Why a blob for `path` may not be hashed, by what is configured and
    /// what attributes files are there.
    pub(super) fn refusal(&mut self, path: &[u8]) -> Option<&'static str> {
        let everywhere = match self.everywhere {
            Some(known) => known,
            None => {
                let found = self.refusal_everywhere();
                self.everywhere = Some(found);
                found
            }
        };
        everywhere.or_else(|| self.in_work_tree(path))
    }

    fn refusal_everywhere(&self) -> Option<&'static str> {
        let env = &self.cx.env;
        if env.var("GIT_ATTR_SOURCE").is_some()
            || (self.repo.is_some() && self.settings.has_attribute_tree())
        {
            return Some(ATTRIBUTE_SOURCE);
        }
        if self.settings.has_broken_filter() {
            return Some(BROKEN_FILTER);
        }
        let system = match self.system_attributes() {
            Err(why) => return Some(why),
            Ok(system) => system,
        };
        let Some(global) = self.global_attributes() else {
            return Some(ATTRIBUTES);
        };
        let info = self
            .repo
            .map(|repo| [repo.common_dir(), b"/info/attributes"].concat());
        system
            .into_iter()
            .chain(global)
            .chain(info)
            .find_map(|file| self.reason(&file, true))
    }

    /// The user's attributes files: `core.attributesFile`, else git's file
    /// under `XDG_CONFIG_HOME` or `HOME`. An optional one that cannot be
    /// looked at is given together with the default. `None` for a name that
    /// cannot be made out.
    fn global_attributes(&self) -> Option<Vec<Vec<u8>>> {
        let env = &self.cx.env;
        let default = || {
            let set = |name: &str| {
                env.var(name)
                    .map(path::from_arg)
                    .filter(|value| !value.is_empty())
            };
            set("XDG_CONFIG_HOME")
                .map(|dir| [&dir[..], b"/git/attributes"].concat())
                .or_else(|| {
                    env.var(config_vars::HOME).map(|home| {
                        [&path::from_arg(home)[..], b"/.config/git/attributes"].concat()
                    })
                })
        };
        let Some(file) = self.settings.attributes_file() else {
            return Some(default().into_iter().collect());
        };
        let Some(optional) = file.strip_prefix(OPTIONAL) else {
            return Some(vec![self.expand(file)?]);
        };
        if optional.is_empty() {
            return Some(default().into_iter().collect());
        }
        let file = self.expand(optional)?;
        let there =
            path::to_os(&path::join(&self.cwd, &file)).is_ok_and(|file| fs::metadata(file).is_ok());
        Some(if there {
            vec![file]
        } else {
            std::iter::once(file).chain(default()).collect()
        })
    }

    /// git's system-wide attributes file, `gitattributes` beside its own
    /// system config file, unless it is told to leave it out. Where the
    /// system config is not known, neither is what `core.autocrlf` it sets.
    fn system_attributes(&self) -> Result<Option<Vec<u8>>, &'static str> {
        let env = &self.cx.env;
        let flag = |name| match env.var(name) {
            None => Some(false),
            Some(value) => parse_bool(Some(value.as_encoded_bytes())),
        };
        let no_config = flag(config_vars::GIT_CONFIG_NOSYSTEM) == Some(true);
        let no_attributes = flag("GIT_ATTR_NOSYSTEM").ok_or(ATTRIBUTES)?;
        if no_attributes && (no_config || env.var(config_vars::GIT_CONFIG_SYSTEM).is_some()) {
            return Ok(None);
        }
        let own = match &self.cx.system_config {
            Some(file) => Some(file.clone()),
            None => grft_core::install::system_config(env, &mut io::sink())
                .map_err(|_| ATTRIBUTE_FILES_UNKNOWN)?
                .or_else(|| PLATFORM_SYSTEM_CONFIG.map(<[u8]>::to_vec)),
        };
        let Some(own) = own else {
            // Windows with no `GRFT_GIT`.
            return if no_config && no_attributes {
                Ok(None)
            } else {
                Err(ATTRIBUTE_FILES_UNKNOWN)
            };
        };
        if no_attributes {
            return Ok(None);
        }
        let dir = own
            .iter()
            .rposition(|&b| path::is_dir_sep(b))
            .map_or(0, |i| i + 1);
        Ok(Some([&own[..dir], b"gitattributes"].concat()))
    }

    fn expand(&self, file: &[u8]) -> Option<Vec<u8>> {
        let env = &self.cx.env;
        let mut interpolation = Interpolation::from_env(env, None);
        if file.starts_with(b"%(prefix)/") {
            interpolation.runtime_prefix =
                Some(grft_core::install::runtime_prefix(env, &mut io::sink()).ok()?);
        }
        interpolation.expand(file).ok()
    }

    /// Whether a `.gitattributes` in a directory of `path` may convert it.
    /// git follows the path as it is written, so every directory it passes
    /// through is looked at, as written and with `.` and `..` resolved, from
    /// where git runs and from the top of the work tree. git reads these
    /// files even from inside the git directory, where it has no work tree,
    /// and only a bare repository has none to read.
    fn in_work_tree(&self, path: &[u8]) -> Option<&'static str> {
        let repo = self.repo?;
        let work_tree = repo.work_tree();
        if work_tree.is_none() && repo.is_bare() {
            return None;
        }
        if path.len() > PATH_MAX_BYTES {
            return Some(ATTRIBUTES);
        }
        let resolved = resolve_dots(path);
        [path, &resolved].into_iter().find_map(|path| {
            let directories = path
                .iter()
                .enumerate()
                .filter(|&(_, &b)| path::is_dir_sep(b))
                .map(|(i, _)| &path[..=i]);
            std::iter::once(&b""[..])
                .chain(directories)
                .find_map(|dir| {
                    let file = [dir, b".gitattributes"].concat();
                    let below_top = work_tree.map(|top| path::join(top, &file));
                    std::iter::once(file)
                        .chain(below_top)
                        .find_map(|file| self.reason_in_tree(&file, work_tree))
                })
        })
    }

    /// As [`Self::reason`], for a `.gitattributes`: git does not follow a
    /// link there, and warns about it, which is not built. Only the one at
    /// the top of the work tree may define macros.
    fn reason_in_tree(&self, file: &[u8], work_tree: Option<&[u8]>) -> Option<&'static str> {
        let full = path::join(&self.cwd, file);
        let is_link = path::to_os(&full)
            .is_ok_and(|file| fs::symlink_metadata(file).is_ok_and(|m| m.is_symlink()));
        if is_link {
            return Some(ATTRIBUTES);
        }
        let top = work_tree.is_some_and(|top| {
            resolve_dots(&full) == resolve_dots(&path::join(top, b".gitattributes"))
        });
        self.reason(file, top)
    }

    /// Why the attributes file `file`, from where git runs, refuses.
    fn reason(&self, file: &[u8], macros_allowed: bool) -> Option<&'static str> {
        if file.is_empty() {
            return None;
        }
        let file = path::to_os(&path::join(&self.cwd, file))
            .map(|p| p.into_owned())
            .ok()?;
        match fs::metadata(&file) {
            Ok(metadata) if metadata.is_dir() => return None,
            Ok(_) => {}
            Err(err) => {
                return (!matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ))
                .then_some(ATTRIBUTES);
            }
        }
        let mut data = Vec::new();
        let read =
            File::open(&file).and_then(|f| f.take(ATTRIBUTES_MAX_BYTES + 1).read_to_end(&mut data));
        if read.is_err() || data.len() as u64 > ATTRIBUTES_MAX_BYTES {
            return Some(ATTRIBUTES);
        }
        match scan_attributes(&data, macros_allowed) {
            AttributesScan::Inert => None,
            AttributesScan::Converts => Some(ATTRIBUTES),
            AttributesScan::Warns => Some(ATTRIBUTES_WARNING),
        }
    }
}

/// `path` with its `.` and `..` components resolved by text alone.
fn resolve_dots(path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in path.split(|&b| path::is_dir_sep(b)) {
        match part {
            b"." => {}
            b".."
                if parts
                    .last()
                    .is_some_and(|&last| last != b".." && !last.is_empty()) =>
            {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join(&b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_are_resolved_by_text() {
        for (path, expected) in [
            ("a/b", "a/b"),
            ("./a/../b/c", "b/c"),
            ("../a", "../a"),
            ("a/../../b", "../b"),
            ("/a/..", ""),
        ] {
            assert_eq!(resolve_dots(path.as_bytes()), expected.as_bytes(), "{path}");
        }
    }

    #[test]
    fn a_line_end_split_between_reads_is_seen() {
        let guard = Guard {
            crlf: true,
            lf: false,
        };
        let mut reader = Guarded::new((&b"a\r"[..]).chain(&b"\nb"[..]), guard);
        assert!(io::copy(&mut reader, &mut io::sink()).is_err());
        assert_eq!(reader.refusal(), Some(CRLF));
        let mut reader = Guarded::new(&b"a\nb\r"[..], guard);
        assert!(io::copy(&mut reader, &mut io::sink()).is_ok());
        assert_eq!(reader.refusal(), None);
    }
}
