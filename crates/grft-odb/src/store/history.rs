//! History as its readers see it: which parents a commit has.
//!
//! A commit's parents are read through here or through
//! [`Odb::commit_graph_entry`], not from [`Commit::parse`] alone: the shallow
//! file cuts some of them off.

use std::collections::HashSet;

use grft_hash::{
    ObjectId,
    read_shallow_file,
};
use grft_object::Commit;

use super::Odb;
use crate::OdbError;

impl Odb {
    /// The IDs the shallow file names, whether or not they are commits that
    /// are here, or `None` where the repository is not shallow. The file is
    /// opened once.
    ///
    /// # Errors
    ///
    /// As [`Self::check_history`].
    pub fn shallow_commits(&self) -> Result<Option<&HashSet<ObjectId>>, OdbError> {
        let read = self.shallow.get_or_init(|| match &self.shallow_file {
            Some(file) => read_shallow_file(self.format, file),
            None => Ok(None),
        });
        match read {
            Ok(ids) => Ok(ids.as_ref()),
            Err(err) => Err(err.clone().into()),
        }
    }

    /// Fails as git does on taking an object for a commit, for a reader that
    /// does so without asking for its parents.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::Shallow`] if the shallow file is malformed.
    pub fn check_history(&self) -> Result<(), OdbError> {
        self.shallow_commits().map(drop)
    }

    /// The parents history gives the commit `oid`, which names `parents`:
    /// none where the shallow file lists it.
    ///
    /// # Errors
    ///
    /// As [`Self::check_history`].
    pub fn history_parents(
        &self,
        oid: &ObjectId,
        parents: Vec<ObjectId>,
    ) -> Result<Vec<ObjectId>, OdbError> {
        let cut = self.shallow_commits()?.is_some_and(|ids| ids.contains(oid));
        Ok(if cut { Vec::new() } else { parents })
    }

    /// Parses `data`, the content of the commit `oid`, with the parents
    /// history gives it.
    ///
    /// # Errors
    ///
    /// Returns [`OdbError::Commit`] if `data` is no commit, and as
    /// [`Self::check_history`].
    pub fn parse_commit<'a>(&self, oid: &ObjectId, data: &'a [u8]) -> Result<Commit<'a>, OdbError> {
        self.parse_commit_with_written(oid, data)
            .map(|(commit, _)| commit)
    }

    /// [`Self::parse_commit`], and the parents `data` itself names where
    /// history gives the commit others, for output that shows the object.
    ///
    /// # Errors
    ///
    /// As [`Self::parse_commit`].
    #[expect(
        clippy::disallowed_methods,
        reason = "where a commit's parents become those of history"
    )]
    pub fn parse_commit_with_written<'a>(
        &self,
        oid: &ObjectId,
        data: &'a [u8],
    ) -> Result<(Commit<'a>, Option<Vec<ObjectId>>), OdbError> {
        let shallow = self.shallow_commits()?;
        let mut commit = Commit::parse(self.format, data)?;
        let written = shallow
            .is_some_and(|ids| ids.contains(oid))
            .then(|| std::mem::take(&mut commit.parents));
        Ok((commit, written))
    }
}

#[cfg(test)]
mod tests;
