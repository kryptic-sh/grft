//! Filesystem object database (loose objects, packfiles, MIDX, alternates,
//! and commit-graph).

mod history;

use std::collections::{
    BTreeSet,
    HashSet,
};
use std::fs::File;
use std::io;
use std::path::{
    Path,
    PathBuf,
};
use std::sync::{
    Arc,
    OnceLock,
};

use grft_hash::{
    MIN_SHORT_ID_LEN,
    ObjectFormat,
    ObjectId,
    ShallowError,
    ShortId,
};
use grft_object::ObjectType;

use crate::alternates::discover_alternates;
use crate::commit_graph::{
    CommitGraph,
    CommitGraphEntry,
};
use crate::midx::MultiPackIndex;
use crate::pack::{
    MAX_DELTA_DEPTH,
    PackFile,
    PackIndex,
};
use crate::{
    DEFAULT_OBJECT_MAX_BYTES,
    ObjectHeader,
    OdbError,
    RawObject,
    decode_loose_header,
    decode_loose_object,
};

const EMPTY_TREE_SHA1: ObjectId = ObjectId::sha1([
    0x4b, 0x82, 0x5d, 0xc6, 0x42, 0xcb, 0x6e, 0xb9, 0xa0, 0x60, 0xe5, 0x4b, 0xf8, 0xd6, 0x92, 0x88,
    0xfb, 0xee, 0x49, 0x04,
]);

const EMPTY_TREE_SHA256: ObjectId = ObjectId::sha256([
    0x6e, 0xf1, 0x9b, 0x41, 0x22, 0x5c, 0x53, 0x69, 0xf1, 0xc1, 0x04, 0xd4, 0x5d, 0x8d, 0x85, 0xef,
    0xa9, 0xb0, 0x57, 0xb5, 0x3b, 0x14, 0xb4, 0xb9, 0xb9, 0x39, 0xdd, 0x74, 0xde, 0xcc, 0x53, 0x21,
]);

fn is_empty_tree(oid: &ObjectId) -> bool {
    *oid == EMPTY_TREE_SHA1 || *oid == EMPTY_TREE_SHA256
}

#[derive(Debug, Clone)]
struct PackSlot {
    pack_path: PathBuf,
    index: PackIndex,
    pack: Arc<OnceLock<PackFile>>,
    format: ObjectFormat,
}

impl PackSlot {
    fn pack_file(&self) -> Result<&PackFile, OdbError> {
        if let Some(pack) = self.pack.get() {
            return Ok(pack);
        }
        let loaded = PackFile::open(self.format, &self.pack_path)?;
        if loaded.pack_checksum() != self.index.pack_checksum() {
            return Err(OdbError::PackChecksumMismatch {
                expected: self.index.pack_checksum(),
                actual: loaded.pack_checksum(),
            });
        }
        let _ = self.pack.set(loaded);
        Ok(self.pack.get().expect("pack initialized"))
    }
}

#[derive(Debug, Clone)]
struct MidxPackSlot {
    pack_path: PathBuf,
    pack: Arc<OnceLock<PackFile>>,
    format: ObjectFormat,
}

impl MidxPackSlot {
    fn pack_file(&self) -> Result<&PackFile, OdbError> {
        if let Some(pack) = self.pack.get() {
            return Ok(pack);
        }
        let loaded = PackFile::open(self.format, &self.pack_path)?;
        let _ = self.pack.set(loaded);
        Ok(self.pack.get().expect("pack initialized"))
    }
}

#[derive(Debug, Clone, Default)]
struct PackCatalog {
    midx: Option<MultiPackIndex>,
    midx_packs: Vec<MidxPackSlot>,
    extra_packs: Vec<PackSlot>,
}

/// Result of resolving an abbreviated or full [`ShortId`] in an [`Odb`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixMatch {
    /// No object in the database matched the prefix.
    None,
    /// Exactly one object in the database matched the prefix.
    Unique(ObjectId),
    /// Multiple distinct objects in the database matched the prefix, sorted by
    /// [`ObjectId`].
    Ambiguous(Vec<ObjectId>),
}

/// A git object database rooted at an `objects` directory.
#[derive(Debug, Clone)]
pub struct Odb {
    objects_dir: PathBuf,
    format: ObjectFormat,
    max_object_bytes: usize,
    use_midx: bool,
    use_commit_graph: bool,
    extra_alternate_dirs: Vec<PathBuf>,
    packs: OnceLock<PackCatalog>,
    alternates: OnceLock<Vec<Self>>,
    commit_graph: OnceLock<Option<CommitGraph>>,
    shallow_file: Option<PathBuf>,
    shallow: OnceLock<Result<Option<HashSet<ObjectId>>, ShallowError>>,
}

impl PartialEq for Odb {
    fn eq(&self, other: &Self) -> bool {
        self.objects_dir == other.objects_dir
            && self.format == other.format
            && self.max_object_bytes == other.max_object_bytes
            && self.use_midx == other.use_midx
            && self.use_commit_graph == other.use_commit_graph
            && self.extra_alternate_dirs == other.extra_alternate_dirs
            && self.shallow_file == other.shallow_file
    }
}

impl Eq for Odb {}

impl Odb {
    /// Opens an object database at `objects_dir` using `format` and
    /// [`DEFAULT_OBJECT_MAX_BYTES`].
    ///
    /// It knows of no shallow file: for a repository's history, name one with
    /// [`Self::with_shallow_file`].
    pub fn open(objects_dir: impl Into<PathBuf>, format: ObjectFormat) -> Self {
        Self {
            objects_dir: objects_dir.into(),
            format,
            max_object_bytes: DEFAULT_OBJECT_MAX_BYTES,
            use_midx: true,
            use_commit_graph: true,
            extra_alternate_dirs: Vec::new(),
            packs: OnceLock::new(),
            alternates: OnceLock::new(),
            commit_graph: OnceLock::new(),
            shallow_file: None,
            shallow: OnceLock::new(),
        }
    }

    /// Names the repository's shallow file, which need not exist: the commits
    /// it lists have no parents, and while it can be opened no commit-graph
    /// is used. It is read when history first is.
    pub fn with_shallow_file(mut self, file: Option<PathBuf>) -> Self {
        self.shallow_file = file;
        self.shallow = OnceLock::new();
        self
    }

    /// Sets the maximum uncompressed object payload size accepted by
    /// [`Self::read_object`].
    pub const fn with_max_object_bytes(mut self, max_bytes: usize) -> Self {
        self.max_object_bytes = max_bytes;
        self
    }

