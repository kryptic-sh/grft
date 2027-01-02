//! The blobs a tree's `.gitmodules` and `.gitattributes` entries name, as
//! git looks them up before it takes the tree.

use std::collections::HashSet;

use grft_core::config::Parser;
use grft_core::hash::ObjectId;
use grft_core::object::{
    ATTRIBUTES_MAX_BYTES,
    Checked,
    DotFile,
    ObjectType,
    attributes_too_large,
    check_attributes,
    check_submodule,
    modules_unparsable,
};
use grft_core::odb::{
    Odb,
    OdbError,
};

const UNREADABLE: &str = "hash-object of a tree whose .gitmodules or .gitattributes blob cannot \
                          be read";
const PROMISED: &str = "hash-object of a tree whose .gitmodules or .gitattributes blob a \
                        promisor remote may have";
const LARGE_MODULES: &str = "hash-object of a tree with a .gitmodules over 100 MiB";
const URL: &str = "hash-object of a tree with a .gitmodules URL of this form";
const SEVERAL: &str = "hash-object of a tree with several .gitmodules or .gitattributes to \
                       report on";

/// What git says of the blobs `checked` names, or why grft cannot say it.
pub(super) fn check(
    odb: &Odb,
    promisor: bool,
    checked: &Checked,
) -> Result<Vec<Vec<u8>>, &'static str> {
    let mut said = Vec::new();
    for (file, oids) in [
        (DotFile::Modules, &checked.modules),
        (DotFile::Attributes, &checked.attributes),
    ] {
        let mut seen = HashSet::new();
        let mut reports = Vec::new();
        for oid in oids.iter().filter(|&oid| seen.insert(oid)) {
            let report = blob(odb, promisor, file, oid)?;
            if !report.is_empty() {
                reports.push(report);
            }
        }
        // git goes through the blobs in an order of its own, which shows
        // only where they are reported on differently.
        if reports.windows(2).any(|pair| pair[0] != pair[1]) {
            return Err(SEVERAL);
        }
        said.extend(reports.into_iter().flatten());
    }
    Ok(said)
}

fn blob(
    odb: &Odb,
    promisor: bool,
    file: DotFile,
    oid: &ObjectId,
) -> Result<Vec<Vec<u8>>, &'static str> {
    let header = match odb.read_header(oid) {
        Ok(header) => header,
        Err(OdbError::NotFound(_)) if promisor => return Err(PROMISED),
        Err(OdbError::NotFound(_)) => return Ok(vec![file.missing()]),
        Err(_) => return Err(UNREADABLE),
    };
    if header.kind != ObjectType::Blob {
        return Ok(vec![file.not_a_blob()]);
    }
    if header.size > ATTRIBUTES_MAX_BYTES {
        return match file {
            DotFile::Modules => Err(LARGE_MODULES),
            DotFile::Attributes => Ok(vec![attributes_too_large()]),
        };
    }
    let data = odb.read_object(oid).map_err(|_| UNREADABLE)?.data;
    match file {
        DotFile::Attributes => Ok(check_attributes(&data).into_iter().collect()),
        DotFile::Modules => modules(&data),
    }
}

fn modules(data: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    // git does not pass over a byte order mark here, as it does in a file.
    if data.first() == Some(&0xef) {
        return Ok(vec![modules_unparsable()]);
    }
    let mut said = Vec::new();
    for entry in Parser::blob(data, b"") {
        match entry {
            Ok(entry) => {
                said.extend(check_submodule(&entry.name(), entry.value()).ok_or(URL)?);
            }
            Err(_) => said.push(modules_unparsable()),
        }
    }
    Ok(said)
}
