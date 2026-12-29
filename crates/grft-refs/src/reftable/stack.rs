//! Multi-table reftable stack reader (`tables.list`) and entry conversion.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use grft_hash::ObjectFormat;

use super::{
    MAX_TABLE_FILE_BYTES,
    Reftable,
    ReftableLogValue,
    ReftableRefRecord,
    ReftableRefValue,
};
use crate::format::is_valid_refname;
use crate::store::{
    bytes_to_os,
    read_capped,
};
use crate::{
    RefError,
    RefTarget,
    Reference,
    ReflogEntry,
    ReflogIdentity,
};

const STACK_OPEN_MAX_ATTEMPTS: usize = 3;

/// A loaded stack of reftables ordered from oldest (base) to newest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReftableStack {
    tables: Vec<Reftable>,
}

impl ReftableStack {
    /// Opens the reftable stack in `reftable_dir` (reading `tables.list`).
    ///
    /// Returns an empty stack if `tables.list` does not exist. Retries briefly
    /// if a referenced table disappears due to concurrent compaction.
    ///
    /// # Errors
    ///
    /// Returns [`RefError`] if `tables.list` or any listed reftable is
    /// malformed, exceeds [`MAX_TABLE_FILE_BYTES`], or fails I/O.
    pub fn open(reftable_dir: &Path, format: ObjectFormat) -> Result<Self, RefError> {
        let list_path = reftable_dir.join("tables.list");

        for attempt in 0..STACK_OPEN_MAX_ATTEMPTS {
            let Some(list_bytes) = read_capped(&list_path, MAX_TABLE_FILE_BYTES)? else {
                return Ok(Self::default());
            };
            let names = parse_tables_list(&list_bytes)?;
            let mut tables = Vec::with_capacity(names.len());
            let mut missing_table = false;

            for name in names {
                let table_path = reftable_dir.join(
                    bytes_to_os(&name)
                        .ok_or_else(|| RefError::InvalidPath { path: name.clone() })?,
                );
                match read_capped(&table_path, MAX_TABLE_FILE_BYTES)? {
                    Some(bytes) => tables.push(Reftable::from_bytes(format, bytes)?),
                    None => {
                        missing_table = true;
                        break;
                    }
                }
            }

            if !missing_table {
                return Ok(Self { tables });
            }
            if attempt + 1 == STACK_OPEN_MAX_ATTEMPTS {
                return Err(RefError::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    "reftable listed in tables.list disappeared during read",
                )));
            }
        }

        Ok(Self::default())
    }

    /// Constructs a stack directly from pre-parsed tables (oldest to newest).
    pub fn from_tables(tables: Vec<Reftable>) -> Self {
        Self { tables }
    }

    /// Returns the loaded tables ordered oldest to newest.
    pub fn tables(&self) -> &[Reftable] {
        &self.tables
    }

    /// Looks up a single reference across the stack from newest table to oldest.
    ///
    /// A deletion tombstone in a newer table hides older definitions (`Ok(None)`).
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if any table lookup fails.
    pub fn read_ref(&self, name: &[u8]) -> Result<Option<Reference>, RefError> {
        for table in self.tables.iter().rev() {
            if let Some(rec) = table.lookup_ref(name)? {
                return Ok(record_to_reference(rec));
            }
        }
        Ok(None)
    }

    /// Collects all live references matching `filter` across the stack,
    /// merging newest over oldest and applying deletion tombstones, sorted by
    /// reference name.
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if iterating any table fails.
    pub fn collect_refs(
        &self,
        filter: impl Fn(&[u8]) -> bool,
        out: &mut BTreeMap<Vec<u8>, Reference>,
    ) -> Result<(), RefError> {
        let mut merged: BTreeMap<Vec<u8>, Option<Reference>> = BTreeMap::new();
        for table in self.tables.iter().rev() {
            for rec in table.iter_refs()? {
                if !filter(&rec.name) || !is_valid_refname(&rec.name) {
                    continue;
                }
                merged
                    .entry(rec.name.clone())
                    .or_insert_with(|| record_to_reference(rec));
            }
        }
        for (name, maybe_ref) in merged {
            if let Some(reference) = maybe_ref {
                out.insert(name, reference);
            }
        }
        Ok(())
    }

    /// Reads and merges all reflog entries for `name` across the stack,
    /// returning them ordered oldest-first (matching `logs/<ref>`).
    ///
    /// # Errors
    ///
    /// Returns [`RefError::InvalidReftable`] if reading any log block fails or
    /// an entry has an invalid timestamp or timezone offset.
    pub fn read_reflog(&self, name: &[u8]) -> Result<Vec<ReflogEntry>, RefError> {
        let mut by_update_idx: BTreeMap<u64, ReftableLogValue> = BTreeMap::new();
        for table in self.tables.iter().rev() {
            for rec in table.read_log(name)? {
                by_update_idx.entry(rec.update_index).or_insert(rec.value);
            }
        }

        let mut entries = Vec::new();
        for (_, val) in by_update_idx {
            let ReftableLogValue::Update {
                old_oid,
                new_oid,
                name,
                email,
                time_seconds,
                tz_offset,
                message,
            } = val
            else {
                continue;
            };

            // Git writes a null-to-null log entry as a reflog existence marker;
            // readers do not expose it as a reflog entry.
            if old_oid.is_null() && new_oid.is_null() {
                continue;
            }

            let timestamp = i64::try_from(time_seconds).map_err(|_| RefError::InvalidReftable {
                reason: "log record timestamp overflows i64",
            })?;
            let tz_bytes = format_tz_offset(tz_offset)?.to_vec();
            let trimmed_msg = message.strip_suffix(b"\n").unwrap_or(&message).to_vec();

            entries.push(ReflogEntry {
                old_oid,
                new_oid,
                identity: ReflogIdentity {
                    name,
                    email,
                    timestamp,
                    tz_offset: tz_bytes,
                },
                message: trimmed_msg,
            });
        }

        Ok(entries)
    }
}

