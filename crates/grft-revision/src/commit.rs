//! What reading history needs of a commit: its parents as history sees them
//! and its committer date.

use grft_hash::ObjectId;
use grft_object::ObjectType;
use grft_odb::Odb;

use crate::RevisionError;

/// A commit as a walker takes it.
pub struct CommitLinks {
    pub parents: Vec<ObjectId>,
    pub commit_time: i64,
}

/// The commit `oid`, from the commit-graph where it has it, else from the
/// object.
pub fn commit_links(odb: &Odb, oid: ObjectId) -> Result<CommitLinks, RevisionError> {
    if let Some(entry) = odb.commit_graph_entry(&oid) {
        return Ok(CommitLinks {
            parents: entry.parents,
            commit_time: entry.commit_time,
        });
    }
    let obj = odb.read_object(&oid)?;
    if obj.kind != ObjectType::Commit {
        return Err(RevisionError::InvalidObjectType {
            oid,
            expected: "commit",
            actual: obj.kind,
        });
    }
    let commit = odb.parse_commit(&oid, &obj.data)?;
    Ok(CommitLinks {
        parents: commit.parents,
        commit_time: commit.committer.timestamp,
    })
}
