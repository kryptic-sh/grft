//! Git commit-graph (`info/commit-graph` and
//! `info/commit-graphs/commit-graph-chain`) parser and lookup.

use std::fs::File;
use std::io::{
    self,
    Read,
};
use std::path::Path;
use std::sync::Arc;

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use crate::OdbError;
use crate::chunk::{
    FANOUT_BYTES,
    FANOUT_ENTRIES,
    compute_trailing_checksum,
    find_chunk,
    lookup_oid_index,
    parse_chunk_toc,
    parse_fanout,
    read_be_u32,
    validate_sorted_oids,
};

const CGPH_MAGIC: &[u8; 4] = b"CGPH";
const CGPH_HEADER_LEN: usize = 8;
const GRAPH_PARENT_NONE: u32 = 0x7000_0000;
const GRAPH_EDGE_FLAG: u32 = 0x8000_0000;
const CHAIN_MAX_BYTES: usize = 1024 * 1024;
const MAX_CHAIN_LAYERS: usize = 256;

/// Commit metadata stored in a [`CommitGraph`] entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitGraphEntry {
    /// The commit object ID.
    pub oid: ObjectId,
    /// The root tree object ID of this commit.
    pub tree_oid: ObjectId,
    /// The commit's parent object IDs in commit-header order.
    pub parents: Vec<ObjectId>,
    /// The committer timestamp in seconds since Unix epoch.
    pub commit_time: i64,
    /// The topological level (generation number v1) of the commit.
    pub generation: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CommitGraphLayer {
    format: ObjectFormat,
    base_offset: usize,
    local_count: usize,
    fanout: [u32; FANOUT_ENTRIES],
    oids_offset: usize,
    cdat_offset: usize,
    edge_offset: Option<(usize, usize)>,
    base_hashes: Vec<ObjectId>,
    checksum: ObjectId,
    data: Arc<[u8]>,
}

/// A validated single git commit-graph or split commit-graph chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitGraph {
    format: ObjectFormat,
    layers: Vec<CommitGraphLayer>,
    total_commits: usize,
    has_unresolved_bases: bool,
}

impl CommitGraph {
    /// Parses and validates a single commit-graph file from an in-memory byte
    /// slice.
    ///
    /// Note that a split commit-graph layer (`base_graphs_count > 0`) is
    /// validated structurally, while [`Self::lookup`] requires loading the
    /// complete chain via [`Self::open_from_objects_dir`].
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if the header, chunk table, fanout/OID tables,
    /// commit data, extra edge list, base graph list, or trailing checksum are
    /// invalid.
    pub fn parse(format: ObjectFormat, data: &[u8]) -> Result<Self, OdbError> {
        let layer = parse_layer(format, Arc::from(data))?;
        let has_unresolved_bases = !layer.base_hashes.is_empty();
        let total_commits = layer.local_count;
        Ok(Self {
            format,
            layers: vec![layer],
            total_commits,
            has_unresolved_bases,
        })
    }

