//! The repository format: `core.repositoryformatversion` and the
//! `extensions.*` a repository needs a reader to understand, read from its
//! config as git 2.56.1 reads them, with `core.bare` and `core.worktree`,
//! which git reads in the same pass.

use std::fmt;
use std::path::Path;

use grft_config::{
    Entry,
    Origin,
    ParseError,
    Parser,
    ValueError,
};
use grft_hash::ObjectFormat;

/// The newest repository format version git 2.56.1 reads.
pub const NEWEST_VERSION: i32 = 1;

/// How a repository stores its refs: `extensions.refStorage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RefStorage {
    /// Loose refs and `packed-refs`.
    #[default]
    Files,
    /// The reftable format.
    Reftable,
}

impl RefStorage {
    /// git's name for it, as `extensions.refStorage` and
    /// `rev-parse --show-ref-format` name it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Reftable => "reftable",
        }
    }

    /// The format git calls `name`, exactly.
    pub fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"files" => Some(Self::Files),
            b"reftable" => Some(Self::Reftable),
            _ => None,
        }
    }
}

impl fmt::Display for RefStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What a repository's config says about its format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    /// `core.repositoryformatversion`; `None` when the config sets none
    /// (or sets -1, which git reads the same way), so nothing is checked.
    pub version: Option<i32>,
    pub object_format: ObjectFormat,
    /// `extensions.compatObjectFormat`.
    pub compat_object_format: Option<ObjectFormat>,
    pub ref_storage: RefStorage,
    /// What follows `://` in `extensions.refStorage`, if anything.
    pub ref_storage_payload: Option<Vec<u8>>,
    /// `core.bare`, `None` when unset.
    pub bare: Option<bool>,
    /// `core.worktree`.
    pub work_tree: Option<Vec<u8>>,
    /// `extensions.worktreeConfig`.
    pub worktree_config: bool,
    /// `extensions.preciousObjects`.
    pub precious_objects: bool,
    /// `extensions.partialClone`.
    pub partial_clone: Option<Vec<u8>>,
    /// `extensions.relativeWorktrees`.
    pub relative_worktrees: bool,
    /// `extensions.submodulePathConfig`.
    pub submodule_path_config: bool,
    /// Extensions git does not know, lowercased, in file order.
    pub unknown_extensions: Vec<Vec<u8>>,
    /// Extensions that need version 1, in file order.
    pub v1_only_extensions: Vec<Vec<u8>>,
}

impl Default for Format {
    fn default() -> Self {
        Self {
            version: None,
            object_format: ObjectFormat::Sha1,
            compat_object_format: None,
            ref_storage: RefStorage::Files,
            ref_storage_payload: None,
            bare: None,
            work_tree: None,
            worktree_config: false,
            precious_objects: false,
            partial_clone: None,
            relative_worktrees: false,
            submodule_path_config: false,
            unknown_extensions: Vec::new(),
            v1_only_extensions: Vec::new(),
        }
    }
}

/// Why an entry the format reads is refused, as git words it on the
/// `error:` line before the bad config line it names.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EntryProblem {
    /// A name with no `=` where a value is needed.
    #[error("missing value for '{}'", lossy(.0))]
    MissingValue(Vec<u8>),
    /// A value naming no format git knows.
    #[error("invalid value for '{}': '{}'", lossy(.name), lossy(.value))]
    InvalidValue { name: Vec<u8>, value: Vec<u8> },
    /// `extensions.compatObjectFormat` given twice; `0` is the first.
    #[error("'extensions.compatobjectformat' already specified as '{0}'")]
    CompatTwice(ObjectFormat),
}

