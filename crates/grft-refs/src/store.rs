//! Git reference store (`files` and `reftable` backends).

use std::collections::BTreeMap;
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

use grft_hash::ObjectFormat;

use crate::format::{
    is_per_worktree_ref,
    is_valid_refname,
};
use crate::loose::parse_loose_ref;
use crate::packed::PackedRefs;
use crate::reflog::{
    ReflogEntry,
    parse_reflog,
};
use crate::reftable::ReftableStack;
use crate::{
    MAX_SYMREF_DEPTH,
    RefBackend,
    RefError,
    RefTarget,
    Reference,
    ResolvedRef,
};

/// Result of resolving an abbreviated or full reference name via DWIM lookup,
/// including whether more than one DWIM candidate resolved.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DwimMatch {
    /// The highest-priority resolved reference in git's DWIM order.
    pub resolved: ResolvedRef,
    /// Whether at least one additional DWIM rule also resolved to a reference.
    pub ambiguous: bool,
}

/// DWIM lookup rules in git's priority order (`0..6`).
const DWIM_RULE_COUNT: usize = 6;

/// Maximum bytes read from a single loose reference file.
const MAX_LOOSE_REF_BYTES: usize = 64 * 1024;

/// Maximum bytes read from a `packed-refs` or reflog file.
const MAX_TABLE_FILE_BYTES: usize = 64 * 1024 * 1024;

/// Per-worktree subdirectories under `refs/` that live in `git_dir` rather
/// than `common_dir`.
const PER_WORKTREE_REF_SUBDIRS: [&str; 3] = ["bisect", "worktree", "rewritten"];

/// A git reference store supporting `files` and `reftable` backends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefStore {
    git_dir: PathBuf,
    common_dir: PathBuf,
    format: ObjectFormat,
    backend: RefBackend,
}

impl RefStore {
    /// Opens a reference store using the default `files` backend, with
    /// per-worktree state in `git_dir`, shared references in `common_dir`, and
    /// object IDs parsed under `format`.
    pub fn open(
        git_dir: impl Into<PathBuf>,
        common_dir: impl Into<PathBuf>,
        format: ObjectFormat,
    ) -> Self {
        Self::open_with_backend(git_dir, common_dir, format, RefBackend::Files)
    }

    /// Opens a `reftable`-backed reference store with per-worktree tables in
    /// `git_dir`, shared tables in `common_dir`, and object IDs parsed under
    /// `format`.
    pub fn open_reftable(
        git_dir: impl Into<PathBuf>,
        common_dir: impl Into<PathBuf>,
        format: ObjectFormat,
    ) -> Self {
        Self::open_with_backend(git_dir, common_dir, format, RefBackend::Reftable)
    }

    /// Opens a reference store with an explicit [`RefBackend`].
    pub fn open_with_backend(
        git_dir: impl Into<PathBuf>,
        common_dir: impl Into<PathBuf>,
        format: ObjectFormat,
        backend: RefBackend,
    ) -> Self {
        Self {
            git_dir: git_dir.into(),
            common_dir: common_dir.into(),
            format,
            backend,
        }
    }

    /// Configures whether this reference store uses the `reftable` backend.
    pub fn with_reftable(mut self, reftable: bool) -> Self {
        self.backend = if reftable {
            RefBackend::Reftable
        } else {
            RefBackend::Files
        };
        self
    }

    /// Returns the per-worktree git directory.
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// Returns the shared common directory (`packed-refs` and shared `refs/`).
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// Returns the object hash format used by this store.
    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    /// Returns the reference storage backend used by this store.
    pub const fn backend(&self) -> RefBackend {
        self.backend
    }