    /// Loads a commit-graph from `<objects_dir>/info/commit-graph` or a split
    /// commit-graph chain from
    /// `<objects_dir>/info/commit-graphs/commit-graph-chain`.
    ///
    /// Returns `Ok(None)` if neither file exists.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError`] if reading fails or any commit-graph file or chain
    /// link is invalid.
    pub fn open_from_objects_dir(
        objects_dir: &Path,
        format: ObjectFormat,
    ) -> Result<Option<Self>, OdbError> {
        let single_path = objects_dir.join("info").join("commit-graph");
        match std::fs::read(&single_path) {
            Ok(bytes) => {
                let layer = parse_layer(format, Arc::from(bytes))?;
                if !layer.base_hashes.is_empty() {
                    return Err(OdbError::InvalidCommitGraph(
                        "single commit-graph file cannot reference base graphs",
                    ));
                }
                let total_commits = layer.local_count;
                return Ok(Some(Self {
                    format,
                    layers: vec![layer],
                    total_commits,
                    has_unresolved_bases: false,
                }));
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(err) => return Err(OdbError::Io(err)),
        }

        open_chain_from_objects_dir(objects_dir, format)
    }

    /// The hash format used by this commit-graph.
    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    /// The total number of commits across all loaded layers.
    pub const fn len(&self) -> usize {
        self.total_commits
    }

    /// Whether this commit-graph contains zero commits.
    pub const fn is_empty(&self) -> bool {
        self.total_commits == 0
    }

    /// The number of layers in this commit-graph (`1` for a single file).
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// The trailing checksum of the topmost layer.
    pub fn checksum(&self) -> ObjectId {
        self.layers
            .last()
            .expect("CommitGraph always has at least one layer")
            .checksum
    }

    /// Looks up commit metadata for `oid` across all loaded layers.
    ///
    /// Returns `None` if `oid` is absent, uses a different [`ObjectFormat`], or
    /// this instance was parsed from an isolated split layer lacking its base
    /// layers.
    pub fn lookup(&self, oid: &ObjectId) -> Option<CommitGraphEntry> {
        if oid.format() != self.format || self.has_unresolved_bases {
            return None;
        }
        for layer in self.layers.iter().rev() {
            if let Some(local_idx) = lookup_oid_index(
                &layer.data,
                layer.oids_offset,
                self.format.raw_len(),
                &layer.fanout,
                oid.as_bytes(),
            ) {
                return Some(self.decode_entry(layer, local_idx, *oid));
            }
        }
        None
    }

    /// Iterates over all commit object IDs across all layers.
    pub fn commit_oids(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let hash_len = self.format.raw_len();
        self.layers.iter().flat_map(move |layer| {
            (0..layer.local_count).map(move |idx| {
                let off = layer.oids_offset + idx * hash_len;
                ObjectId::from_bytes(self.format, &layer.data[off..off + hash_len])
                    .expect("commit-graph OID length validated during parse")
            })
        })
    }

    fn decode_entry(
        &self,
        layer: &CommitGraphLayer,
        local_idx: usize,
        oid: ObjectId,
    ) -> CommitGraphEntry {
        let hash_len = self.format.raw_len();
        let row_len = hash_len + 16;
        let row_off = layer.cdat_offset + local_idx * row_len;

        let tree_oid = ObjectId::from_bytes(self.format, &layer.data[row_off..row_off + hash_len])
            .expect("commit-graph tree OID length validated during parse");
        let p1 = read_be_u32(&layer.data, row_off + hash_len);
        let p2 = read_be_u32(&layer.data, row_off + hash_len + 4);
        let w0 = read_be_u32(&layer.data, row_off + hash_len + 8);
        let w1 = read_be_u32(&layer.data, row_off + hash_len + 12);

        let generation = w0 >> 2;
        let commit_time = ((u64::from(w0 & 0x03) << 32) | u64::from(w1)) as i64;

        let mut parents = Vec::new();
        if p1 != GRAPH_PARENT_NONE {
            parents.push(
                self.oid_at_global_pos(p1)
                    .expect("parent1 position validated during parse"),
            );
            if p2 != GRAPH_PARENT_NONE {
                if p2 & GRAPH_EDGE_FLAG != 0 {
                    let (edge_off, edge_count) = layer
                        .edge_offset
                        .expect("EDGE chunk presence validated during parse");
                    let start = (p2 & 0x7fff_ffff) as usize;
                    for edge_idx in start..edge_count {
                        let raw = read_be_u32(&layer.data, edge_off + edge_idx * 4);
                        let pos = raw & 0x7fff_ffff;
                        parents.push(
                            self.oid_at_global_pos(pos)
                                .expect("EDGE parent position validated during parse"),
                        );
                        if raw & GRAPH_EDGE_FLAG != 0 {
                            break;
                        }
                    }
                } else {
                    parents.push(
                        self.oid_at_global_pos(p2)
                            .expect("parent2 position validated during parse"),
                    );
                }
            }
        }

        CommitGraphEntry {
            oid,
            tree_oid,
            parents,
            commit_time,
            generation,
        }
    }

    fn oid_at_global_pos(&self, global_pos: u32) -> Option<ObjectId> {
        let pos = usize::try_from(global_pos).ok()?;
        let layer_idx = self
            .layers
            .partition_point(|layer| layer.base_offset <= pos)
            .checked_sub(1)?;
        let layer = &self.layers[layer_idx];
        let local_idx = pos.checked_sub(layer.base_offset)?;
        if local_idx >= layer.local_count {
            return None;
        }
        let hash_len = self.format.raw_len();
        let off = layer.oids_offset + local_idx * hash_len;
        ObjectId::from_bytes(self.format, &layer.data[off..off + hash_len]).ok()
    }
}

fn open_chain_from_objects_dir(
    objects_dir: &Path,
    format: ObjectFormat,
) -> Result<Option<CommitGraph>, OdbError> {
    let graphs_dir = objects_dir.join("info").join("commit-graphs");
    let chain_path = graphs_dir.join("commit-graph-chain");
    let file = match File::open(&chain_path) {
        Ok(file) => file,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(OdbError::Io(err)),
    };

    let mut chain_bytes = Vec::new();
    file.take(CHAIN_MAX_BYTES as u64 + 1)
        .read_to_end(&mut chain_bytes)?;
    if chain_bytes.len() > CHAIN_MAX_BYTES {
        return Err(OdbError::InvalidCommitGraph(
            "commit-graph-chain exceeds maximum file size",
        ));
    }

    let mut layer_hashes = Vec::new();
    for raw_line in chain_bytes.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        let id = ObjectId::from_hex(format, line)
            .map_err(|_| OdbError::InvalidCommitGraph("invalid hash in commit-graph-chain"))?;
        layer_hashes.push(id);
        if layer_hashes.len() > MAX_CHAIN_LAYERS {
            return Err(OdbError::InvalidCommitGraph(
                "commit-graph-chain exceeds maximum layer count",
            ));
        }
    }

