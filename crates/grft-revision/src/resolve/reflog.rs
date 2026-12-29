//! Reflog and previous-branch (`@{<n>}`, `@{-<n>}`) resolution.

use grft_hash::ObjectId;
use grft_odb::Odb;
use grft_refs::{
    RefStore,
    RefTarget,
    is_valid_refname,
};

use super::ResolvedRevision;
use crate::RevisionError;
use crate::spec::{
    ReflogSelector,
    RevBase,
};

pub(super) fn resolve_reflog_suffix(
    odb: &Odb,
    refs: &RefStore,
    base: &RevBase,
    is_first_suffix: bool,
    reflog_target: Option<&[u8]>,
    selector: &ReflogSelector,
    raw_spec: &[u8],
) -> Result<ResolvedRevision, RevisionError> {
    match selector {
        ReflogSelector::Index(idx) => {
            let mut log_ref = match base {
                RevBase::Empty if is_first_suffix => current_branch_or_head(refs)?,
                _ => reflog_target.map(<[u8]>::to_vec).ok_or_else(|| {
                    RevisionError::InvalidSyntax {
                        spec: raw_spec.to_vec(),
                        reason: "reflog selector requires a reference name",
                    }
                })?,
            };
            let mut entries = refs.read_reflog(&log_ref)?;
            if entries.is_empty()
                && matches!(base, RevBase::Empty)
                && is_first_suffix
                && log_ref != b"HEAD"
            {
                let head_entries = refs.read_reflog(b"HEAD")?;
                if !head_entries.is_empty() {
                    log_ref = b"HEAD".to_vec();
                    entries = head_entries;
                }
            }
            if entries.is_empty() {
                return Err(RevisionError::ReflogNotFound { refname: log_ref });
            }
            let entry = idx
                .checked_add(1)
                .and_then(|offset| entries.len().checked_sub(offset))
                .and_then(|pos| entries.get(pos))
                .ok_or_else(|| RevisionError::ReflogOutOfRange {
                    refname: log_ref.clone(),
                    index: *idx,
                    count: entries.len(),
                })?;
            Ok(ResolvedRevision {
                oid: entry.new_oid,
                refname: None,
                object_type: None,
                ref_ambiguous: false,
            })
        }
        ReflogSelector::PrevBranch(n) => {
            let entries = refs.read_reflog(b"HEAD")?;
            let mut found = 0usize;
            for entry in entries.iter().rev() {
                let Some(rest) = entry.message.strip_prefix(b"checkout: moving from ") else {
                    continue;
                };
                let Some(to_pos) = rest.windows(4).position(|w| w == b" to ") else {
                    continue;
                };
                found += 1;
                if found == *n {
                    let from = &rest[..to_pos];
                    let mut branch_ref = Vec::with_capacity(b"refs/heads/".len() + from.len());
                    branch_ref.extend_from_slice(b"refs/heads/");
                    branch_ref.extend_from_slice(from);
                    if is_valid_refname(&branch_ref)
                        && let Some(resolved) = refs.resolve(&branch_ref)?
                    {
                        return Ok(ResolvedRevision {
                            oid: resolved.oid,
                            refname: Some(resolved.name),
                            object_type: None,
                            ref_ambiguous: false,
                        });
                    }
                    if let Ok(oid) = ObjectId::from_hex(odb.format(), from) {
                        return Ok(ResolvedRevision {
                            oid,
                            refname: None,
                            object_type: None,
                            ref_ambiguous: false,
                        });
                    }
                    if !entry.old_oid.is_null() {
                        return Ok(ResolvedRevision {
                            oid: entry.old_oid,
                            refname: None,
                            object_type: None,
                            ref_ambiguous: false,
                        });
                    }
                    return Err(RevisionError::NotFound(raw_spec.to_vec()));
                }
            }
            Err(RevisionError::NotFound(raw_spec.to_vec()))
        }
        ReflogSelector::Upstream => Err(RevisionError::Unsupported {
            feature: "@{upstream} (requires repository branch config)",
        }),
        ReflogSelector::Push => Err(RevisionError::Unsupported {
            feature: "@{push} (requires repository push config)",
        }),
        ReflogSelector::Date(_) => Err(RevisionError::Unsupported {
            feature: "reflog date selector",
        }),
    }
}

fn current_branch_or_head(refs: &RefStore) -> Result<Vec<u8>, RevisionError> {
    let head = refs
        .read_raw(b"HEAD")?
        .ok_or_else(|| RevisionError::NotFound(b"HEAD".to_vec()))?;
    match head.target {
        RefTarget::Symbolic(target) => Ok(target),
        RefTarget::Direct(_) => Ok(b"HEAD".to_vec()),
    }
}
