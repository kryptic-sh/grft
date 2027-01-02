//! Ref decorations on commits.

use std::collections::HashMap;

use grft_core::hash::ObjectId;
use grft_core::odb::Odb;
use grft_core::refs::{
    RefStore,
    RefTarget,
};

use crate::peel_tag;

/// Kind of ref decoration attached to a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecorationKind {
    /// A commit the shallow file lists.
    Grafted,
    Head,
    HeadBranch,
    Branch,
    Tag,
    Remote,
    Other,
}

/// A single ref decoration entry on a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoration {
    pub kind: DecorationKind,
    pub short_name: Vec<u8>,
    pub full_name: Vec<u8>,
}

/// Loads commit decorations from `store` and `odb` mapped by target OID. A
/// commit the shallow file lists is decorated `grafted`, before any ref.
pub fn load_decorations(
    store: &RefStore,
    odb: &Odb,
) -> Result<HashMap<ObjectId, Vec<Decoration>>, String> {
    let mut map: HashMap<ObjectId, Vec<Decoration>> = HashMap::new();

    // An ID that is no commit here is never looked up.
    let shallow = odb.shallow_commits().map_err(|e| e.to_string())?;
    for &oid in shallow.into_iter().flatten() {
        map.entry(oid).or_default().push(Decoration {
            kind: DecorationKind::Grafted,
            short_name: b"grafted".to_vec(),
            full_name: b"grafted".to_vec(),
        });
    }

    let head_raw = store.read_raw(b"HEAD").map_err(|e| e.to_string())?;
    let head_resolved = store.resolve(b"HEAD").map_err(|e| e.to_string())?;
    let head_branch_target = match &head_raw {
        Some(r) => match &r.target {
            RefTarget::Symbolic(target) => Some(target.clone()),
            RefTarget::Direct(_) => None,
        },
        None => None,
    };

    if let Some(resolved) = &head_resolved {
        let target_oid = peel_tag(odb, odb.format(), resolved.oid)?.unwrap_or(resolved.oid);
        let entry = match &head_branch_target {
            Some(target) => Decoration {
                kind: DecorationKind::HeadBranch,
                short_name: target
                    .strip_prefix(b"refs/heads/")
                    .unwrap_or(target)
                    .to_vec(),
                full_name: target.clone(),
            },
            None => Decoration {
                kind: DecorationKind::Head,
                short_name: b"HEAD".to_vec(),
                full_name: b"HEAD".to_vec(),
            },
        };
        map.entry(target_oid).or_default().push(entry);
    }

    let refs = store.iter_refs().map_err(|e| e.to_string())?;
    for reference in refs.into_iter().rev() {
        if head_branch_target.as_deref() == Some(reference.name.as_slice()) {
            continue;
        }
        let oid = match reference.target {
            RefTarget::Direct(oid) => oid,
            RefTarget::Symbolic(_) => match store.resolve(&reference.name) {
                Ok(Some(resolved)) => resolved.oid,
                Ok(None) => continue,
                Err(err) => return Err(err.to_string()),
            },
        };
        let target_oid = peel_tag(odb, odb.format(), oid)?.unwrap_or(oid);
        let (kind, short_name) = if let Some(rest) = reference.name.strip_prefix(b"refs/heads/") {
            (DecorationKind::Branch, rest.to_vec())
        } else if let Some(rest) = reference.name.strip_prefix(b"refs/tags/") {
            (DecorationKind::Tag, rest.to_vec())
        } else if let Some(rest) = reference.name.strip_prefix(b"refs/remotes/") {
            (DecorationKind::Remote, rest.to_vec())
        } else {
            (DecorationKind::Other, reference.name.clone())
        };
        map.entry(target_oid).or_default().push(Decoration {
            kind,
            short_name,
            full_name: reference.name,
        });
    }

    Ok(map)
}

/// The text around and between ref names, as `%(decorate:...)` sets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DecorationStyle {
    pub prefix: Vec<u8>,
    pub suffix: Vec<u8>,
    pub separator: Vec<u8>,
    /// Between `HEAD` and the branch it names.
    pub pointer: Vec<u8>,
    /// Before a tag's name.
    pub tag: Vec<u8>,
}

impl Default for DecorationStyle {
    /// The style of `%d` and of the built-in formats.
    fn default() -> Self {
        Self {
            prefix: b" (".to_vec(),
            suffix: b")".to_vec(),
            separator: b", ".to_vec(),
            pointer: b" -> ".to_vec(),
            tag: b"tag: ".to_vec(),
        }
    }
}

impl DecorationStyle {
    /// The style of `%D`, with nothing around the names.
    pub(super) fn bare() -> Self {
        Self {
            prefix: Vec::new(),
            suffix: Vec::new(),
            ..Self::default()
        }
    }
}

/// Appends `decorations` to `out` in `style`; nothing when there are none.
pub(super) fn write_decorations(
    decorations: &[Decoration],
    full_names: bool,
    style: &DecorationStyle,
    out: &mut Vec<u8>,
) {
    if decorations.is_empty() {
        return;
    }
    out.extend_from_slice(&style.prefix);
    for (idx, dec) in decorations.iter().enumerate() {
        if idx > 0 {
            out.extend_from_slice(&style.separator);
        }
        let name = if full_names {
            &dec.full_name
        } else {
            &dec.short_name
        };
        match dec.kind {
            DecorationKind::Head => out.extend_from_slice(b"HEAD"),
            DecorationKind::Grafted => out.extend_from_slice(name),
            DecorationKind::HeadBranch => {
                out.extend_from_slice(b"HEAD");
                out.extend_from_slice(&style.pointer);
                out.extend_from_slice(name);
            }
            DecorationKind::Tag => {
                out.extend_from_slice(&style.tag);
                out.extend_from_slice(name);
            }
            DecorationKind::Branch | DecorationKind::Remote | DecorationKind::Other => {
                out.extend_from_slice(name);
            }
        }
    }
    out.extend_from_slice(&style.suffix);
}