    if layer_hashes.is_empty() {
        return Ok(None);
    }

    let mut layers = Vec::with_capacity(layer_hashes.len());
    let mut total_commits = 0usize;

    for (idx, &expected_hash) in layer_hashes.iter().enumerate() {
        let graph_path = graphs_dir.join(format!("graph-{expected_hash}.graph"));
        let bytes = std::fs::read(&graph_path)?;
        let mut layer = parse_layer(format, Arc::from(bytes))?;
        if layer.checksum != expected_hash {
            return Err(OdbError::CommitGraphChecksumMismatch {
                expected: expected_hash,
                actual: layer.checksum,
            });
        }
        if layer.base_hashes.as_slice() != &layer_hashes[..idx] {
            return Err(OdbError::InvalidCommitGraph(
                "commit-graph layer BASE chunk does not match chain",
            ));
        }
        layer.base_offset = total_commits;
        total_commits = total_commits
            .checked_add(layer.local_count)
            .ok_or(OdbError::InvalidCommitGraph("commit count overflow"))?;
        if total_commits > GRAPH_PARENT_NONE as usize {
            return Err(OdbError::InvalidCommitGraph(
                "total commits in chain exceeds commit-graph capacity",
            ));
        }
        validate_parent_bounds(&layer, total_commits as u32)?;
        layers.push(layer);
    }

    Ok(Some(CommitGraph {
        format,
        layers,
        total_commits,
        has_unresolved_bases: false,
    }))
}