fn lossy(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

/// Why a repository's format is refused. `Display` is git's message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FormatError {
    /// A line of the config git cannot read.
    #[error(transparent)]
    Parse(#[from] ParseError),
    /// A value that is not of its type (a version that is no number, a
    /// `core.bare` that is no boolean).
    #[error(transparent)]
    Value(#[from] ValueError),
    /// An entry git refuses: `problem` is the `error:` line git prints
    /// first, and the message is the bad config line it then dies with.
    #[error("{line_error}")]
    Entry {
        problem: EntryProblem,
        line_error: ParseError,
    },
    #[error("Expected git repo version <= {NEWEST_VERSION}, found {0}")]
    TooNew(i32),
    #[error("{}", list(.0, "unknown repository extension found:", "unknown repository extensions found:"))]
    UnknownExtensions(Vec<Vec<u8>>),
    #[error("{}", list(.0, "repo version is 0, but v1-only extension found:", "repo version is 0, but v1-only extensions found:"))]
    V1OnlyInV0(Vec<Vec<u8>>),
}

fn list(names: &[Vec<u8>], one: &str, many: &str) -> String {
    let mut out = String::from(if names.len() == 1 { one } else { many });
    for name in names {
        out.push_str("\n\t");
        out.push_str(&lossy(name));
    }
    out
}

impl Format {
    /// Read the format from the config file `data`, opened at `path` as
    /// git opened it (errors name it). Entries are read in file order, so
    /// the first value refused wins over a bad line after it, as in git.
    pub fn read(data: &[u8], path: &Path) -> Result<Self, FormatError> {
        let mut format = Self::default();
        let mut raw_version: Option<i32> = None;
        for entry in Parser::file(data, path) {
            let entry = entry?;
            let name = entry.name();
            if name == b"core.repositoryformatversion" {
                raw_version = Some(entry.int()?);
            } else if let Some(ext) = name.strip_prefix(b"extensions.") {
                format.extension(&entry, &name, ext)?;
            } else {
                format.worktree_setting(&entry, &name)?;
            }
        }
        // git starts at -1 for "no version", and clears what it read when
        // the version is still -1 at the end.
        match raw_version {
            None | Some(-1) => Ok(Self::default()),
            Some(v) => {
                format.version = Some(v);
                Ok(format)
            }
        }
    }

    /// `core.bare` and `core.worktree`, as git reads them with the format
    /// and again from `config.worktree`.
    pub fn read_worktree_settings(&mut self, data: &[u8], path: &Path) -> Result<(), FormatError> {
        for entry in Parser::file(data, path) {
            let entry = entry?;
            self.worktree_setting(&entry, &entry.name())?;
        }
        Ok(())
    }

    fn worktree_setting(&mut self, entry: &Entry, name: &[u8]) -> Result<(), FormatError> {
        if name == b"core.bare" {
            self.bare = Some(entry.bool()?);
        } else if name == b"core.worktree" {
            self.work_tree = Some(required(entry, name)?.to_vec());
        }
        Ok(())
    }

    fn extension(&mut self, entry: &Entry, name: &[u8], ext: &[u8]) -> Result<(), FormatError> {
        // Extensions git honours in version 0 repositories too, for
        // history's sake.
        match ext {
            b"noop" => return Ok(()),
            b"preciousobjects" => {
                self.precious_objects = entry.bool()?;
                return Ok(());
            }
            b"partialclone" => {
                self.partial_clone = Some(required(entry, name)?.to_vec());
                return Ok(());
            }
            b"worktreeconfig" => {
                self.worktree_config = entry.bool()?;
                return Ok(());
            }
            _ => {}
        }
        // Extensions that need version 1.
        let known = match ext {
            b"noop-v1" => true,
            b"objectformat" => {
                self.object_format = object_format(entry, name)?;
                true
            }
            b"compatobjectformat" => {
                let format = object_format(entry, name)?;
                if let Some(first) = self.compat_object_format
                    && self
                        .v1_only_extensions
                        .iter()
                        .any(|e| e == b"compatobjectformat")
                {
                    return Err(refuse(entry, EntryProblem::CompatTwice(first)));
                }
                self.compat_object_format = Some(format);
                true
            }
            b"refstorage" => {
                let value = required(entry, name)?;
                let (format, payload) = match value.windows(3).position(|w| w == b"://") {
                    Some(i) => (&value[..i], Some(value[i + 3..].to_vec())),
                    None => (value, None),
                };
                self.ref_storage = RefStorage::from_name(format).ok_or_else(|| {
                    refuse(
                        entry,
                        EntryProblem::InvalidValue {
                            name: b"extensions.refstorage".to_vec(),
                            value: value.to_vec(),
                        },
                    )
                })?;
                self.ref_storage_payload = payload;
                true
            }
            b"relativeworktrees" => {
                self.relative_worktrees = entry.bool()?;
                true
            }
            b"submodulepathconfig" => {
                self.submodule_path_config = entry.bool()?;
                true
            }
            _ => false,
        };
        if known {
            self.v1_only_extensions.push(ext.to_vec());
        } else {
            self.unknown_extensions.push(ext.to_vec());
        }
        Ok(())
    }

    /// Check the format is one git 2.56.1 can read: a version it knows,
    /// no extension it does not know in version 1, and no version 1
    /// extension in version 0. A config that sets no version passes.
    pub fn verify(&self) -> Result<(), FormatError> {
        let Some(version) = self.version else {
            return Ok(());
        };
        if version > NEWEST_VERSION {
            return Err(FormatError::TooNew(version));
        }
        if version >= 1 && !self.unknown_extensions.is_empty() {
            return Err(FormatError::UnknownExtensions(
                self.unknown_extensions.clone(),
            ));
        }
        if version == 0 && !self.v1_only_extensions.is_empty() {
            return Err(FormatError::V1OnlyInV0(self.v1_only_extensions.clone()));
        }
        Ok(())
    }
}

/// The entry's value, which must be there.
fn required<'a>(entry: &'a Entry, name: &[u8]) -> Result<&'a [u8], FormatError> {
    entry
        .value()
        .ok_or_else(|| refuse(entry, EntryProblem::MissingValue(name.to_vec())))
}