    /// Adds explicit alternate object directories (such as from
    /// `GIT_ALTERNATE_OBJECT_DIRECTORIES`) to search before
    /// `<objects_dir>/info/alternates`.
    pub fn with_alternate_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.extra_alternate_dirs = dirs;
        self.alternates = OnceLock::new();
        self
    }

    /// Enables or disables using `pack/multi-pack-index` when present
    /// (`core.multiPackIndex`). Enabled by default.
    pub fn with_multi_pack_index(mut self, enabled: bool) -> Self {
        self.use_midx = enabled;
        self.packs = OnceLock::new();
        self
    }

    /// Enables or disables using `info/commit-graph` /
    /// `info/commit-graphs/commit-graph-chain` (`core.commitGraph`). Enabled by
    /// default.
    pub fn with_commit_graph(mut self, enabled: bool) -> Self {
        self.use_commit_graph = enabled;
        self.commit_graph = OnceLock::new();
        self
    }

    /// The `objects` directory backing this store.
    pub fn objects_dir(&self) -> &Path {
        &self.objects_dir
    }

    /// The object hash format used by this store.
    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    /// The maximum uncompressed object payload size accepted by
    /// [`Self::read_object`].
    pub const fn max_object_bytes(&self) -> usize {
        self.max_object_bytes
    }

    /// Returns the loose object file path (`<objects_dir>/<xx>/<rest>`) for `oid`.
    pub fn loose_path(&self, oid: &ObjectId) -> PathBuf {
        let hex = oid.to_string();
        let (fanout, rest) = hex.split_at(2);
        self.objects_dir.join(fanout).join(rest)
    }

    /// Returns the discovered alternate object databases in lookup order,
    /// including `GIT_ALTERNATE_OBJECT_DIRECTORIES` entries and transitive
    /// `info/alternates` up to [`crate::MAX_ALTERNATE_DEPTH`].
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if an `info/alternates` file is unreadable,
    /// malformed, or exceeds the size limit.
    pub fn alternates(&self) -> Result<&[Self], OdbError> {
        if let Some(alts) = self.alternates.get() {
            return Ok(alts);
        }
        let dirs = discover_alternates(&self.objects_dir, &self.extra_alternate_dirs)?;
        let alts: Vec<Self> = dirs
            .into_iter()
            .map(|dir| {
                let empty_alts = OnceLock::new();
                let _ = empty_alts.set(Vec::new());
                Self {
                    objects_dir: dir,
                    format: self.format,
                    max_object_bytes: self.max_object_bytes,
                    use_midx: self.use_midx,
                    use_commit_graph: self.use_commit_graph,
                    extra_alternate_dirs: Vec::new(),
                    packs: OnceLock::new(),
                    alternates: empty_alts,
                    commit_graph: OnceLock::new(),
                    shallow_file: None,
                    shallow: OnceLock::new(),
                }
            })
            .collect();
        let _ = self.alternates.set(alts);
        Ok(self.alternates.get().expect("alternates initialized"))
    }

    /// Looks up commit metadata for `oid` from the repository's commit-graph
    /// (or an alternate's commit-graph), lazily loading the graph on first
    /// call.
    ///
    /// Returns `None` if `core.commitGraph` is disabled, no valid commit-graph
    /// exists, `oid` is not present in the graph, or the shallow file can be
    /// opened: the graph holds the parents the commits name, and git reads
    /// none in a shallow repository.
    pub fn commit_graph_entry(&self, oid: &ObjectId) -> Option<CommitGraphEntry> {
        if !self.use_commit_graph || oid.format() != self.format {
            return None;
        }
        // A malformed file is reported by whatever then reads the commit.
        if !matches!(self.shallow_commits(), Ok(None)) {
            return None;
        }
        if let Some(entry) = self.local_commit_graph().and_then(|cg| cg.lookup(oid)) {
            return Some(entry);
        }
        if let Ok(alts) = self.alternates() {
            for alt in alts {
                if let Some(entry) = alt.local_commit_graph().and_then(|cg| cg.lookup(oid)) {
                    return Some(entry);
                }
            }
        }
        None
    }

    fn local_commit_graph(&self) -> Option<&CommitGraph> {
        if !self.use_commit_graph {
            return None;
        }
        self.commit_graph
            .get_or_init(|| {
                CommitGraph::open_from_objects_dir(&self.objects_dir, self.format)
                    .ok()
                    .flatten()
            })
            .as_ref()
    }

    /// Resolves an abbreviated or full [`ShortId`] against loose and packed
    /// objects in this store and its alternates, deduplicating objects present
    /// in multiple stores.
    ///
    /// Full-length prefixes use [`Self::exists`] (including well-known empty
    /// trees). Abbreviated prefixes inspect the matching loose fanout directory
    /// and every pack index's fanout bucket.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::FormatMismatch`] if `prefix.format() != self.format()`,
    /// [`OdbError::Io`] if scanning loose or pack directories fails, or a pack
    /// index / alternates error if an index or `info/alternates` file is malformed.
    pub fn resolve_prefix(&self, prefix: &ShortId) -> Result<PrefixMatch, OdbError> {
        if prefix.format() != self.format {
            return Err(OdbError::FormatMismatch {
                expected: self.format,
                actual: prefix.format(),
            });
        }

        if let Some(oid) = prefix.to_full() {
            return if self.exists(&oid)? {
                Ok(PrefixMatch::Unique(oid))
            } else {
                Ok(PrefixMatch::None)
            };
        }

        let mut matches = BTreeSet::new();
        self.collect_prefix_matches_local(prefix, &mut matches)?;
        for alt in self.alternates()? {
            alt.collect_prefix_matches_local(prefix, &mut matches)?;
        }

        match matches.len() {
            0 => Ok(PrefixMatch::None),
            1 => Ok(PrefixMatch::Unique(
                matches.into_iter().next().expect("non-empty set"),
            )),
            _ => Ok(PrefixMatch::Ambiguous(matches.into_iter().collect())),
        }
    }

    fn collect_prefix_matches_local(
        &self,
        prefix: &ShortId,
        matches: &mut BTreeSet<ObjectId>,
    ) -> Result<(), OdbError> {
        for oid in self.loose_bucket_oids(prefix.prefix_byte())? {
            if prefix.matches(&oid) {
                matches.insert(oid);
            }
        }
        let catalog = self.pack_catalog()?;
        if let Some(midx) = &catalog.midx {
            for oid in midx.prefix_matches(prefix) {
                matches.insert(oid);
            }
        }
        for slot in &catalog.extra_packs {
            for oid in slot.index.prefix_matches(prefix) {
                matches.insert(oid);
            }
        }
        Ok(())
    }

    /// Computes the shortest prefix length (in hex digits, at least
    /// `max(min_len, MIN_SHORT_ID_LEN)`) needed to uniquely distinguish `oid`
    /// from all other objects in this store and its alternates.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::FormatMismatch`] if `oid.format() != self.format()`,
    /// [`OdbError::Io`] if scanning loose or pack directories fails, or a pack
    /// index / alternates error if an index or `info/alternates` file is malformed.
    pub fn shortest_unique_prefix_len(
        &self,
        oid: &ObjectId,
        min_len: usize,
    ) -> Result<usize, OdbError> {
        self.check_format(oid)?;
        let max_len = self.format.hex_len();
        let mut needed = min_len.clamp(MIN_SHORT_ID_LEN, max_len);
        if needed == max_len {
            return Ok(max_len);
        }

        let bucket = oid.as_bytes()[0];
        let mut check_other = |other: ObjectId| {
            if other != *oid {
                let common = common_hex_prefix_len(oid.as_bytes(), other.as_bytes());
                needed = needed.max((common + 1).min(max_len));
            }
        };

        self.visit_bucket_oids_local(bucket, &mut check_other)?;
        for alt in self.alternates()? {
            alt.visit_bucket_oids_local(bucket, &mut check_other)?;
        }

        Ok(needed)
    }

    fn visit_bucket_oids_local(
        &self,
        bucket: u8,
        visitor: &mut impl FnMut(ObjectId),
    ) -> Result<(), OdbError> {
        for loose_oid in self.loose_bucket_oids(bucket)? {
            visitor(loose_oid);
        }
        let catalog = self.pack_catalog()?;
        if let Some(midx) = &catalog.midx {
            for packed_oid in midx.bucket_oids(bucket) {
                visitor(packed_oid);
            }
        }
        for slot in &catalog.extra_packs {
            for packed_oid in slot.index.bucket_oids(bucket) {
                visitor(packed_oid);
            }
        }
        Ok(())
    }

    /// Returns whether an object exists in loose or packed storage for `oid`.
    ///
    /// Checks existence without decompressing or verifying the object's
    /// contents.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::FormatMismatch`] if `oid.format() != self.format()`,
    /// [`OdbError::Io`] if querying metadata or scanning packs fails, or a pack
    /// index validation error if a `.idx` file is malformed.
    pub fn exists(&self, oid: &ObjectId) -> Result<bool, OdbError> {
        self.check_format(oid)?;
        if is_empty_tree(oid) {
            return Ok(true);
        }
        if self.exists_local(oid)? {
            return Ok(true);
        }
        for alt in self.alternates()? {
            if alt.exists_local(oid)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn exists_local(&self, oid: &ObjectId) -> Result<bool, OdbError> {
        match std::fs::metadata(self.loose_path(oid)) {
            Ok(meta) if meta.is_file() => return Ok(true),
            Ok(_) => {}
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(err) => return Err(OdbError::Io(err)),
        }
        let catalog = self.pack_catalog()?;
        if let Some(midx) = &catalog.midx
            && midx.lookup(oid).is_some()
        {
            return Ok(true);
        }
        for slot in &catalog.extra_packs {
            if slot.index.lookup(oid).is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// This store's own `.pack` files that hold `oid`, for the writer to
    /// freshen. Packs that cannot be read hold nothing.
    pub(crate) fn local_packs_holding(&self, oid: &ObjectId) -> Vec<&Path> {
        let Ok(catalog) = self.pack_catalog() else {
            return Vec::new();
        };
        let indexed = catalog
            .midx
            .as_ref()
            .and_then(|midx| midx.lookup(oid))
            .and_then(|entry| catalog.midx_packs.get(entry.pack_index as usize))
            .map(|slot| slot.pack_path.as_path());
        let rest = catalog
            .extra_packs
            .iter()
            .filter(|slot| slot.index.lookup(oid).is_some())
            .map(|slot| slot.pack_path.as_path());
        indexed.into_iter().chain(rest).collect()
    }

    /// Reads and decodes only the object header (`kind` and `size`) for `oid`
    /// from loose or packed storage.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::FormatMismatch`] if `oid.format() != self.format()`,
    /// [`OdbError::NotFound`] if the object does not exist, or an
    /// [`OdbError`] describing any I/O, decompression, pack, or header error.
    pub fn read_header(&self, oid: &ObjectId) -> Result<ObjectHeader, OdbError> {
        self.read_header_with_depth(oid, 0)
    }

    /// Reads, decompresses, and hash-verifies the object for `oid` from loose
    /// or packed storage.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::FormatMismatch`] if `oid.format() != self.format()`,
    /// [`OdbError::NotFound`] if the object does not exist,
    /// [`OdbError::TooLarge`] if the object size exceeds
    /// [`Self::max_object_bytes()`], [`OdbError::HashMismatch`] if the decoded
    /// content hashes to a different ID than `oid`, or an [`OdbError`]
    /// describing any I/O, decompression, pack, or delta error.
    pub fn read_object(&self, oid: &ObjectId) -> Result<RawObject, OdbError> {
        self.read_object_with_depth(oid, 0)
    }

    fn read_header_with_depth(
        &self,
        oid: &ObjectId,
        depth: usize,
    ) -> Result<ObjectHeader, OdbError> {
        self.check_format(oid)?;
        if depth >= MAX_DELTA_DEPTH {
            return Err(OdbError::DeltaDepthExceeded {
                max: MAX_DELTA_DEPTH,
            });
        }
        if is_empty_tree(oid) {
            return Ok(ObjectHeader {
                kind: ObjectType::Tree,
                size: 0,
            });
        }
        match self.read_header_local(self, oid, depth) {
            Ok(Some(hdr)) => return Ok(hdr),
            Ok(None) => {}
            Err(err) => return Err(err),
        }
        for alt in self.alternates()? {
            if let Some(hdr) = alt.read_header_local(self, oid, depth)? {
                return Ok(hdr);
            }
        }
        Err(OdbError::NotFound(*oid))
    }

    fn read_header_local(
        &self,
        root: &Self,
        oid: &ObjectId,
        depth: usize,
    ) -> Result<Option<ObjectHeader>, OdbError> {
        match self.open_loose_file(oid) {
            Ok(file) => return decode_loose_header(file).map(Some),
            Err(OdbError::NotFound(_)) => {}
            Err(err) => return Err(err),
        }
        let catalog = self.pack_catalog()?;
        if let Some(midx) = &catalog.midx
            && let Some(entry) = midx.lookup(oid)
            && let Some(slot) = catalog.midx_packs.get(entry.pack_index as usize)
        {
            let pack = slot.pack_file()?;
            return pack
                .read_header_at_depth(entry.offset, depth, &mut |base_oid, next_depth| {
                    Ok(root.read_header_with_depth(base_oid, next_depth)?.kind)
                })
                .map(Some);
        }
        for slot in &catalog.extra_packs {
            if let Some(entry) = slot.index.lookup(oid) {
                let pack = slot.pack_file()?;
                return pack
                    .read_header_at_depth(entry.offset, depth, &mut |base_oid, next_depth| {
                        Ok(root.read_header_with_depth(base_oid, next_depth)?.kind)
                    })
                    .map(Some);
            }
        }
        Ok(None)
    }

    fn read_object_with_depth(&self, oid: &ObjectId, depth: usize) -> Result<RawObject, OdbError> {
        self.check_format(oid)?;
        if depth >= MAX_DELTA_DEPTH {
            return Err(OdbError::DeltaDepthExceeded {
                max: MAX_DELTA_DEPTH,
            });
        }
        if is_empty_tree(oid) {
            return Ok(RawObject {
                kind: ObjectType::Tree,
                data: Vec::new(),
            });
        }
        match self.read_object_local(self, oid, depth) {
            Ok(Some(obj)) => return Ok(obj),
            Ok(None) => {}
            Err(err) => return Err(err),
        }
        for alt in self.alternates()? {
            if let Some(obj) = alt.read_object_local(self, oid, depth)? {
                return Ok(obj);
            }
        }
        Err(OdbError::NotFound(*oid))
    }

    fn read_object_local(
        &self,
        root: &Self,
        oid: &ObjectId,
        depth: usize,
    ) -> Result<Option<RawObject>, OdbError> {
        match self.open_loose_file(oid) {
            Ok(file) => {
                let (actual, object) =
                    decode_loose_object(self.format, file, self.max_object_bytes)?;
                if actual != *oid {
                    return Err(OdbError::HashMismatch {
                        expected: *oid,
                        actual,
                    });
                }
                return Ok(Some(object));
            }
            Err(OdbError::NotFound(_)) => {}
            Err(err) => return Err(err),
        }
        let catalog = self.pack_catalog()?;
        if let Some(midx) = &catalog.midx
            && let Some(entry) = midx.lookup(oid)
            && let Some(slot) = catalog.midx_packs.get(entry.pack_index as usize)
        {
            let pack = slot.pack_file()?;
            let object = pack.read_object_at_depth(
                entry.offset,
                self.max_object_bytes,
                depth,
                &mut |base_oid, next_depth| root.read_object_with_depth(base_oid, next_depth),
            )?;
            let actual = grft_object::hash_object(self.format, object.kind, &object.data)?;
            if actual != *oid {
                return Err(OdbError::HashMismatch {
                    expected: *oid,
                    actual,
                });
            }
            return Ok(Some(object));
        }
        for slot in &catalog.extra_packs {
            if let Some(entry) = slot.index.lookup(oid) {
                let pack = slot.pack_file()?;
                let object = pack.read_object_at_depth(
                    entry.offset,
                    self.max_object_bytes,
                    depth,
                    &mut |base_oid, next_depth| root.read_object_with_depth(base_oid, next_depth),
                )?;
                let actual = grft_object::hash_object(self.format, object.kind, &object.data)?;
                if actual != *oid {
                    return Err(OdbError::HashMismatch {
                        expected: *oid,
                        actual,
                    });
                }
                return Ok(Some(object));
            }
        }
        Ok(None)
    }

    fn loose_bucket_oids(&self, prefix_byte: u8) -> Result<Vec<ObjectId>, OdbError> {
        let dir_name = format!("{prefix_byte:02x}");
        let dir_path = self.objects_dir.join(&dir_name);
        let entries = match std::fs::read_dir(&dir_path) {
            Ok(entries) => entries,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(Vec::new());
            }
            Err(err) => return Err(OdbError::Io(err)),
        };

        let rest_hex_len = self.format.hex_len() - 2;
        let mut oids = Vec::new();
        for entry in entries {
            let entry = entry?;
            let file_name = entry.file_name();
            let name_bytes = file_name.as_encoded_bytes();
            if name_bytes.len() != rest_hex_len
                || !name_bytes
                    .iter()
                    .all(|&b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                continue;
            }
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                continue;
            }
            if !file_type.is_file() && !std::fs::metadata(entry.path()).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let mut hex = Vec::with_capacity(self.format.hex_len());
            hex.extend_from_slice(dir_name.as_bytes());
            hex.extend_from_slice(name_bytes);
            if let Ok(oid) = ObjectId::from_hex(self.format, &hex) {
                oids.push(oid);
            }
        }
        Ok(oids)
    }

    fn pack_catalog(&self) -> Result<&PackCatalog, OdbError> {
        if let Some(catalog) = self.packs.get() {
            return Ok(catalog);
        }
        let loaded = self.scan_pack_catalog()?;
        let _ = self.packs.set(loaded);
        Ok(self.packs.get().expect("packs initialized"))
    }

    fn scan_pack_catalog(&self) -> Result<PackCatalog, OdbError> {
        let pack_dir = self.objects_dir.join("pack");
        let entries = match std::fs::read_dir(&pack_dir) {
            Ok(entries) => entries,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(PackCatalog::default());
            }
            Err(err) => return Err(OdbError::Io(err)),
        };

        let mut idx_paths = Vec::new();
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension() == Some(std::ffi::OsStr::new("idx")) && path.is_file() {
                idx_paths.push(path);
            }
        }
        idx_paths.sort();

        if self.use_midx
            && let Some(catalog) = self.try_load_midx_catalog(&pack_dir, &idx_paths)?
        {
            return Ok(catalog);
        }

        let extra_packs = self.open_idx_slots(&idx_paths, None)?;
        Ok(PackCatalog {
            midx: None,
            midx_packs: Vec::new(),
            extra_packs,
        })
    }

    fn try_load_midx_catalog(
        &self,
        pack_dir: &Path,
        idx_paths: &[PathBuf],
    ) -> Result<Option<PackCatalog>, OdbError> {
        let midx_path = pack_dir.join("multi-pack-index");
        let Ok(midx) = MultiPackIndex::open(self.format, &midx_path) else {
            return Ok(None);
        };

        let mut midx_packs = Vec::with_capacity(midx.pack_names().len());
        let mut indexed_names = HashSet::with_capacity(midx.pack_names().len());
        for raw_name in midx.pack_names() {
            let Some(pack_path) = resolve_midx_pack_path(pack_dir, raw_name) else {
                return Ok(None);
            };
            if !pack_path.is_file() {
                return Ok(None);
            }
            indexed_names.insert(raw_name.as_slice());
            midx_packs.push(MidxPackSlot {
                pack_path,
                pack: Arc::new(OnceLock::new()),
                format: self.format,
            });
        }

        let extra_packs = self.open_idx_slots(idx_paths, Some(&indexed_names))?;
        Ok(Some(PackCatalog {
            midx: Some(midx),
            midx_packs,
            extra_packs,
        }))
    }

    fn open_idx_slots(
        &self,
        idx_paths: &[PathBuf],
        skip_names: Option<&HashSet<&[u8]>>,
    ) -> Result<Vec<PackSlot>, OdbError> {
        let mut slots = Vec::with_capacity(idx_paths.len());
        for idx_path in idx_paths {
            if let Some(skip) = skip_names
                && let Some(name) = idx_path.file_name()
                && skip.contains(name.as_encoded_bytes())
            {
                continue;
            }
            let pack_path = idx_path.with_extension("pack");
            if !pack_path.is_file() {
                continue;
            }
            let index = PackIndex::open(self.format, idx_path)?;
            slots.push(PackSlot {
                pack_path,
                index,
                pack: Arc::new(OnceLock::new()),
                format: self.format,
            });
        }
        Ok(slots)
    }

    fn check_format(&self, oid: &ObjectId) -> Result<(), OdbError> {
        if oid.format() != self.format {
            return Err(OdbError::FormatMismatch {
                expected: self.format,
                actual: oid.format(),
            });
        }
        Ok(())
    }

    fn open_loose_file(&self, oid: &ObjectId) -> Result<File, OdbError> {
        self.check_format(oid)?;
        let path = self.loose_path(oid);
        File::open(&path).map_err(|err| {
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) {
                OdbError::NotFound(*oid)
            } else {
                OdbError::Io(err)
            }
        })
    }
}