    /// Reads a reference by exact name without following symbolic targets.
    ///
    /// For `files`, checks the loose reference file first (choosing `git_dir`
    /// for per-worktree refs and non-`refs/` names, or `common_dir` for shared
    /// `refs/*`), and falls back to `packed-refs` for `refs/*`. For
    /// `reftable`, reads the appropriate reftable stack under `git_dir` or
    /// `common_dir`.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidRefname`] if `name` violates git's ref format
    /// rules (including path traversal such as `..`), [`RefError::InvalidPath`]
    /// if the path cannot be represented on the host OS, or a parsing / I/O
    /// error if the underlying reference storage is unreadable or malformed.
    pub fn read_raw(&self, name: &[u8]) -> Result<Option<Reference>, RefError> {
        if !is_valid_refname(name) {
            return Err(RefError::InvalidRefname {
                name: name.to_vec(),
            });
        }

        let base = if is_per_worktree_ref(name) || !name.starts_with(b"refs/") {
            &self.git_dir
        } else {
            &self.common_dir
        };

        if self.backend == RefBackend::Reftable {
            let stack = ReftableStack::open(&base.join("reftable"), self.format)?;
            return stack.read_ref(name);
        }

        let path = join_ref_path(base, name)?;
        if let Some(target) = self.read_loose_at(&path)? {
            return Ok(Some(Reference {
                name: name.to_vec(),
                target,
                peeled: None,
            }));
        }

        if name.starts_with(b"refs/")
            && !is_per_worktree_ref(name)
            && let Some(packed) = self.read_packed_refs()?
            && let Some((oid, peeled)) = packed.get(name)
        {
            return Ok(Some(Reference {
                name: name.to_vec(),
                target: RefTarget::Direct(oid),
                peeled,
            }));
        }

        Ok(None)
    }

    /// Resolves a reference by exact name, following [`RefTarget::Symbolic`]
    /// targets across up to [`MAX_SYMREF_DEPTH`] reads (up to
    /// `MAX_SYMREF_DEPTH - 1` symbolic hops).
    ///
    /// Returns `Ok(None)` if the reference does not exist or is a dangling
    /// symbolic reference.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::SymrefLoop`] if resolving symbolic references does not
    /// reach a direct object ID within [`MAX_SYMREF_DEPTH`] reads, or any error
    /// produced by [`Self::read_raw`].
    pub fn resolve(&self, name: &[u8]) -> Result<Option<ResolvedRef>, RefError> {
        let mut current = name.to_vec();
        let mut symref_chain = Vec::new();

        for _ in 0..MAX_SYMREF_DEPTH {
            let Some(reference) = self.read_raw(&current)? else {
                return Ok(None);
            };
            match reference.target {
                RefTarget::Direct(oid) => {
                    return Ok(Some(ResolvedRef {
                        name: reference.name,
                        oid,
                        peeled: reference.peeled,
                        symref_chain,
                    }));
                }
                RefTarget::Symbolic(next) => {
                    symref_chain.push(reference.name);
                    current = next;
                }
            }
        }

        Err(RefError::SymrefLoop {
            name: name.to_vec(),
            depth: MAX_SYMREF_DEPTH,
        })
    }