/// An object format named by the entry.
fn object_format(entry: &Entry, name: &[u8]) -> Result<ObjectFormat, FormatError> {
    let value = required(entry, name)?;
    ObjectFormat::from_name(value).ok_or_else(|| {
        refuse(
            entry,
            EntryProblem::InvalidValue {
                name: name.to_vec(),
                value: value.to_vec(),
            },
        )
    })
}

/// The error git gives when its reader refuses `entry`: the problem, then
/// the bad config line at the entry.
fn refuse(entry: &Entry, problem: EntryProblem) -> FormatError {
    FormatError::Entry {
        problem,
        line_error: ParseError::BadLine {
            line: entry.line(),
            origin: Origin::clone(entry.origin()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The config `git init` writes, with `extra` after it.
    fn config(extra: &str) -> Vec<u8> {
        format!(
            "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n{extra}"
        )
        .into_bytes()
    }

    fn read(data: &[u8]) -> Result<Format, FormatError> {
        let format = Format::read(data, Path::new(".git/config"))?;
        format.verify()?;
        Ok(format)
    }

    fn message(data: &[u8]) -> String {
        read(data).unwrap_err().to_string()
    }

    #[test]
    fn a_fresh_repository_is_version_0_sha1_files() {
        let f = read(&config("")).unwrap();
        assert_eq!(f.version, Some(0));
        assert_eq!(f.object_format, ObjectFormat::Sha1);
        assert_eq!(f.ref_storage, RefStorage::Files);
        assert_eq!(f.bare, Some(false));
    }

    #[test]
    fn version_1_reads_the_object_format_and_ref_storage() {
        let f = read(
            b"[core]\n\trepositoryformatversion = 1\n[extensions]\n\tobjectFormat = sha256\n\trefStorage = reftable\n",
        )
        .unwrap();
        assert_eq!(f.object_format, ObjectFormat::Sha256);
        assert_eq!(f.ref_storage, RefStorage::Reftable);
        assert_eq!(
            f.v1_only_extensions,
            [b"objectformat".to_vec(), b"refstorage".to_vec()]
        );
    }

    // The messages below are git 2.56.1's, from `git rev-parse` in a
    // repository whose config is `config(...)`.

    #[test]
    fn an_unknown_extension_in_version_1_is_refused() {
        let data = b"[core]\n\trepositoryformatversion = 1\n[extensions]\n\tfoo = bar\n";
        assert_eq!(message(data), "unknown repository extension found:\n\tfoo");
        let data = b"[core]\n\trepositoryformatversion = 1\n[extensions]\n\tfoo = bar\n\tZap = 1\n";
        assert_eq!(
            message(data),
            "unknown repository extensions found:\n\tfoo\n\tzap"
        );
    }

    #[test]
    fn an_unknown_extension_in_version_0_is_ignored() {
        assert!(read(&config("[extensions]\n\tfoo = bar\n")).is_ok());
    }

    #[test]
    fn version_2_is_too_new() {
        let data = b"[core]\n\trepositoryformatversion = 2\n[extensions]\n\tfoo = bar\n";
        assert_eq!(message(data), "Expected git repo version <= 1, found 2");
    }

    #[test]
    fn version_1_extensions_in_version_0_are_refused() {
        let data = config("[extensions]\n\tobjectformat = sha1\n");
        assert_eq!(
            message(&data),
            "repo version is 0, but v1-only extension found:\n\tobjectformat"
        );
        let data = config("[extensions]\n\tobjectformat = sha1\n\trefstorage = files\n");
        assert_eq!(
            message(&data),
            "repo version is 0, but v1-only extensions found:\n\tobjectformat\n\trefstorage"
        );
    }

    #[test]
    fn an_unknown_object_format_names_its_line() {
        let data = b"[core]\n\trepositoryformatversion = 1\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n[extensions]\n\tobjectformat = md5\n";
        let err = read(data).unwrap_err();
        assert_eq!(err.to_string(), "bad config line 7 in file .git/config");
        let FormatError::Entry { problem, .. } = err else {
            panic!("{err:?}")
        };
        assert_eq!(
            problem.to_string(),
            "invalid value for 'extensions.objectformat': 'md5'"
        );
    }

    #[test]
    fn an_unknown_ref_storage_and_missing_values() {
        let err = read(&config("[extensions]\n\trefstorage = nope\n")).unwrap_err();
        let FormatError::Entry {
            problem,
            line_error,
        } = err
        else {
            panic!()
        };
        assert_eq!(
            problem.to_string(),
            "invalid value for 'extensions.refstorage': 'nope'"
        );
        assert_eq!(
            line_error.to_string(),
            "bad config line 7 in file .git/config"
        );
        for (extra, name) in [
            ("[extensions]\n\tobjectformat\n", "extensions.objectformat"),
            ("[extensions]\n\tpartialclone\n", "extensions.partialclone"),
            ("[core]\n\tworktree\n", "core.worktree"),
        ] {
            let FormatError::Entry {
                problem,
                line_error,
            } = read(&config(extra)).unwrap_err()
            else {
                panic!()
            };
            assert_eq!(problem.to_string(), format!("missing value for '{name}'"));
            assert_eq!(
                line_error.to_string(),
                "bad config line 7 in file .git/config"
            );
        }
    }

    #[test]
    fn values_of_the_wrong_type() {
        assert_eq!(
            message(&config("[core]\n\tbare = maybe\n")),
            "bad boolean config value 'maybe' for 'core.bare'"
        );
        assert_eq!(
            message(&config("[extensions]\n\tpreciousObjects = maybe\n")),
            "bad boolean config value 'maybe' for 'extensions.preciousobjects'"
        );
    }

    /// The first refusal in file order wins: a bad version before a bad
    /// line is the version's message.
    #[test]
    fn a_bad_version_before_a_bad_line_wins() {
        assert_eq!(
            message(&config("[core]\nrepositoryformatversion = x\n[bad\n")),
            "bad numeric config value 'x' for 'core.repositoryformatversion' in file .git/config: invalid unit"
        );
        assert_eq!(
            message(&config("[core\n")),
            "bad config line 6 in file .git/config"
        );
    }

    /// A version of -1, or none, is read as no format at all: what else
    /// the config says is dropped with it.
    #[test]
    fn no_version_is_no_format() {
        let f = read(
            b"[core]\n\trepositoryformatversion = -1\n\tbare = true\n[extensions]\n\tfoo = 1\n",
        )
        .unwrap();
        assert_eq!(f, Format::default());
        let f = read(b"[core]\n\tbare = true\n").unwrap();
        assert_eq!(f, Format::default());
    }

    #[test]
    fn ref_storage_may_carry_a_payload() {
        let f = read(
            b"[core]\n\trepositoryformatversion = 1\n[extensions]\n\trefstorage = files://x\n",
        )
        .unwrap();
        assert_eq!(f.ref_storage, RefStorage::Files);
        assert_eq!(f.ref_storage_payload.as_deref(), Some(&b"x"[..]));
    }
}