fn resolve_midx_pack_path(pack_dir: &Path, raw_idx_name: &[u8]) -> Option<PathBuf> {
    let Ok(idx_name) = std::str::from_utf8(raw_idx_name) else {
        return None;
    };
    if idx_name.contains('/') || idx_name.contains('\\') || idx_name.contains('\0') {
        return None;
    }
    let stem = idx_name.strip_suffix(".idx")?;
    if stem.is_empty() || stem == "." || stem == ".." {
        return None;
    }
    Some(pack_dir.join(format!("{stem}.pack")))
}

fn common_hex_prefix_len(a: &[u8], b: &[u8]) -> usize {
    let mut len = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        if x == y {
            len += 2;
        } else {
            if (x >> 4) == (y >> 4) {
                len += 1;
            }
            break;
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use grft_hash::{
        Hasher,
        MIN_SHORT_ID_LEN,
        ObjectFormat,
        ObjectId,
        ShortId,
    };
    use grft_object::{
        ObjectType,
        hash_object,
    };

    use super::{
        EMPTY_TREE_SHA1,
        EMPTY_TREE_SHA256,
        Odb,
        PrefixMatch,
    };
    use crate::pack::PackIndex;
    use crate::{
        DEFAULT_OBJECT_MAX_BYTES,
        ObjectHeader,
        OdbError,
        RawObject,
    };

    const SHA1_V1_IDX: &[u8] = include_bytes!("../testdata/sha1-v1.idx");
    const SHA1_V1_PACK: &[u8] = include_bytes!("../testdata/sha1-v1.pack");
    const SHA1_V2_IDX: &[u8] = include_bytes!("../testdata/sha1-v2.idx");
    const SHA1_V2_PACK: &[u8] = include_bytes!("../testdata/sha1-v2.pack");
    const SHA256_OFS_IDX: &[u8] = include_bytes!("../testdata/sha256-v2.idx");
    const SHA256_OFS_PACK: &[u8] = include_bytes!("../testdata/sha256-v2.pack");
    const SHA256_REF_IDX: &[u8] = include_bytes!("../testdata/sha256-ref.idx");
    const SHA256_REF_PACK: &[u8] = include_bytes!("../testdata/sha256-ref.pack");

    fn write_loose_bytes(odb: &Odb, oid: &ObjectId, zlib_bytes: &[u8]) {
        let path = odb.loose_path(oid);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, zlib_bytes).unwrap();
    }

    fn write_pack_pair(objects_dir: &std::path::Path, stem: &str, idx: &[u8], pack: &[u8]) {
        let pack_dir = objects_dir.join("pack");
        fs::create_dir_all(&pack_dir).unwrap();
        fs::write(pack_dir.join(format!("{stem}.idx")), idx).unwrap();
        fs::write(pack_dir.join(format!("{stem}.pack")), pack).unwrap();
    }

    fn compress(raw: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }

    // Genuine git 2.56.1 loose object bytes for `hello\n` blob, tree, commit, tag.
    const SHA1_BLOB_ZLIB: &[u8] =
        b"\x78\x01\x4b\xca\xc9\x4f\x52\x30\x63\xc8\x48\xcd\xc9\xc9\xe7\x02\x00\x1d\xc5\x04\x14";
    const SHA1_TREE_ZLIB: &[u8] = b"\x78\x01\x2b\x29\x4a\x4d\x55\x30\x36\x67\x30\x34\x30\x30\x33\x31\x51\xc8\x48\xcd\xc9\xc9\xd7\x2b\xa9\x28\x61\x38\xc7\x68\xa6\xca\xcc\xbd\xe2\xf6\x4a\xb6\xef\x61\xd3\xea\xe7\xcd\x59\x3c\xc5\xcd\x0b\x00\x3e\x89\x0f\xf9";
    const SHA1_COMMIT_ZLIB: &[u8] = b"\x78\x01\x4b\xce\xcf\xcd\xcd\x2c\x51\x30\x34\xb3\x60\x28\x29\x4a\x4d\x55\x48\x4c\x4c\xb4\x34\x4b\x4e\x4d\x31\x4a\xb1\x4c\x34\x4c\xb6\x48\x35\x37\x4a\x36\x35\x4b\x32\x32\x35\x4e\x34\x48\x35\x4a\x4b\x35\xb7\x30\xb6\x34\x4e\x4b\x4d\x32\xe7\x4a\x2c\x2d\xc9\xc8\x2f\x52\x70\x54\x08\x55\x08\x01\x31\x6c\x20\x02\x0e\xa9\x15\x89\xb9\x05\x39\xa9\x7a\xc9\xf9\xb9\x76\x0a\x86\xe6\x06\x50\xa0\xa0\x0d\x62\x70\x01\x45\x81\xd6\x95\xa4\x16\x29\x38\x2b\xf8\x2b\xf8\x42\x98\x36\x70\x51\x02\xba\xb9\x32\xf3\x32\x4b\xb8\x00\x68\x3f\x36\x0a";
    const SHA1_TAG_ZLIB: &[u8] = b"\x78\x01\x2d\x8c\xc1\x0a\xc2\x30\x10\x44\x3d\xe7\x2b\xf6\x2e\xc8\x6e\xb2\x62\x05\x11\xa1\x67\xf1\x1b\x92\xcd\xa6\x54\x0c\x2d\xb2\x14\xfb\xf7\xa6\xe8\x5c\xe6\x31\xcc\x8c\xc5\x01\x28\xf0\x6e\x4a\x4f\x15\x03\xe4\xa0\x1e\x3d\x91\xf8\x72\xce\x5c\x58\x30\xa6\x22\x19\x63\xe6\x8e\x90\x8e\x29\x77\x81\xbc\x77\xb6\xce\x0a\x32\xd5\x3a\x9a\xb3\xf6\xb1\xd0\x66\x83\xbe\xa1\x87\x07\xdc\x47\xb3\x86\x97\x5f\xa1\xe1\x4d\x3f\xb1\xce\x2f\x3d\xb4\xe4\x0a\x74\xc2\xbf\x60\xbf\x81\x73\x0b\x41\x9b\xbb\x2f\xe2\x6f\x29\xfd";

    const SHA256_TREE_ZLIB: &[u8] = b"\x78\x01\x01\x39\x00\xc6\xff\x74\x72\x65\x65\x20\x34\x39\x00\x31\x30\x30\x36\x34\x34\x20\x68\x65\x6c\x6c\x6f\x2e\x74\x78\x74\x00\x2c\xf8\xd8\x3d\x9e\xe2\x95\x43\xb3\x4a\x87\x72\x74\x21\xfd\xec\xb7\xe3\xf3\xa1\x83\xd3\x37\x63\x90\x25\xde\x57\x6d\xb9\xeb\xb4\x72\x95\x1a\x01";

    #[test]
    fn reads_genuine_git_loose_objects_in_both_formats() {
        let dir = tempfile::tempdir().unwrap();
        let sha1_odb = Odb::open(dir.path().join("sha1"), ObjectFormat::Sha1);
        assert_eq!(sha1_odb.objects_dir(), dir.path().join("sha1"));
        assert_eq!(sha1_odb.format(), ObjectFormat::Sha1);
        assert_eq!(sha1_odb.max_object_bytes(), DEFAULT_OBJECT_MAX_BYTES);

        let sha1_cases: &[(&str, ObjectType, &[u8])] = &[
            (
                "ce013625030ba8dba906f756967f9e9ca394464a",
                ObjectType::Blob,
                SHA1_BLOB_ZLIB,
            ),
            (
                "aaa96ced2d9a1c8e72c56b253a0e2fe78393feb7",
                ObjectType::Tree,
                SHA1_TREE_ZLIB,
            ),
            (
                "043e20211c2f9d4f4c0abfcd0ad481015bd83122",
                ObjectType::Commit,
                SHA1_COMMIT_ZLIB,
            ),
            (
                "e80a9424f497fa07a4fcb46300413f59b1b01575",
                ObjectType::Tag,
                SHA1_TAG_ZLIB,
            ),
        ];

        for (hex, expected_kind, zlib_bytes) in sha1_cases {
            let oid = ObjectId::from_hex(ObjectFormat::Sha1, hex.as_bytes()).unwrap();
            write_loose_bytes(&sha1_odb, &oid, zlib_bytes);
            let header = sha1_odb.read_header(&oid).unwrap();
            assert!(sha1_odb.exists(&oid).unwrap());
            assert_eq!(header.kind, *expected_kind);
            let obj = sha1_odb.read_object(&oid).unwrap();
            assert_eq!(obj.kind, *expected_kind);
            assert_eq!(obj.data.len() as u64, header.size);
        }

        let sha256_odb = Odb::open(dir.path().join("sha256"), ObjectFormat::Sha256);
        let sha256_blob_oid = ObjectId::from_hex(
            ObjectFormat::Sha256,
            b"2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4",
        )
        .unwrap();
        write_loose_bytes(&sha256_odb, &sha256_blob_oid, SHA1_BLOB_ZLIB);
        assert_eq!(
            sha256_odb.read_object(&sha256_blob_oid).unwrap(),
            RawObject {
                kind: ObjectType::Blob,
                data: b"hello\n".to_vec(),
            }
        );

        let sha256_tree_oid = ObjectId::from_hex(
            ObjectFormat::Sha256,
            b"c7187e8fdb691b3a692e5f3f0bbcb6359e5046285225f18f9773d4fe54268c55",
        )
        .unwrap();
        write_loose_bytes(&sha256_odb, &sha256_tree_oid, SHA256_TREE_ZLIB);
        assert_eq!(
            sha256_odb.read_header(&sha256_tree_oid).unwrap(),
            ObjectHeader {
                kind: ObjectType::Tree,
                size: 49,
            }
        );
        let tree_obj = sha256_odb.read_object(&sha256_tree_oid).unwrap();
        assert_eq!(tree_obj.kind, ObjectType::Tree);
        assert_eq!(tree_obj.data.len(), 49);
    }

    #[test]
    fn reads_packed_objects_across_v1_v2_ofs_and_ref_deltas_in_both_formats() {
        let cases: &[(&str, ObjectFormat, &[u8], &[u8])] = &[
            ("sha1-v1", ObjectFormat::Sha1, SHA1_V1_IDX, SHA1_V1_PACK),
            ("sha1-v2", ObjectFormat::Sha1, SHA1_V2_IDX, SHA1_V2_PACK),
            (
                "sha256-ofs",
                ObjectFormat::Sha256,
                SHA256_OFS_IDX,
                SHA256_OFS_PACK,
            ),
            (
                "sha256-ref",
                ObjectFormat::Sha256,
                SHA256_REF_IDX,
                SHA256_REF_PACK,
            ),
        ];

        for (label, format, idx_bytes, pack_bytes) in cases {
            let dir = tempfile::tempdir().unwrap();
            write_pack_pair(dir.path(), label, idx_bytes, pack_bytes);
            // An orphaned .idx without a matching .pack is skipped.
            fs::write(dir.path().join("pack/orphan.idx"), b"not parsed").unwrap();

            let odb = Odb::open(dir.path(), *format);
            let idx = PackIndex::parse(*format, idx_bytes).unwrap();
            for entry in idx.entries() {
                assert!(odb.exists(&entry.oid).unwrap());
                let hdr = odb.read_header(&entry.oid).unwrap();
                let obj = odb.read_object(&entry.oid).unwrap();
                assert_eq!(obj.kind, hdr.kind);
                assert_eq!(obj.data.len() as u64, hdr.size);
                assert_eq!(
                    hash_object(*format, obj.kind, &obj.data).unwrap(),
                    entry.oid
                );
            }
        }
    }

    #[test]
    fn resolves_ref_delta_against_loose_base_and_reports_corrupt_packed_hash() {
        let dir = tempfile::tempdir().unwrap();
        let base_data = b"hello\n";
        let base_oid = hash_object(ObjectFormat::Sha1, ObjectType::Blob, base_data).unwrap();
        let target_data = b"hello\nworld\n";
        let target_oid = hash_object(ObjectFormat::Sha1, ObjectType::Blob, target_data).unwrap();

        // Write base as loose only.
        let odb = Odb::open(dir.path(), ObjectFormat::Sha1);
        write_loose_bytes(&odb, &base_oid, SHA1_BLOB_ZLIB);

        // Build a thin pack containing only a REF_DELTA referencing `base_oid`.
        // delta: base_size=6, result_size=12, copy 6 from off 0 (0x90, 6), insert "world\n" (6, ...).
        let mut delta = vec![6u8, 12, 0x90, 6, 6];
        delta.extend_from_slice(b"world\n");
        let delta_z = compress(&delta);

        let mut pack_body = Vec::new();
        // Type 7 (REF_DELTA), size = delta.len() (11 fits in 4 bits: (7 << 4) | 11).
        pack_body.push((7u8 << 4) | (delta.len() as u8));
        pack_body.extend_from_slice(base_oid.as_bytes());
        pack_body.extend_from_slice(&delta_z);

        let mut pack = Vec::new();
        pack.extend_from_slice(b"PACK");
        pack.extend_from_slice(&2u32.to_be_bytes());
        pack.extend_from_slice(&1u32.to_be_bytes());
        pack.extend_from_slice(&pack_body);
        let mut ph = Hasher::new(ObjectFormat::Sha1);
        ph.update(&pack);
        let pack_csum = ph.finalize().unwrap();
        pack.extend_from_slice(pack_csum.as_bytes());

        // Build matching v2 index with `target_oid` and also a corrupt OID entry.
        let wrong_oid = ObjectId::sha1([0xee; 20]);
        let mut sorted = [target_oid, wrong_oid];
        sorted.sort();
        let build_idx = |entries: &[(ObjectId, u64)]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(b"\xfftOc");
            out.extend_from_slice(&2u32.to_be_bytes());
            let mut fanout = [0u32; 256];
            for (oid, _) in entries {
                for slot in &mut fanout[usize::from(oid.as_bytes()[0])..] {
                    *slot += 1;
                }
            }
            for c in fanout {
                out.extend_from_slice(&c.to_be_bytes());
            }
            for (oid, _) in entries {
                out.extend_from_slice(oid.as_bytes());
            }
            for _ in entries {
                out.extend_from_slice(&0u32.to_be_bytes());
            }
            for (_, off) in entries {
                out.extend_from_slice(&(*off as u32).to_be_bytes());
            }
            out.extend_from_slice(pack_csum.as_bytes());
            let mut ih = Hasher::new(ObjectFormat::Sha1);
            ih.update(&out);
            let icsum = ih.finalize().unwrap();
            out.extend_from_slice(icsum.as_bytes());
            out
        };

        let idx = build_idx(&[(sorted[0], 12), (sorted[1], 12)]);
        write_pack_pair(dir.path(), "thin", &idx, &pack);

        assert!(odb.exists(&target_oid).unwrap());
        assert_eq!(
            odb.read_header(&target_oid).unwrap(),
            ObjectHeader {
                kind: ObjectType::Blob,
                size: 12,
            }
        );
        assert_eq!(
            odb.read_object(&target_oid).unwrap(),
            RawObject {
                kind: ObjectType::Blob,
                data: target_data.to_vec(),
            }
        );

        // Reading the corrupt index entry pointing to valid delta payload returns HashMismatch.
        assert!(matches!(
            odb.read_object(&wrong_oid),
            Err(OdbError::HashMismatch { expected, actual })
                if expected == wrong_oid && actual == target_oid
        ));

        // Cross-pack REF_DELTA: base only in pack-a, REF_DELTA in pack-b.
        let cross_dir = tempfile::tempdir().unwrap();
        let base_z = compress(base_data);
        let mut base_pack = Vec::new();
        base_pack.extend_from_slice(b"PACK");
        base_pack.extend_from_slice(&2u32.to_be_bytes());
        base_pack.extend_from_slice(&1u32.to_be_bytes());
        base_pack.push((3u8 << 4) | (base_data.len() as u8));
        base_pack.extend_from_slice(&base_z);
        let mut bph = Hasher::new(ObjectFormat::Sha1);
        bph.update(&base_pack);
        let base_pack_csum = bph.finalize().unwrap();
        base_pack.extend_from_slice(base_pack_csum.as_bytes());
        let mut base_idx = Vec::new();
        base_idx.extend_from_slice(b"\xfftOc");
        base_idx.extend_from_slice(&2u32.to_be_bytes());
        let mut fanout = [0u32; 256];
        for slot in &mut fanout[usize::from(base_oid.as_bytes()[0])..] {
            *slot = 1;
        }
        for c in fanout {
            base_idx.extend_from_slice(&c.to_be_bytes());
        }
        base_idx.extend_from_slice(base_oid.as_bytes());
        base_idx.extend_from_slice(&0u32.to_be_bytes());
        base_idx.extend_from_slice(&12u32.to_be_bytes());
        base_idx.extend_from_slice(base_pack_csum.as_bytes());
        let mut bih = Hasher::new(ObjectFormat::Sha1);
        bih.update(&base_idx);
        base_idx.extend_from_slice(bih.finalize().unwrap().as_bytes());

        write_pack_pair(cross_dir.path(), "pack-a", &base_idx, &base_pack);
        let delta_only_idx = build_idx(&[(target_oid, 12)]);
        write_pack_pair(cross_dir.path(), "pack-b", &delta_only_idx, &pack);

        let cross_odb = Odb::open(cross_dir.path(), ObjectFormat::Sha1);
        assert_eq!(
            cross_odb.read_header(&target_oid).unwrap(),
            ObjectHeader {
                kind: ObjectType::Blob,
                size: 12,
            }
        );
        assert_eq!(
            cross_odb.read_object(&target_oid).unwrap(),
            RawObject {
                kind: ObjectType::Blob,
                data: target_data.to_vec(),
            }
        );

        // Mismatched .idx and .pack pair must fail with PackChecksumMismatch.
        let mismatch_dir = tempfile::tempdir().unwrap();
        write_pack_pair(mismatch_dir.path(), "mismatch", SHA1_V1_IDX, SHA1_V2_PACK);
        let mismatch_odb = Odb::open(mismatch_dir.path(), ObjectFormat::Sha1);
        let first_oid = PackIndex::parse(ObjectFormat::Sha1, SHA1_V1_IDX)
            .unwrap()
            .entries()
            .next()
            .unwrap()
            .oid;
        assert!(matches!(
            mismatch_odb.read_header(&first_oid),
            Err(OdbError::PackChecksumMismatch { .. })
        ));
        assert!(matches!(
            mismatch_odb.read_object(&first_oid),
            Err(OdbError::PackChecksumMismatch { .. })
        ));
    }

    #[test]
    fn missing_format_mismatch_hash_mismatch_and_size_limit_errors() {
        let dir = tempfile::tempdir().unwrap();
        let odb = Odb::open(dir.path(), ObjectFormat::Sha1);

        let sha1_oid = ObjectId::from_hex(
            ObjectFormat::Sha1,
            b"ce013625030ba8dba906f756967f9e9ca394464a",
        )
        .unwrap();
        assert!(!odb.exists(&sha1_oid).unwrap());
        assert!(matches!(
            odb.read_header(&sha1_oid),
            Err(OdbError::NotFound(id)) if id == sha1_oid
        ));
        assert!(matches!(
            odb.read_object(&sha1_oid),
            Err(OdbError::NotFound(id)) if id == sha1_oid
        ));

        let sha256_oid = ObjectId::from_hex(
            ObjectFormat::Sha256,
            b"2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4",
        )
        .unwrap();
        assert!(matches!(
            odb.exists(&sha256_oid),
            Err(OdbError::FormatMismatch {
                expected: ObjectFormat::Sha1,
                actual: ObjectFormat::Sha256,
            })
        ));
        assert!(matches!(
            odb.read_header(&sha256_oid),
            Err(OdbError::FormatMismatch {
                expected: ObjectFormat::Sha1,
                actual: ObjectFormat::Sha256,
            })
        ));
        assert!(matches!(
            odb.read_object(&sha256_oid),
            Err(OdbError::FormatMismatch {
                expected: ObjectFormat::Sha1,
                actual: ObjectFormat::Sha256,
            })
        ));

        // Write `hello\n` under a wrong OID path -> HashMismatch on read_object.
        let wrong_oid = ObjectId::from_hex(
            ObjectFormat::Sha1,
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .unwrap();
        write_loose_bytes(&odb, &wrong_oid, &compress(b"blob 6\0hello\n"));
        assert!(matches!(
            odb.read_object(&wrong_oid),
            Err(OdbError::HashMismatch { expected, actual })
                if expected == wrong_oid && actual == sha1_oid
        ));

        // Respect configured max_object_bytes.
        write_loose_bytes(&odb, &sha1_oid, SHA1_BLOB_ZLIB);
        let limited = Odb::open(dir.path(), ObjectFormat::Sha1).with_max_object_bytes(5);
        assert!(matches!(
            limited.read_object(&sha1_oid),
            Err(OdbError::TooLarge { size: 6, max: 5 })
        ));
        // read_header still succeeds on objects larger than max_object_bytes.
        assert_eq!(
            limited.read_header(&sha1_oid).unwrap(),
            ObjectHeader {
                kind: ObjectType::Blob,
                size: 6,
            }
        );

        // Well-known empty tree OID is readable in both formats even without
        // an on-disk loose file.
        assert!(odb.exists(&EMPTY_TREE_SHA1).unwrap());
        assert_eq!(
            odb.read_header(&EMPTY_TREE_SHA1).unwrap(),
            ObjectHeader {
                kind: ObjectType::Tree,
                size: 0,
            }
        );
        assert_eq!(
            odb.read_object(&EMPTY_TREE_SHA1).unwrap(),
            RawObject {
                kind: ObjectType::Tree,
                data: Vec::new(),
            }
        );
        let sha256_odb = Odb::open(dir.path(), ObjectFormat::Sha256);
        assert!(sha256_odb.exists(&EMPTY_TREE_SHA256).unwrap());
        assert_eq!(
            sha256_odb.read_object(&EMPTY_TREE_SHA256).unwrap(),
            RawObject {
                kind: ObjectType::Tree,
                data: Vec::new(),
            }
        );
        assert!(matches!(
            odb.read_object(&EMPTY_TREE_SHA256),
            Err(OdbError::FormatMismatch { .. })
        ));
    }

    #[test]
    fn resolves_prefixes_across_loose_and_packed_with_dedup_and_ambiguity() {
        for (format, idx_bytes, pack_bytes, empty_tree) in [
            (
                ObjectFormat::Sha1,
                SHA1_V2_IDX,
                SHA1_V2_PACK,
                EMPTY_TREE_SHA1,
            ),
            (
                ObjectFormat::Sha256,
                SHA256_OFS_IDX,
                SHA256_OFS_PACK,
                EMPTY_TREE_SHA256,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let odb = Odb::open(dir.path(), format);
            write_pack_pair(dir.path(), "test", idx_bytes, pack_bytes);

            let pack_idx = PackIndex::parse(format, idx_bytes).unwrap();
            let packed_oids: Vec<ObjectId> = pack_idx.entries().map(|e| e.oid).collect();
            let first = packed_oids[0];
            let first_hex = first.to_string();

            // Duplicate `first` as a loose object -> must still be Unique!
            write_loose_bytes(&odb, &first, b"placeholder");
            // Also place non-hex / .lock / subdir noise in the same fanout dir.
            let fanout_dir = dir.path().join(&first_hex[..2]);
            fs::write(fanout_dir.join("not-a-hash"), b"noise").unwrap();
            fs::write(
                fanout_dir.join(format!("{}.lock", &first_hex[2..])),
                b"lock",
            )
            .unwrap();
            fs::create_dir_all(fanout_dir.join("f".repeat(format.hex_len() - 2))).unwrap();

            // Full prefix matches uniquely (including empty tree without disk entry).
            let full_short = ShortId::from_hex(format, first_hex.as_bytes()).unwrap();
            assert_eq!(
                odb.resolve_prefix(&full_short).unwrap(),
                PrefixMatch::Unique(first)
            );
            let empty_full = ShortId::from_hex(format, empty_tree.to_string().as_bytes()).unwrap();
            assert_eq!(
                odb.resolve_prefix(&empty_full).unwrap(),
                PrefixMatch::Unique(empty_tree)
            );
            let empty_short =
                ShortId::from_hex(format, &empty_tree.to_string().as_bytes()[..6]).unwrap();
            assert_eq!(odb.resolve_prefix(&empty_short).unwrap(), PrefixMatch::None);

            // Unique short prefix (length 7) resolves `first` despite loose+packed dup.
            let short_7 = ShortId::from_hex(format, &first_hex.as_bytes()[..7]).unwrap();
            assert_eq!(
                odb.resolve_prefix(&short_7).unwrap(),
                PrefixMatch::Unique(first)
            );

            // Create two loose objects sharing a 5-char prefix "ab123" to test ambiguity.
            let rest = format.hex_len() - 6;
            let stray_upper = format!("ab123C{}", "0".repeat(rest));
            let stray_dir = dir.path().join("ab");
            fs::create_dir_all(&stray_dir).unwrap();
            fs::write(stray_dir.join(&stray_upper[2..]), b"upper").unwrap();
            let oid_a =
                ObjectId::from_hex(format, format!("ab123a{}", "0".repeat(rest)).as_bytes())
                    .unwrap();
            let oid_b =
                ObjectId::from_hex(format, format!("ab123b{}", "0".repeat(rest)).as_bytes())
                    .unwrap();
            write_loose_bytes(&odb, &oid_a, b"a");
            write_loose_bytes(&odb, &oid_b, b"b");

            let ambig = ShortId::from_hex(format, b"ab123").unwrap();
            assert_eq!(
                odb.resolve_prefix(&ambig).unwrap(),
                PrefixMatch::Ambiguous(vec![oid_a, oid_b])
            );
            let unique_a = ShortId::from_hex(format, b"ab123a").unwrap();
            assert_eq!(
                odb.resolve_prefix(&unique_a).unwrap(),
                PrefixMatch::Unique(oid_a)
            );

            // Shortest unique prefix length distinguishes oid_a and oid_b at 6,
            // while non-colliding `first` stays at min_len (e.g. 4 or 7).
            assert_eq!(
                odb.shortest_unique_prefix_len(&oid_a, MIN_SHORT_ID_LEN)
                    .unwrap(),
                6
            );
            assert_eq!(odb.shortest_unique_prefix_len(&oid_a, 8).unwrap(), 8);
            assert!(
                odb.shortest_unique_prefix_len(&first, MIN_SHORT_ID_LEN)
                    .unwrap()
                    >= MIN_SHORT_ID_LEN
            );

            // Format mismatch is rejected.
            let other_fmt = match format {
                ObjectFormat::Sha1 => ObjectFormat::Sha256,
                ObjectFormat::Sha256 => ObjectFormat::Sha1,
            };
            let other_short = ShortId::from_hex(other_fmt, b"ab123").unwrap();
            assert!(matches!(
                odb.resolve_prefix(&other_short),
                Err(OdbError::FormatMismatch { .. })
            ));
            assert!(matches!(
                odb.shortest_unique_prefix_len(&other_fmt.null_id(), 4),
                Err(OdbError::FormatMismatch { .. })
            ));
        }
    }
}