fn parse_layer(format: ObjectFormat, data: Arc<[u8]>) -> Result<CommitGraphLayer, OdbError> {
    let hash_len = format.raw_len();
    let min_len = CGPH_HEADER_LEN + 12 + hash_len;
    if data.len() < min_len {
        return Err(OdbError::InvalidCommitGraph(
            "truncated commit-graph header",
        ));
    }
    if &data[..4] != CGPH_MAGIC {
        return Err(OdbError::InvalidCommitGraph("invalid CGPH signature"));
    }
    let version = data[4];
    if version != 1 {
        return Err(OdbError::UnsupportedCommitGraphVersion(version));
    }
    let hash_version = data[5];
    let expected_hash_version = match format {
        ObjectFormat::Sha1 => 1,
        ObjectFormat::Sha256 => 2,
    };
    if hash_version != expected_hash_version {
        return Err(OdbError::CommitGraphHashMismatch(hash_version));
    }

    let chunk_count = usize::from(data[6]);
    let base_graphs_count = usize::from(data[7]);

    let (body_end, expected, actual) = compute_trailing_checksum(format, &data)?;
    if actual != expected {
        return Err(OdbError::CommitGraphChecksumMismatch { expected, actual });
    }

    let chunks = parse_chunk_toc(&data, CGPH_HEADER_LEN, chunk_count, body_end)
        .map_err(OdbError::InvalidCommitGraph)?;

    let oidf = find_chunk(&chunks, b"OIDF")
        .ok_or(OdbError::InvalidCommitGraph("missing required OIDF chunk"))?;
    let oidl = find_chunk(&chunks, b"OIDL")
        .ok_or(OdbError::InvalidCommitGraph("missing required OIDL chunk"))?;
    let cdat = find_chunk(&chunks, b"CDAT")
        .ok_or(OdbError::InvalidCommitGraph("missing required CDAT chunk"))?;
    let edge = find_chunk(&chunks, b"EDGE");
    let base = find_chunk(&chunks, b"BASE");

    if oidf.end - oidf.start != FANOUT_BYTES {
        return Err(OdbError::InvalidCommitGraph("invalid OIDF chunk size"));
    }
    let fanout = parse_fanout(&data, oidf.start).map_err(OdbError::InvalidCommitGraph)?;
    let count_u32 = fanout[FANOUT_ENTRIES - 1];
    if count_u32 > GRAPH_PARENT_NONE {
        return Err(OdbError::InvalidCommitGraph(
            "commit count exceeds commit-graph capacity",
        ));
    }
    let local_count = usize::try_from(count_u32)
        .map_err(|_| OdbError::InvalidCommitGraph("commit count exceeds addressable memory"))?;

    let expected_oidl_len = local_count
        .checked_mul(hash_len)
        .ok_or(OdbError::InvalidCommitGraph("OIDL chunk size overflow"))?;
    if oidl.end - oidl.start != expected_oidl_len {
        return Err(OdbError::InvalidCommitGraph("OIDL chunk length mismatch"));
    }
    validate_sorted_oids(&data, oidl.start, hash_len, &fanout)
        .map_err(OdbError::InvalidCommitGraph)?;

    let row_len = hash_len + 16;
    let expected_cdat_len = local_count
        .checked_mul(row_len)
        .ok_or(OdbError::InvalidCommitGraph("CDAT chunk size overflow"))?;
    if cdat.end - cdat.start != expected_cdat_len {
        return Err(OdbError::InvalidCommitGraph("CDAT chunk length mismatch"));
    }

    let edge_offset = match edge {
        Some(span) => {
            let edge_len = span.end - span.start;
            if !edge_len.is_multiple_of(4) {
                return Err(OdbError::InvalidCommitGraph(
                    "EDGE chunk length not multiple of 4",
                ));
            }
            Some((span.start, edge_len / 4))
        }
        None => None,
    };

    let base_hashes = parse_base_chunk(format, &data, base, base_graphs_count)?;

    let layer = CommitGraphLayer {
        format,
        base_offset: 0,
        local_count,
        fanout,
        oids_offset: oidl.start,
        cdat_offset: cdat.start,
        edge_offset,
        base_hashes,
        checksum: expected,
        data,
    };

    let max_pos = if base_graphs_count == 0 {
        count_u32
    } else {
        GRAPH_PARENT_NONE
    };
    validate_parent_bounds(&layer, max_pos)?;

    Ok(layer)
}