/// Parses `<dir>/reftable/tables.list`, ignoring empty lines and rejecting
/// path separators or `..` traversal components.
///
/// # Errors
///
/// Returns [`RefError::InvalidReftable`] if any entry contains `/`, `\`, NUL,
/// `.`, or `..`.
pub fn parse_tables_list(data: &[u8]) -> Result<Vec<Vec<u8>>, RefError> {
    let mut names = Vec::new();
    for raw_line in data.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        if line == b"."
            || line.windows(2).any(|w| w == b"..")
            || line.contains(&b'/')
            || line.contains(&b'\\')
            || line.contains(&0)
        {
            return Err(RefError::InvalidReftable {
                reason: "unsafe table filename in tables.list",
            });
        }
        names.push(line.to_vec());
    }
    Ok(names)
}

/// Formats a signed reftable `HHMM` timezone offset into `[+-]HHMM` bytes.
///
/// # Errors
///
/// Returns [`RefError::InvalidReftable`] if `|tz_offset| > 9999`.
pub fn format_tz_offset(tz_offset: i16) -> Result<[u8; 5], RefError> {
    let abs = tz_offset.unsigned_abs();
    if abs > 9999 {
        return Err(RefError::InvalidReftable {
            reason: "timezone offset out of 4-digit range",
        });
    }
    let sign = if tz_offset < 0 { b'-' } else { b'+' };
    Ok([
        sign,
        b'0' + u8::try_from(abs / 1000).unwrap_or(0),
        b'0' + u8::try_from((abs / 100) % 10).unwrap_or(0),
        b'0' + u8::try_from((abs / 10) % 10).unwrap_or(0),
        b'0' + u8::try_from(abs % 10).unwrap_or(0),
    ])
}

fn record_to_reference(rec: ReftableRefRecord) -> Option<Reference> {
    match rec.value {
        ReftableRefValue::Deletion => None,
        ReftableRefValue::Direct(oid) => Some(Reference {
            name: rec.name,
            target: RefTarget::Direct(oid),
            peeled: None,
        }),
        ReftableRefValue::Peeled { oid, peeled } => Some(Reference {
            name: rec.name,
            target: RefTarget::Direct(oid),
            peeled: Some(peeled),
        }),
        ReftableRefValue::Symbolic(target) => Some(Reference {
            name: rec.name,
            target: RefTarget::Symbolic(target),
            peeled: None,
        }),
    }
}