    /// Resolves an abbreviated or full reference name using git's 6-step DWIM
    /// lookup order:
    ///
    /// 1. `<name>`
    /// 2. `refs/<name>`
    /// 3. `refs/tags/<name>`
    /// 4. `refs/heads/<name>`
    /// 5. `refs/remotes/<name>`
    /// 6. `refs/remotes/<name>/HEAD`
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidRefname`] if `name` is invalid,
    /// [`RefError::SymrefLoop`] if a matching symref exceeds the depth limit,
    /// or any reading/parsing error from [`Self::resolve`].
    pub fn resolve_dwim(&self, name: &[u8]) -> Result<Option<ResolvedRef>, RefError> {
        if !is_valid_refname(name) {
            return Err(RefError::InvalidRefname {
                name: name.to_vec(),
            });
        }

        for rule in 0..DWIM_RULE_COUNT {
            let candidate = dwim_candidate(rule, name);
            if let Some(resolved) = self.resolve(&candidate)? {
                return Ok(Some(resolved));
            }
        }
        Ok(None)
    }

    /// Resolves `name` via git's 6-step DWIM lookup order and also reports
    /// whether more than one DWIM rule matched.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidRefname`] if `name` is invalid, or any
    /// reading/parsing error from [`Self::resolve`].
    pub fn resolve_dwim_detailed(&self, name: &[u8]) -> Result<Option<DwimMatch>, RefError> {
        if !is_valid_refname(name) {
            return Err(RefError::InvalidRefname {
                name: name.to_vec(),
            });
        }

        let mut first: Option<ResolvedRef> = None;
        let mut ambiguous = false;
        for rule in 0..DWIM_RULE_COUNT {
            let candidate = dwim_candidate(rule, name);
            if let Some(resolved) = self.resolve(&candidate)? {
                if first.is_none() {
                    first = Some(resolved);
                } else {
                    ambiguous = true;
                    break;
                }
            }
        }
        Ok(first.map(|resolved| DwimMatch {
            resolved,
            ambiguous,
        }))
    }

    /// Shortens a full reference name to the shortest unambiguous form using
    /// git's DWIM rules in reverse order.
    ///
    /// When `strict` is `true` (as in `git for-each-ref` and
    /// `git rev-parse --abbrev-ref=strict`), any match in another DWIM rule
    /// makes the shortened form ambiguous. When `strict` is `false` (as in
    /// `git symbolic-ref --short` and `git rev-parse --abbrev-ref=loose`), only
    /// higher-priority DWIM rules prevent shortening.
    ///
    /// # Errors
    ///
    /// Returns any reading or parsing error encountered while checking
    /// conflicting DWIM candidates.
    pub fn shorten_ref(&self, name: &[u8], strict: bool) -> Result<Vec<u8>, RefError> {
        for rule in (1..DWIM_RULE_COUNT).rev() {
            let Some(short) = extract_dwim_short(rule, name) else {
                continue;
            };
            if !is_valid_refname(short) {
                continue;
            }
            let conflict_end = if strict { DWIM_RULE_COUNT } else { rule };
            let mut conflicts = false;
            for other in 0..conflict_end {
                if other == rule {
                    continue;
                }
                let candidate = dwim_candidate(other, short);
                if self.resolve(&candidate)?.is_some() {
                    conflicts = true;
                    break;
                }
            }
            if !conflicts {
                return Ok(short.to_vec());
            }
        }
        Ok(name.to_vec())
    }

    /// Collects all references under `refs/` sorted by byte name.
    ///
    /// Reads `packed-refs` from `common_dir`, walks loose `refs/` in
    /// `common_dir` (and per-worktree `refs/bisect`, `refs/worktree`,
    /// `refs/rewritten` in `git_dir` when distinct), skips `*.lock` files, and
    /// overrides packed entries with loose entries (dropping the packed peeled
    /// OID when overridden).
    ///
    /// # Errors
    ///
    /// Returns [`RefError`] if `packed-refs`, any visited directory, or any
    /// loose reference file cannot be read or parsed.
    pub fn iter_refs(&self) -> Result<Vec<Reference>, RefError> {
        let mut refs: BTreeMap<Vec<u8>, Reference> = BTreeMap::new();
        let distinct_worktree = self.git_dir != self.common_dir;

        if self.backend == RefBackend::Reftable {
            let common_stack = ReftableStack::open(&self.common_dir.join("reftable"), self.format)?;
            common_stack.collect_refs(
                |name| {
                    name.starts_with(b"refs/") && (!distinct_worktree || !is_per_worktree_ref(name))
                },
                &mut refs,
            )?;
            if distinct_worktree {
                let wt_stack = ReftableStack::open(&self.git_dir.join("reftable"), self.format)?;
                wt_stack.collect_refs(
                    |name| name.starts_with(b"refs/") && is_per_worktree_ref(name),
                    &mut refs,
                )?;
            }
            return Ok(refs.into_values().collect());
        }

        if let Some(packed) = self.read_packed_refs()? {
            for (name, oid, peeled) in packed.iter() {
                if !name.starts_with(b"refs/") || is_per_worktree_ref(name) {
                    continue;
                }
                refs.insert(
                    name.to_vec(),
                    Reference {
                        name: name.to_vec(),
                        target: RefTarget::Direct(oid),
                        peeled,
                    },
                );
            }
        }

        let common_refs = self.common_dir.join("refs");
        self.walk_loose_dir(&common_refs, b"refs", distinct_worktree, &mut refs)?;

        if distinct_worktree {
            for sub in PER_WORKTREE_REF_SUBDIRS {
                let dir = self.git_dir.join("refs").join(sub);
                let mut prefix = Vec::with_capacity(5 + sub.len());
                prefix.extend_from_slice(b"refs/");
                prefix.extend_from_slice(sub.as_bytes());
                self.walk_loose_dir(&dir, &prefix, false, &mut refs)?;
            }
        }

        Ok(refs.into_values().collect())
    }

    /// Reads and parses the reflog for `name` (in oldest-to-newest order).
    ///
    /// Returns `Ok(Vec::new())` if no reflog exists for `name`.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidRefname`] if `name` is invalid,
    /// [`RefError::InvalidPath`] if the path cannot be represented on the host
    /// OS, [`RefError::TooLarge`] if a file exceeds the read limit, or
    /// parsing/I/O errors from [`parse_reflog`] / [`ReftableStack::read_reflog`].
    pub fn read_reflog(&self, name: &[u8]) -> Result<Vec<ReflogEntry>, RefError> {
        if !is_valid_refname(name) {
            return Err(RefError::InvalidRefname {
                name: name.to_vec(),
            });
        }
        let base = if is_per_worktree_ref(name) || !name.starts_with(b"refs/") {
            &self.git_dir
        } else {
            &self.common_dir
        };
        if self.backend == RefBackend::Reftable {
            let stack = ReftableStack::open(&base.join("reftable"), self.format)?;
            return stack.read_reflog(name);
        }
        let path = join_ref_path(&base.join("logs"), name)?;
        match read_capped(&path, MAX_TABLE_FILE_BYTES)? {
            Some(data) => parse_reflog(self.format, &data),
            None => Ok(Vec::new()),
        }
    }

    fn read_packed_refs(&self) -> Result<Option<PackedRefs>, RefError> {
        let path = self.common_dir.join("packed-refs");
        match read_capped(&path, MAX_TABLE_FILE_BYTES)? {
            Some(data) => Ok(Some(PackedRefs::parse(self.format, &data)?)),
            None => Ok(None),
        }
    }

    fn read_loose_at(&self, path: &Path) -> Result<Option<RefTarget>, RefError> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(RefError::Io(err)),
        };

        if meta.file_type().is_dir() {
            return Ok(None);
        }

        if meta.file_type().is_symlink()
            && let Ok(target) = fs::read_link(path)
        {
            let target_bytes = os_to_bytes(&target);
            if target_bytes.starts_with(b"refs/") && is_valid_refname(&target_bytes) {
                return Ok(Some(RefTarget::Symbolic(target_bytes)));
            }
        }

        let Some(data) = read_capped(path, MAX_LOOSE_REF_BYTES)? else {
            return Ok(None);
        };
        parse_loose_ref(self.format, &data).map(Some)
    }

    fn walk_loose_dir(
        &self,
        dir: &Path,
        prefix: &[u8],
        skip_worktree_subdirs: bool,
        out: &mut BTreeMap<Vec<u8>, Reference>,
    ) -> Result<(), RefError> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotADirectory => return Ok(()),
            Err(err) => return Err(RefError::Io(err)),
        };

        for entry in entries {
            let entry = entry?;
            let file_name = entry.file_name();
            let name_bytes = os_to_bytes_ref(&file_name);
            if name_bytes.starts_with(b".") || name_bytes.ends_with(b".lock") {
                continue;
            }
            if skip_worktree_subdirs
                && prefix == b"refs"
                && PER_WORKTREE_REF_SUBDIRS
                    .iter()
                    .any(|s| s.as_bytes() == name_bytes)
            {
                continue;
            }

            let mut full_name = Vec::with_capacity(prefix.len() + 1 + name_bytes.len());
            full_name.extend_from_slice(prefix);
            full_name.push(b'/');
            full_name.extend_from_slice(name_bytes);

            let file_type = entry.file_type()?;
            let entry_path = entry.path();
            if file_type.is_dir() {
                self.walk_loose_dir(&entry_path, &full_name, false, out)?;
                continue;
            }

            if !is_valid_refname(&full_name) {
                continue;
            }

            if let Some(target) = self.read_loose_at(&entry_path)? {
                out.insert(
                    full_name.clone(),
                    Reference {
                        name: full_name,
                        target,
                        peeled: None,
                    },
                );
            }
        }

        Ok(())
    }
}