fn parse_base_chunk(
    format: ObjectFormat,
    data: &[u8],
    base: Option<crate::chunk::ChunkSpan>,
    base_graphs_count: usize,
) -> Result<Vec<ObjectId>, OdbError> {
    let hash_len = format.raw_len();
    match (base_graphs_count, base) {
        (0, None) => Ok(Vec::new()),
        (0, Some(span)) if span.end == span.start => Ok(Vec::new()),
        (0, Some(_)) => Err(OdbError::InvalidCommitGraph(
            "non-empty BASE chunk when base_graphs_count is 0",
        )),
        (1.., None) => Err(OdbError::InvalidCommitGraph(
            "missing BASE chunk for split commit-graph",
        )),
        (n, Some(span)) => {
            let expected_len = n
                .checked_mul(hash_len)
                .ok_or(OdbError::InvalidCommitGraph("BASE chunk size overflow"))?;
            if span.end - span.start != expected_len {
                return Err(OdbError::InvalidCommitGraph("BASE chunk length mismatch"));
            }
            let mut hashes = Vec::with_capacity(n);
            for idx in 0..n {
                let off = span.start + idx * hash_len;
                let oid = ObjectId::from_bytes(format, &data[off..off + hash_len])
                    .expect("BASE hash length matches format raw_len");
                hashes.push(oid);
            }
            Ok(hashes)
        }
    }
}

fn validate_parent_bounds(
    layer: &CommitGraphLayer,
    max_pos_exclusive: u32,
) -> Result<(), OdbError> {
    let bound = max_pos_exclusive.min(GRAPH_PARENT_NONE);
    if let Some((edge_off, edge_count)) = layer.edge_offset
        && edge_count > 0
    {
        for idx in 0..edge_count {
            let raw = read_be_u32(&layer.data, edge_off + idx * 4);
            let pos = raw & 0x7fff_ffff;
            if pos >= bound {
                return Err(OdbError::InvalidCommitGraph(
                    "EDGE parent index out of bounds",
                ));
            }
        }
        let last = read_be_u32(&layer.data, edge_off + (edge_count - 1) * 4);
        if last & GRAPH_EDGE_FLAG == 0 {
            return Err(OdbError::InvalidCommitGraph(
                "EDGE chunk does not terminate with last-edge flag",
            ));
        }
    }

    let hash_len = layer.format.raw_len();
    let row_len = hash_len + 16;
    for idx in 0..layer.local_count {
        let row = layer.cdat_offset + idx * row_len;
        let p1 = read_be_u32(&layer.data, row + hash_len);
        let p2 = read_be_u32(&layer.data, row + hash_len + 4);
        if p1 == GRAPH_PARENT_NONE {
            if p2 != GRAPH_PARENT_NONE {
                return Err(OdbError::InvalidCommitGraph(
                    "second parent present without first parent",
                ));
            }
            continue;
        }
        if p1 >= bound {
            return Err(OdbError::InvalidCommitGraph(
                "first parent index out of bounds",
            ));
        }
        if p2 == GRAPH_PARENT_NONE {
            continue;
        }
        if p2 & GRAPH_EDGE_FLAG != 0 {
            let Some((_, edge_count)) = layer.edge_offset else {
                return Err(OdbError::InvalidCommitGraph(
                    "octopus merge references missing EDGE chunk",
                ));
            };
            let edge_idx = (p2 & 0x7fff_ffff) as usize;
            if edge_idx >= edge_count {
                return Err(OdbError::InvalidCommitGraph(
                    "EDGE list start index out of bounds",
                ));
            }
        } else if p2 >= bound {
            return Err(OdbError::InvalidCommitGraph(
                "second parent index out of bounds",
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests;