pub(crate) fn read_capped(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>, RefError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
                    | io::ErrorKind::IsADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied && path.is_dir() => {
            return Ok(None);
        }
        Err(err) => return Err(RefError::Io(err)),
    };
    let mut data = Vec::new();
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    match file.take(limit).read_to_end(&mut data) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::IsADirectory => return Ok(None),
        Err(err) => return Err(RefError::Io(err)),
    }
    if data.len() > max_bytes {
        return Err(RefError::TooLarge { max: max_bytes });
    }
    Ok(Some(data))
}

fn join_ref_path(base: &Path, refname: &[u8]) -> Result<PathBuf, RefError> {
    let mut path = base.to_path_buf();
    for component in refname.split(|&b| b == b'/') {
        path.push(bytes_to_os(component).ok_or_else(|| RefError::InvalidPath {
            path: refname.to_vec(),
        })?);
    }
    Ok(path)
}

pub(crate) fn bytes_to_os(bytes: &[u8]) -> Option<&std::ffi::OsStr> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes).ok().map(std::ffi::OsStr::new)
    }
}

fn os_to_bytes_ref(os: &std::ffi::OsStr) -> &[u8] {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        os.as_bytes()
    }
    #[cfg(not(unix))]
    {
        os.as_encoded_bytes()
    }
}

fn os_to_bytes(path: &Path) -> Vec<u8> {
    let raw = os_to_bytes_ref(path.as_os_str());
    if cfg!(windows) {
        raw.iter()
            .map(|&b| if b == b'\\' { b'/' } else { b })
            .collect()
    } else {
        raw.to_vec()
    }
}

fn dwim_candidate(rule: usize, name: &[u8]) -> Vec<u8> {
    const PREFIXES: [&[u8]; 5] = [
        b"",
        b"refs/",
        b"refs/tags/",
        b"refs/heads/",
        b"refs/remotes/",
    ];
    if let Some(prefix) = PREFIXES.get(rule) {
        let mut candidate = Vec::with_capacity(prefix.len() + name.len());
        candidate.extend_from_slice(prefix);
        candidate.extend_from_slice(name);
        candidate
    } else {
        let mut candidate =
            Vec::with_capacity(b"refs/remotes/".len() + name.len() + b"/HEAD".len());
        candidate.extend_from_slice(b"refs/remotes/");
        candidate.extend_from_slice(name);
        candidate.extend_from_slice(b"/HEAD");
        candidate
    }
}

fn extract_dwim_short(rule: usize, full: &[u8]) -> Option<&[u8]> {
    let short = match rule {
        5 => full
            .strip_prefix(b"refs/remotes/")?
            .strip_suffix(b"/HEAD")?,
        4 => full.strip_prefix(b"refs/remotes/")?,
        3 => full.strip_prefix(b"refs/heads/")?,
        2 => full.strip_prefix(b"refs/tags/")?,
        1 => full.strip_prefix(b"refs/")?,
        _ => return None,
    };
    (!short.is_empty()).then_some(short)
}

#[cfg(test)]
mod tests;
