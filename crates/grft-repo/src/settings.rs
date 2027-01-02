//! The config git reads once the repository is set up, before the command
//! runs: every value its default reader understands is checked then, so a
//! value of the wrong type stops even `git rev-parse` with no arguments.
//! A command that goes on to use the repository (`rev-parse` with any
//! argument) has git check a second set of settings, the last value of
//! each only ([`Options::repository_settings`](crate::Options)). Which
//! keys are checked, and how, was observed key by key with git 2.56.1;
//! the keys it reads later, only when a command needs them, are not
//! checked here.

use std::fs;
use std::io::{
    self,
    Read,
};
use std::path::Path;

use grft_config::{
    CommandLineError,
    Entry,
    NumberReason,
    ValueError,
};

use crate::config::{
    self,
    Loaded,
    Locations,
    Scope,
};
use crate::discover::{
    DiscoverError,
    Options,
    Warning,
};
use crate::format::EntryProblem;
use crate::include::{
    self,
    IncludeContext,
    Source,
};
use crate::path;

/// The most of one config file grft reads. git reads up to 2147483647
/// characters and takes the rest as NULs; grft stops far sooner, so a
/// config that is a link to a device (`/dev/zero`) or a huge file costs at
/// most this much, and reads as cut here (a file of NULs is a bad line 1,
/// as in git).
pub const CONFIG_READ_MAX: u64 = 64 << 20;

/// What reading a config file found.
#[derive(Debug)]
pub(crate) enum ConfigFile {
    /// There is none: the path names nothing, or goes through a file.
    Missing,
    /// It is there and cannot be opened or read.
    Unreadable(io::Error),
    /// It is a directory.
    Directory,
    /// Its bytes, at most [`CONFIG_READ_MAX`] of them.
    Data(Vec<u8>),
}

impl ConfigFile {
    /// The config file at `os`.
    pub(crate) fn read(os: &Path) -> Self {
        // Windows refuses to open a directory, which is still a directory
        // to git there.
        if cfg!(windows) && fs::metadata(os).is_ok_and(|m| m.is_dir()) {
            return Self::Directory;
        }
        let file = match fs::File::open(os) {
            Ok(file) => file,
            Err(e) if is_missing(&e) => return Self::Missing,
            Err(e) => return Self::Unreadable(e),
        };
        if file.metadata().is_ok_and(|m| m.is_dir()) {
            return Self::Directory;
        }
        let mut data = Vec::new();
        match file.take(CONFIG_READ_MAX).read_to_end(&mut data) {
            Ok(_) => Self::Data(data),
            Err(e) => Self::Unreadable(e),
        }
    }

    /// The warning git prints for a file it cannot read, naming it `path`;
    /// `None` when there is nothing to warn about.
    pub(crate) fn warning(&self, path: &[u8]) -> Option<Warning> {
        let reason = match self {
            Self::Missing | Self::Data(_) => return None,
            Self::Unreadable(e) => path::os_error_message(e),
            // Windows opens no directory, and Git for Windows says so.
            Self::Directory if cfg!(windows) => "Permission denied".into(),
            Self::Directory => "Is a directory".into(),
        };
        Some(Warning::Unreadable {
            path: path.to_vec(),
            reason,
        })
    }
}

/// Whether `e` says a file is not there, which git takes as no file at all.
fn is_missing(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Why the config read after setup stops the command. `Display` is git's
/// message, printed after `fatal: `; [`errors`](Self::errors) are the
/// `error:` lines git prints before it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingError {
    /// A value that is not of its key's type.
    #[error(transparent)]
    Value(#[from] ValueError),
    /// A value git's reader refuses, most with an `error:` line of their
    /// own ([`errors`](Self::errors)), naming where it was set.
    #[error("{}", variable_message(.name, .at))]
    Variable {
        problem: SettingProblem,
        name: Vec<u8>,
        at: VariableSource,
    },
    /// `core.compression` or `core.looseCompression` outside -1 to 9.
    #[error("bad zlib compression level {0}")]
    ZlibLevel(i32),
    /// `pack.compression` outside -1 to 9.
    #[error("bad pack compression level {0}")]
    PackLevel(i32),
    /// `core.createObject` neither `rename` nor `link`.
    #[error("invalid mode for object creation: {}", path::display(.0))]
    CreateObject(Vec<u8>),
    /// `fetch.negotiationAlgorithm` naming no algorithm.
    #[error("unknown fetch negotiation algorithm '{}'", path::display(.0))]
    NegotiationAlgorithm(Vec<u8>),
    /// A config file that exists and cannot be opened.
    #[error("unable to access '{}': {}", path::display(.path), path::os_error_message(.source))]
    Access { path: Vec<u8>, source: io::Error },
    /// A config file that could not be read for another reason (a
    /// directory), after its warning.
    #[error("unknown error occurred while reading the configuration files")]
    Unknown,
}

/// Where a refused value was set, as git's message for it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariableSource {
    /// A file, by the name git gives it, and the entry's line.
    File { path: Vec<u8>, line: usize },
    /// `-c`, `GIT_CONFIG_PARAMETERS` or `GIT_CONFIG_COUNT`.
    CommandLine,
}

impl VariableSource {
    /// Where the loaded entry `item` was set.
    pub(crate) fn of(item: &Loaded) -> Self {
        match &item.file {
            Some(path) => Self::File {
                path: path.clone(),
                line: item.entry.line(),
            },
            None => Self::CommandLine,
        }
    }
}

/// git's message for a refused value of `name` set at `source`.
fn variable_message(name: &[u8], source: &VariableSource) -> String {
    let name = path::display(name);
    match source {
        VariableSource::File { path: file, line } => format!(
            "bad config variable '{name}' in file '{}' at line {line}",
            path::display(file)
        ),
        VariableSource::CommandLine => {
            format!("unable to parse '{name}' from command-line config")
        }
    }
}

impl SettingError {
    /// The `error:` lines git prints before the `fatal:` one.
    pub fn errors(&self) -> Vec<String> {
        match self {
            Self::Variable { problem, .. } => problem.lines(),
            _ => Vec::new(),
        }
    }
}

/// Why git's reader refuses a value, as its `error:` lines say.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SettingProblem {
    /// A missing value, or one naming nothing git knows (as the format
    /// words them).
    Entry(EntryProblem),
    /// `core.abbrev` below the shortest abbreviation.
    AbbrevOutOfRange(i64),
    /// `core.disambiguate` naming no object type.
    UnknownHint(Vec<u8>),
    /// `core.commentChar` or `core.commentString` empty.
    EmptyComment(Vec<u8>),
    /// `core.commentChar` or `core.commentString` with a newline.
    NewlineInComment(Vec<u8>),
    /// `branch.autoSetupRebase` naming no mode.
    MalformedAutoSetupRebase,
    /// `push.default` naming no mode.
    MalformedPushDefault(Vec<u8>),
    /// A size above what git holds for the key.
    TooBig { name: Vec<u8>, max: u64 },
    /// `safe.bareRepository` neither `all` nor `explicit`, which git
    /// refuses with no `error:` line.
    UnknownBarePolicy(Vec<u8>),
}

impl SettingProblem {
    /// git's `error:` lines for it, without the `error: `.
    pub fn lines(&self) -> Vec<String> {
        let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        match self {
            Self::Entry(problem) => vec![problem.to_string()],
            Self::AbbrevOutOfRange(n) => vec![format!("abbrev length out of range: {n}")],
            Self::UnknownHint(value) => vec![format!(
                "unknown hint type for 'core.disambiguate': {}",
                lossy(value)
            )],
            Self::EmptyComment(name) => {
                vec![format!("{} must have at least one character", lossy(name))]
            }
            Self::NewlineInComment(name) => {
                vec![format!("{} cannot contain newline", lossy(name))]
            }
            Self::MalformedAutoSetupRebase => {
                vec!["malformed value for branch.autosetuprebase".into()]
            }
            Self::MalformedPushDefault(value) => vec![
                format!("malformed value for push.default: {}", lossy(value)),
                "must be one of nothing, matching, simple, upstream or current".into(),
            ],
            Self::TooBig { name, max } => vec![format!(
                "value for '{}' exceeds maximum of {max}",
                lossy(name)
            )],
            Self::UnknownBarePolicy(_) => Vec::new(),
        }
    }
}

/// How git's reader takes a key's value.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// A boolean.
    Bool,
    /// An `int`.
    Int,
    /// A string, which must be there (`name` alone is refused).
    Text,
    /// A boolean, or one of these words in any case.
    BoolOrWord(&'static [&'static [u8]]),
    /// A boolean, or one of these words exactly.
    BoolOrExactWord(&'static [&'static [u8]]),
    /// One of these words in any case, else `invalid value`.
    Word(&'static [&'static [u8]]),
    /// `auto`, a false boolean word, or a length of at least
    /// [`MIN_ABBREV`].
    Abbrev,
    /// An object type `core.disambiguate` knows.
    Disambiguate,
    /// `rename` or `link`.
    CreateObject,
    /// A comment character or string: not empty, no newline.
    Comment,
    /// A zlib level, for `core.*compression` or (`pack`) `pack.compression`.
    Level { pack: bool },
    /// An unsigned size, at most `max`.
    Size { max: Option<u64> },
    /// `branch.autoSetupRebase`.
    AutoSetupRebase,
    /// `push.default`.
    PushDefault,
    /// `core.fsync`.
    Fsync,
    /// `core.fsyncMethod`.
    FsyncMethod,
    /// `core.fsyncObjectFiles`, deprecated.
    FsyncObjectFiles,
    /// `fetch.negotiationAlgorithm`.
    Negotiation,
}

/// The shortest abbreviation `core.abbrev` may ask for.
const MIN_ABBREV: i64 = 4;

/// The widest zlib level, and the one meaning "zlib's default".
const ZLIB_LEVELS: std::ops::RangeInclusive<i32> = -1..=9;

/// The words `color.*` takes besides a boolean.
const COLOR_WORDS: &[&[u8]] = &[b"auto", b"always", b"never"];

/// The keys git's default reader checks, every entry of each, by their
/// lowercased names, in alphabetical order.
const KEYS: &[(&[u8], Kind)] = &[
    (b"attr.tree", Kind::Text),
    (b"author.email", Kind::Text),
    (b"author.name", Kind::Text),
    (
        b"branch.autosetupmerge",
        Kind::BoolOrExactWord(&[b"always", b"inherit", b"simple"]),
    ),
    (b"branch.autosetuprebase", Kind::AutoSetupRebase),
    (b"color.advice", Kind::BoolOrWord(COLOR_WORDS)),
    (b"color.pager", Kind::Bool),
    (b"committer.email", Kind::Text),
    (b"committer.name", Kind::Text),
    (b"core.abbrev", Kind::Abbrev),
    (b"core.askpass", Kind::Text),
    (b"core.attributesfile", Kind::Text),
    (b"core.autocrlf", Kind::BoolOrWord(&[b"input"])),
    (b"core.checkroundtripencoding", Kind::Text),
    (b"core.checkstat", Kind::Word(&[b"default", b"minimal"])),
    (b"core.commentchar", Kind::Comment),
    (b"core.commentstring", Kind::Comment),
    (b"core.compression", Kind::Level { pack: false }),
    (b"core.createobject", Kind::CreateObject),
    (b"core.disambiguate", Kind::Disambiguate),
    (b"core.editor", Kind::Text),
    (b"core.excludesfile", Kind::Text),
    (b"core.filemode", Kind::Bool),
    (b"core.fsync", Kind::Fsync),
    (b"core.fsyncmethod", Kind::FsyncMethod),
    (b"core.fsyncobjectfiles", Kind::FsyncObjectFiles),
    (b"core.ignorecase", Kind::Bool),
    (b"core.ignorestat", Kind::Bool),
    (b"core.lockfilepid", Kind::Bool),
    (b"core.loosecompression", Kind::Level { pack: false }),
    (b"core.precomposeunicode", Kind::Bool),
    (b"core.protecthfs", Kind::Bool),
    (b"core.protectntfs", Kind::Bool),
    (b"core.quotepath", Kind::Bool),
    (b"core.safecrlf", Kind::BoolOrWord(&[b"warn"])),
    (b"core.sparsecheckout", Kind::Bool),
    (b"core.sparsecheckoutcone", Kind::Bool),
    (b"core.symlinks", Kind::Bool),
    (b"core.trustctime", Kind::Bool),
    (b"core.whitespace", Kind::Text),
    (b"i18n.commitencoding", Kind::Text),
    (b"i18n.logoutputencoding", Kind::Text),
    (
        b"index.maxpathlen",
        Kind::Size {
            max: Some(i32::MAX as u64),
        },
    ),
    (b"pack.compression", Kind::Level { pack: true }),
    (b"pack.packsizelimit", Kind::Size { max: None }),
    (b"pager.color", Kind::Bool),
    (b"push.default", Kind::PushDefault),
    (b"sparse.expectfilesoutsideofpatterns", Kind::Bool),
    (b"user.email", Kind::Text),
    (b"user.name", Kind::Text),
    (b"user.useconfigonly", Kind::Bool),
];

/// The settings git checks for a command that uses the repository: the
/// last value of each, across the files, in the order git 2.56.1 was seen
/// to report them when several are bad (one bad key per probe, removed
/// in turn).
const REPOSITORY_KEYS: &[(&[u8], Kind)] = &[
    (b"feature.manyfiles", Kind::Bool),
    (b"feature.experimental", Kind::Bool),
    (b"core.commitgraph", Kind::Bool),
    (b"commitgraph.generationversion", Kind::Int),
    (b"commitgraph.readchangedpaths", Kind::Bool),
    (b"commitgraph.changedpathsversion", Kind::Int),
    (b"gc.writecommitgraph", Kind::Bool),
    (b"fetch.writecommitgraph", Kind::Bool),
    (b"pack.usesparse", Kind::Bool),
    (b"pack.usepathwalk", Kind::Bool),
    (b"core.multipackindex", Kind::Bool),
    (b"index.sparse", Kind::Bool),
    (b"index.skiphash", Kind::Bool),
    (b"pack.readreverseindex", Kind::Bool),
    (b"pack.usebitmapboundarytraversal", Kind::Bool),
    (b"core.usereplacerefs", Kind::Bool),
    (b"index.version", Kind::Int),
    (b"core.maxtreedepth", Kind::Int),
    (b"core.untrackedcache", Kind::Text),
    (b"fetch.negotiationalgorithm", Kind::Negotiation),
    (b"core.deltabasecachelimit", Kind::Size { max: None }),
    (b"core.packedgitwindowsize", Kind::Size { max: None }),
    (b"core.packedgitlimit", Kind::Size { max: None }),
];

/// The `advice.*` keys git knows, lowercased: each is a boolean. Others
/// are ignored. The documented ones (`git-config(1)`), less
/// `statusAheadBehind`, which git does not check here, and the
/// undocumented ones probing found.
const ADVICE: &[&[u8]] = &[
    b"addembeddedrepo",
    b"addemptypathspec",
    b"addignoredfile",
    b"amworkdir",
    b"ambiguousfetchrefspec",
    b"checkoutambiguousremotebranchname",
    b"commitbeforemerge",
    b"defaultbranchname",
    b"detachedhead",
    b"diverging",
    b"fetchremoteheadwarn",
    b"fetchshowforcedupdates",
    b"forcedeletebranch",
    b"graftfiledeprecated",
    b"ignoredhook",
    b"implicitidentity",
    b"mergeconflict",
    b"nestedtag",
    b"objectnamewarning",
    b"pushalreadyexists",
    b"pushfetchfirst",
    b"pushneedsforce",
    b"pushnonfastforward",
    b"pushnonffcurrent",
    b"pushnonffmatching",
    b"pushrefneedsupdate",
    b"pushrepolookslikeref",
    b"pushunqualifiedrefname",
    b"pushupdaterejected",
    b"rebasetodoerror",
    b"refsyntax",
    b"resetnorefresh",
    b"resolveconflict",
    b"rmhints",
    b"sequencerinuse",
    b"setupstreamfailure",
    b"skippedcherrypicks",
    b"sparseindexexpanded",
    b"statushints",
    b"statusuoption",
    b"submodulealternateerrorstrategydie",
    b"submodulemergeconflict",
    b"submodulesnotupdated",
    b"suggestdetachinghead",
    b"updatesparsepath",
    b"waitingforeditor",
    b"worktreeaddorphan",
];

/// How git's default reader takes the entry named `name`, if it checks it.
fn kind_of(name: &[u8]) -> Option<Kind> {
    if let Some(advice) = name.strip_prefix(b"advice.") {
        return ADVICE.contains(&advice).then_some(Kind::Bool);
    }
    KEYS.iter()
        .find(|(key, _)| *key == name)
        .map(|&(_, kind)| kind)
}

/// Values read from the repository's config during setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Settings {
    pub bare: Option<bool>,
    pub quote_path: bool,
    pub abbrev: Option<usize>,
    pub commit_graph: bool,
    pub multi_pack_index: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bare: None,
            quote_path: true,
            abbrev: Some(7),
            commit_graph: true,
            multi_pack_index: true,
        }
    }
}

/// The config git reads after setup, in two passes as git reads it:
/// every source is loaded first (a file that cannot be read, a bad line
/// or bad command-line config stopping it there), then each value is
/// checked in order.
#[derive(Default)]
pub(crate) struct Reader {
    sources: Vec<Source>,
}

impl Reader {
    /// The system and global files, from `cwd`.
    pub(crate) fn read_outside(
        &mut self,
        cwd: &[u8],
        locations: &Locations,
    ) -> Result<(), DiscoverError> {
        self.sources
            .extend(config::file_sources(Some(cwd), locations)?);
        Ok(())
    }

    /// One of the repository's files, named `path` in messages.
    pub(crate) fn read(&mut self, file: ConfigFile, scope: Scope, path: &[u8]) {
        self.sources.push(Source::File {
            scope,
            name: path.to_vec(),
            file,
        });
    }

    /// The command line's config, last.
    pub(crate) fn read_command_line(
        &mut self,
        command_line: &Result<Vec<Entry>, CommandLineError>,
    ) {
        self.sources.push(Source::CommandLine(command_line.clone()));
    }

    /// Load every source with its includes (`cx`), a file that cannot be
    /// opened stopping it there and a directory, warned about, failing it
    /// once all are read; then check every value in order and, for a
    /// command that uses the repository (`repository_settings`), the last
    /// value of each of the settings git reads for it. Returns [`Settings`]
    /// holding the last `core.bare` and `core.quotePath` across all scopes
    /// (whether there is a work tree was decided from the repository's own
    /// file before).
    pub(crate) fn finish(
        self,
        repository_settings: bool,
        cx: &IncludeContext,
        warnings: &mut Vec<Warning>,
    ) -> Result<Settings, DiscoverError> {
        let (loaded, unreadable) = include::read(&self.sources, cx, warnings)?;
        if unreadable {
            return Err(SettingError::Unknown.into());
        }
        let mut settings = Settings::default();
        let mut keys = config::KeyResolver::default();
        let mut last: Vec<Option<&Loaded>> = vec![None; REPOSITORY_KEYS.len()];
        for item in &loaded {
            let name = keys.resolve(&item.entry);
            if name == b"core.bare" {
                settings.bare = Some(bool_of(&item.entry, &name)?);
            } else if name == b"core.quotepath" {
                settings.quote_path = bool_of(&item.entry, &name)?;
            } else if name == b"core.abbrev" {
                settings.abbrev = parse_abbrev(item, &name)?;
            } else if let Some(kind) = kind_of(&name) {
                check(item, &name, kind, warnings)?;
            }
            if let Some(i) = REPOSITORY_KEYS.iter().position(|(key, _)| *key == name) {
                last[i] = Some(item);
            }
        }
        if repository_settings {
            for (item, (name, kind)) in last.iter().zip(REPOSITORY_KEYS) {
                if let Some(item) = item {
                    check(item, name, *kind, warnings)?;
                    if *name == b"core.commitgraph" {
                        settings.commit_graph = bool_of(&item.entry, name)?;
                    } else if *name == b"core.multipackindex" {
                        settings.multi_pack_index = bool_of(&item.entry, name)?;
                    }
                }
            }
        }
        Ok(settings)
    }
}

/// Check the config a command reads outside any repository (the system and
/// global files and the command line's, with their includes), as git
/// checks it before such a command runs: what git warns about, and the
/// first value it refuses.
pub fn check_outside_repository(opts: &Options) -> (Vec<Warning>, Result<(), DiscoverError>) {
    let mut warnings = Vec::new();
    let mut reader = Reader::default();
    let cx = IncludeContext {
        follow: true,
        cwd: opts.cwd.clone(),
        interpolation: opts.interpolation.clone(),
        repo: None,
    };
    let result = reader
        .read_outside(&opts.cwd, &opts.locations)
        .and_then(|()| {
            reader.read_command_line(&opts.command_line);
            reader.finish(false, &cx, &mut warnings)
        })
        .map(|_| ());
    // git says this of a deprecated key once, however often it is set.
    let mut deprecated_seen = false;
    warnings.retain(|warning| {
        *warning != Warning::FsyncObjectFilesDeprecated
            || !std::mem::replace(&mut deprecated_seen, true)
    });
    (warnings, result)
}

/// Check the config file `data`, named `path` in messages, as git checks
/// a repository's config after setup (and, with `repository_settings`,
/// for a command that uses the repository): what git warns about, and the
/// first value it refuses.
pub fn check_config(
    data: &[u8],
    path: &[u8],
    repository_settings: bool,
) -> (Vec<Warning>, Result<(), DiscoverError>) {
    let mut warnings = Vec::new();
    let mut reader = Reader::default();
    reader.read(ConfigFile::Data(data.to_vec()), Scope::Local, path);
    // Nothing is read from the filesystem: includes are not followed.
    let result = reader
        .finish(
            repository_settings,
            &IncludeContext::default(),
            &mut warnings,
        )
        .map(|_| ());
    (warnings, result)
}

/// Check the loaded entry `item` (named `name`) as git's reader takes a
/// value of `kind`, adding what git warns about to `warnings`.
fn check(
    item: &Loaded,
    name: &[u8],
    kind: Kind,
    warnings: &mut Vec<Warning>,
) -> Result<(), SettingError> {
    let entry = &item.entry;
    let refuse = |problem| SettingError::Variable {
        problem,
        name: name.to_vec(),
        at: VariableSource::of(item),
    };
    let text = || {
        entry.value().ok_or_else(|| {
            refuse(SettingProblem::Entry(EntryProblem::MissingValue(
                name.to_vec(),
            )))
        })
    };
    let any_case =
        |words: &[&[u8]], value: &[u8]| words.iter().any(|w| w.eq_ignore_ascii_case(value));
    match kind {
        Kind::Bool => {
            bool_of(entry, name)?;
        }
        Kind::Int => {
            int_of(entry, name)?;
        }
        Kind::Text => {
            text()?;
        }
        Kind::BoolOrWord(words) => {
            if !entry.value().is_some_and(|v| any_case(words, v)) {
                bool_of(entry, name)?;
            }
        }
        Kind::BoolOrExactWord(words) => {
            if !entry.value().is_some_and(|v| words.contains(&v)) {
                bool_of(entry, name)?;
            }
        }
        Kind::Word(words) => {
            let value = text()?;
            if !any_case(words, value) {
                return Err(refuse(SettingProblem::Entry(EntryProblem::InvalidValue {
                    name: name.to_vec(),
                    value: value.to_vec(),
                })));
            }
        }
        Kind::Abbrev => {
            parse_abbrev(item, name)?;
        }
        Kind::Disambiguate => {
            let value = text()?;
            let types: &[&[u8]] = &[
                b"none",
                b"commit",
                b"committish",
                b"tree",
                b"treeish",
                b"blob",
            ];
            if !any_case(types, value) {
                return Err(refuse(SettingProblem::UnknownHint(value.to_vec())));
            }
        }
        Kind::CreateObject => {
            let value = text()?;
            if value != b"rename" && value != b"link" {
                return Err(SettingError::CreateObject(value.to_vec()));
            }
        }
        Kind::Comment => {
            let value = text()?;
            if value.is_empty() {
                return Err(refuse(SettingProblem::EmptyComment(name.to_vec())));
            }
            if value.contains(&b'\n') {
                return Err(refuse(SettingProblem::NewlineInComment(name.to_vec())));
            }
        }
        Kind::Level { pack } => {
            let level = int_of(entry, name)?;
            if !ZLIB_LEVELS.contains(&level) {
                return Err(if pack {
                    SettingError::PackLevel(level)
                } else {
                    SettingError::ZlibLevel(level)
                });
            }
        }
        Kind::Size { max } => {
            let size = size(entry, name)?;
            if let Some(max) = max
                && size > max
            {
                return Err(refuse(SettingProblem::TooBig {
                    name: name.to_vec(),
                    max,
                }));
            }
        }
        Kind::AutoSetupRebase => {
            let value = text()?;
            let modes: &[&[u8]] = &[b"never", b"local", b"remote", b"always"];
            if !modes.contains(&value) {
                return Err(refuse(SettingProblem::MalformedAutoSetupRebase));
            }
        }
        Kind::PushDefault => {
            let value = text()?;
            let modes: &[&[u8]] = &[
                b"nothing",
                b"matching",
                b"simple",
                b"upstream",
                b"tracking",
                b"current",
            ];
            if !modes.contains(&value) {
                return Err(refuse(SettingProblem::MalformedPushDefault(value.to_vec())));
            }
        }
        Kind::Fsync => fsync_warnings(text()?, warnings),
        Kind::FsyncMethod => {
            let value = text()?;
            let methods: &[&[u8]] = &[b"fsync", b"writeout-only", b"batch"];
            if !methods.contains(&value) {
                warnings.push(Warning::UnknownFsyncMethod(value.to_vec()));
            }
        }
        Kind::FsyncObjectFiles => {
            // git warns before it reads the value; Git for Windows 2.56.1
            // was seen not to (CI's oracle on Windows).
            if !cfg!(windows) {
                warnings.push(Warning::FsyncObjectFilesDeprecated);
            }
            bool_of(entry, name)?;
        }
        Kind::Negotiation => {
            let value = text()?;
            let algorithms: &[&[u8]] = &[b"consecutive", b"default", b"noop", b"skipping"];
            if !any_case(algorithms, value) {
                return Err(SettingError::NegotiationAlgorithm(value.to_vec()));
            }
        }
    }
    Ok(())
}

/// Parses `core.abbrev` into an optional minimum abbreviation length (`None`
/// for `false`/`no`/`off`/empty, `Some(7)` for `auto`, `Some(len)` otherwise).
fn parse_abbrev(item: &Loaded, name: &[u8]) -> Result<Option<usize>, SettingError> {
    let refuse = |problem| SettingError::Variable {
        problem,
        name: name.to_vec(),
        at: VariableSource::of(item),
    };
    let value = item.entry.value().ok_or_else(|| {
        refuse(SettingProblem::Entry(EntryProblem::MissingValue(
            name.to_vec(),
        )))
    })?;
    let false_word = value.is_empty()
        || [b"false".as_slice(), b"no", b"off"]
            .iter()
            .any(|w| w.eq_ignore_ascii_case(value));
    if false_word {
        return Ok(None);
    }
    if value.eq_ignore_ascii_case(b"auto") {
        return Ok(Some(7));
    }
    let length = i64::from(int_of(&item.entry, name)?);
    if length < MIN_ABBREV {
        return Err(refuse(SettingProblem::AbbrevOutOfRange(length)));
    }
    Ok(Some(usize::try_from(length).unwrap_or(usize::MAX)))
}

/// `entry.bool()`, naming `name` rather than `entry.name()` on error so a
/// NUL-cut key resolved to an earlier lowercase key reports the lowercase name.
fn bool_of(entry: &Entry, name: &[u8]) -> Result<bool, ValueError> {
    entry.bool().map_err(|err| value_with_name(err, name))
}

/// `entry.int()`, naming `name` rather than `entry.name()` on error.
fn int_of(entry: &Entry, name: &[u8]) -> Result<i32, ValueError> {
    entry.int().map_err(|err| value_with_name(err, name))
}

fn value_with_name(err: ValueError, name: &[u8]) -> ValueError {
    match err {
        ValueError::Bool { value, .. } => ValueError::Bool {
            name: name.to_vec(),
            value,
        },
        ValueError::Number {
            value,
            origin,
            reason,
            ..
        } => ValueError::Number {
            name: name.to_vec(),
            value,
            origin,
            reason,
        },
        other => other,
    }
}

/// The components `core.fsync` names; `none` is taken only as all that
/// is left of the value.
const FSYNC_COMPONENTS: &[&[u8]] = &[
    b"added",
    b"all",
    b"commit-graph",
    b"committed",
    b"derived-metadata",
    b"index",
    b"loose-object",
    b"objects",
    b"pack",
    b"pack-metadata",
    b"reference",
];

/// Warn about what git does not know in the `core.fsync` list `value`:
/// items split at commas, the blanks before each skipped, a `-` before
/// one removing it. An item names every component it is the start of; a
/// `-` with nothing after it stops the list.
fn fsync_warnings(value: &[u8], warnings: &mut Vec<Warning>) {
    let mut rest = value;
    loop {
        let blanks = rest.iter().take_while(|&&b| is_fsync_blank(b)).count();
        rest = &rest[blanks..];
        if rest.is_empty() || rest == b"none" {
            return;
        }
        let end = rest.iter().position(|&b| b == b',').unwrap_or(rest.len());
        let item = &rest[..end];
        rest = rest.get(end + 1..).unwrap_or_default();
        let name = match item.strip_prefix(b"-") {
            Some([]) => {
                warnings.push(Warning::InvalidFsync);
                return;
            }
            Some(name) => name,
            None => item,
        };
        if !name.is_empty() && !FSYNC_COMPONENTS.iter().any(|c| c.starts_with(name)) {
            warnings.push(Warning::UnknownFsyncComponent(name.to_vec()));
        }
    }
}

/// The blanks git skips before a `core.fsync` item: not every C blank,
/// as a vertical tab and a form feed are kept.
const fn is_fsync_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// The entry's value as git reads an unsigned size (`unsigned long`): a
/// number with an optional unit, refused when it has a `-` anywhere, and out
/// of range when it, the unit included, overflows 64 bits or fails
/// `fits_ulong`.
fn size(entry: &Entry, name: &[u8]) -> Result<u64, ValueError> {
    let refuse = |reason| ValueError::Number {
        name: name.to_vec(),
        value: entry.value().unwrap_or_default().to_vec(),
        origin: entry.origin().clone(),
        reason,
    };
    match entry.value() {
        Some(value) => grft_config::parse_uint(value)
            .and_then(|n| {
                if fits_ulong(n) {
                    Ok(n)
                } else {
                    Err(NumberReason::OutOfRange)
                }
            })
            .map_err(refuse),
        None => Err(refuse(NumberReason::InvalidUnit)),
    }
}

/// Whether `n` fits a C `unsigned long`, which git reads these sizes into:
/// 32 bits on Windows (LLP64), 64 elsewhere.
fn fits_ulong(n: u64) -> bool {
    !cfg!(windows) || u32::try_from(n).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read `config` as the config after setup, named `.git/config`, as
    /// for a command that uses the repository.
    fn read(config: &str) -> (Result<(), DiscoverError>, Vec<Warning>) {
        let (warnings, result) = check_config(config.as_bytes(), b".git/config", true);
        (result, warnings)
    }

    /// The `error:` lines and the `fatal:` message git 2.56.1 prints for
    /// `config`, as `rev-parse --git-dir` in a repository with it.
    fn refusal(config: &str) -> (Vec<String>, String) {
        let err = read(config).0.unwrap_err();
        (err.errors(), err.to_string())
    }

    // Every message below is git 2.56.1's, seen with
    //
    //     git init -q r && printf '<config>' >>r/.git/config &&
    //     git -C r rev-parse --git-dir

    #[test]
    fn values_of_the_wrong_type_are_refused() {
        assert_eq!(
            refusal("[core]\n\tfilemode = maybe\n"),
            (
                vec![],
                "bad boolean config value 'maybe' for 'core.filemode'".into()
            )
        );
        assert_eq!(
            refusal("[core]\n\tcompression = x\n"),
            (
                vec![],
                "bad numeric config value 'x' for 'core.compression' in file .git/config: invalid unit"
                    .into()
            )
        );
        assert_eq!(
            refusal("[core]\n\tloosecompression = 10\n").1,
            "bad zlib compression level 10"
        );
        assert_eq!(
            refusal("[pack]\n\tcompression = -2\n").1,
            "bad pack compression level -2"
        );
        assert_eq!(
            refusal("[pack]\n\tpacksizelimit = -1\n").1,
            "bad numeric config value '-1' for 'pack.packsizelimit' in file .git/config: invalid unit"
        );
        assert_eq!(
            refusal("[core]\n\tcreateobject = Rename\n").1,
            "invalid mode for object creation: Rename"
        );
        assert_eq!(
            refusal("[advice]\n\tStatusHints = maybe\n").1,
            "bad boolean config value 'maybe' for 'advice.statushints'"
        );
    }

    #[test]
    fn refused_variables_name_their_line() {
        let line =
            |name: &str| format!("bad config variable '{name}' in file '.git/config' at line 2");
        assert_eq!(
            refusal("[core]\n\teditor\n"),
            (
                vec!["missing value for 'core.editor'".into()],
                line("core.editor")
            )
        );
        assert_eq!(
            refusal("[core]\n\tabbrev = 3\n"),
            (
                vec!["abbrev length out of range: 3".into()],
                line("core.abbrev")
            )
        );
        assert_eq!(
            refusal("[core]\n\tcheckstat = maybe\n").0,
            ["invalid value for 'core.checkstat': 'maybe'"]
        );
        assert_eq!(
            refusal("[core]\n\tdisambiguate = maybe\n").0,
            ["unknown hint type for 'core.disambiguate': maybe"]
        );
        assert_eq!(
            refusal("[core]\n\tcommentchar =\n").0,
            ["core.commentchar must have at least one character"]
        );
        assert_eq!(
            refusal("[core]\n\tcommentstring = \"a\\nb\"\n").0,
            ["core.commentstring cannot contain newline"]
        );
        assert_eq!(
            refusal("[branch]\n\tautosetuprebase = Always\n").0,
            ["malformed value for branch.autosetuprebase"]
        );
        assert_eq!(
            refusal("[push]\n\tdefault = Current\n"),
            (
                vec![
                    "malformed value for push.default: Current".into(),
                    "must be one of nothing, matching, simple, upstream or current".into()
                ],
                line("push.default")
            )
        );
        assert_eq!(
            refusal("[index]\n\tmaxpathlen = 2147483648\n").0,
            ["value for 'index.maxpathlen' exceeds maximum of 2147483647"]
        );
    }

    #[test]
    fn values_git_accepts() {
        // Git for Windows reads sizes into a 32-bit `unsigned long`.
        let pack_size = if cfg!(windows) {
            "4294967295"
        } else {
            "99999999999"
        };
        let sizes = format!(
            "[color]\n\tadvice = Auto\n[pack]\n\tpacksizelimit = {pack_size}\n[index]\n\tmaxpathlen = 1k\n"
        );
        for config in [
            "[core]\n\tabbrev = auto\n\tabbrev = no\n\tabbrev =\n\tabbrev = 4\n",
            "[core]\n\tcheckstat = MINIMAL\n\tdisambiguate = Commit\n\tautocrlf = Input\n\tsafecrlf = WARN\n",
            "[core]\n\tcreateobject = link\n\tcommentchar = auto\n\tloosecompression = -1\n",
            "[core]\n\teol = maybe\n\tlogallrefupdates = maybe\n\tignorecase = -1\n",
            "[branch]\n\tautosetupmerge = inherit\n\tautosetuprebase = remote\n[push]\n\tdefault = tracking\n",
            &sizes,
            "[advice]\n\tnoSuchAdvice = maybe\n\tstatusAheadBehind = maybe\n",
        ] {
            let (result, warnings) = read(config);
            assert!(result.is_ok(), "{config:?}: {result:?}");
            assert_eq!(warnings, [], "{config:?}");
        }
    }

    #[test]
    fn the_last_core_bare_counts() {
        // Every source counts, an included one too: with `GIT_DIR=r/.git
        // GIT_IMPLICIT_WORK_TREE=0` and no `core.bare` in `r/.git/config`,
        // `git rev-parse --is-bare-repository` says `false` after `-c
        // core.bare=false`, or with it in `~/.gitconfig` or in a file the
        // repository's config includes.
        let file = |data: &[u8]| ConfigFile::Data(data.to_vec());
        let cx = IncludeContext::default();
        let last = |sources: &[(Scope, &[u8])]| {
            let mut reader = Reader::default();
            for (scope, data) in sources {
                reader.read(file(data), *scope, b"c");
            }
            reader.finish(false, &cx, &mut Vec::new()).unwrap().bare
        };
        assert_eq!(
            last(&[(Scope::Local, b"[core]\n\tbare = true\n\tbare = false\n")]),
            Some(false)
        );
        assert_eq!(
            last(&[
                (Scope::Local, b"[core]\n\tbare = true\n"),
                (Scope::Command, b"[core]\n\tbare = false\n"),
            ]),
            Some(false)
        );
        assert_eq!(
            last(&[(Scope::Global, b"[core]\n\tbare = false\n")]),
            Some(false)
        );
        assert_eq!(last(&[]), None);
    }

    /// What git 2.56.1 warns about for each value: `git -c
    /// core.fsync='<value>' rev-parse` in a repository.
    #[test]
    fn unknown_fsync_components_are_warned_about() {
        let warned = |value: &str| {
            let mut warnings = Vec::new();
            fsync_warnings(value.as_bytes(), &mut warnings);
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        let unknown = |name: &str| format!("ignoring unknown core.fsync component '{name}'");
        for quiet in [
            "a",
            "pa",
            "inde",
            "index,",
            ",index",
            "index,none",
            " none",
            "pack, index",
            "committed,-loose-object",
            ",,",
            "pack-",
        ] {
            assert_eq!(warned(quiet), Vec::<String>::new(), "{quiet:?}");
        }
        assert_eq!(warned("none,index"), [unknown("none")]);
        assert_eq!(warned("none,none"), [unknown("none")]);
        assert_eq!(warned("-none"), [unknown("none")]);
        assert_eq!(warned("NONE"), [unknown("NONE")]);
        assert_eq!(warned("pack ,index"), [unknown("pack ")]);
        assert_eq!(warned("- x"), [unknown(" x")]);
        assert_eq!(warned("x, -y"), [unknown("x"), unknown("y")]);
        assert_eq!(warned("pack,\x0bindex"), [unknown("\x0bindex")]);
        assert_eq!(warned("pack,\x0cindex"), [unknown("\x0cindex")]);
        assert_eq!(warned("-,x"), ["invalid value for variable core.fsync"]);
        assert_eq!(
            warned("x,-"),
            [unknown("x"), "invalid value for variable core.fsync".into()]
        );
    }

    #[test]
    fn fsync_settings_warn_and_go_on() {
        let (result, warnings) =
            read("[core]\n\tfsyncmethod = Batch\n\tfsyncobjectfiles\n\tfsync = x\n");
        assert!(result.is_ok());
        let warnings: Vec<_> = warnings.iter().map(ToString::to_string).collect();
        // Git for Windows does not warn that core.fsyncObjectFiles is
        // deprecated.
        let mut expected = vec![
            "ignoring unknown core.fsyncMethod value 'Batch'",
            "ignoring unknown core.fsync component 'x'",
        ];
        if !cfg!(windows) {
            expected.insert(
                1,
                "core.fsyncObjectFiles is deprecated; use core.fsync instead",
            );
        }
        assert_eq!(warnings, expected);
        let (result, warnings) = read("[core]\n\tfsyncobjectfiles = maybe\n");
        let deprecated: &[Warning] = if cfg!(windows) {
            &[]
        } else {
            &[Warning::FsyncObjectFilesDeprecated]
        };
        assert_eq!(warnings, deprecated);
        assert_eq!(
            result.unwrap_err().to_string(),
            "bad boolean config value 'maybe' for 'core.fsyncobjectfiles'"
        );
    }

    /// git 2.56.1, with `.git/config` a directory (`rm .git/config &&
    /// mkdir .git/config && git rev-parse`) or unreadable (`chmod 000
    /// .git/config`). Git for Windows, which cannot open a directory,
    /// says `Permission denied` for it.
    #[test]
    fn a_directory_is_warned_about_and_fails_after() {
        let cx = IncludeContext::default();
        let mut reader = Reader::default();
        let mut warnings = Vec::new();
        reader.read(ConfigFile::Directory, Scope::Local, b"config");
        assert_eq!(
            reader
                .finish(false, &cx, &mut warnings)
                .unwrap_err()
                .to_string(),
            "unknown error occurred while reading the configuration files"
        );
        assert_eq!(
            warnings[0].to_string(),
            // Windows opens no directory, and Git for Windows says so.
            if cfg!(windows) {
                "unable to access 'config': Permission denied"
            } else {
                "unable to access 'config': Is a directory"
            }
        );
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let mut reader = Reader::default();
        reader.read(ConfigFile::Unreadable(denied), Scope::Local, b".git/config");
        let err = reader.finish(false, &cx, &mut warnings).unwrap_err();
        assert_eq!(
            err.to_string(),
            "unable to access '.git/config': Permission denied"
        );
    }

    /// `rev-parse` with an argument: the last value of each setting, in
    /// git's order (`git -c core.multipackindex=maybe -c
    /// core.commitgraph=maybe rev-parse --git-dir` names
    /// `core.commitgraph`); without, none of them.
    #[test]
    fn a_command_using_the_repository_checks_more_settings() {
        let config = "[core]\n\tmultipackindex = maybe\n\tcommitgraph = maybe\n";
        assert!(check_config(config.as_bytes(), b"c", false).1.is_ok());
        assert_eq!(
            refusal(config).1,
            "bad boolean config value 'maybe' for 'core.commitgraph'"
        );
        assert!(
            read("[core]\n\tmultipackindex = maybe\n\tmultipackindex = true\n")
                .0
                .is_ok()
        );
        assert_eq!(
            refusal("[fetch]\n\tnegotiationAlgorithm = foo\n").1,
            "unknown fetch negotiation algorithm 'foo'"
        );
        assert!(
            read("[fetch]\n\tnegotiationAlgorithm = Skipping\n")
                .0
                .is_ok()
        );
        assert_eq!(
            refusal("[fetch]\n\tnegotiationAlgorithm\n").0,
            ["missing value for 'fetch.negotiationalgorithm'"]
        );
        assert_eq!(
            refusal("[core]\n\tdeltaBaseCacheLimit = -1\n").1,
            "bad numeric config value '-1' for 'core.deltabasecachelimit' in file .git/config: invalid unit"
        );
        assert_eq!(
            refusal("[index]\n\tversion = 99999999999\n").1,
            "bad numeric config value '99999999999' for 'index.version' in file .git/config: out of range"
        );
        assert!(
            read("[index]\n\tversion = 5\n[core]\n\tpackedgitlimit = 1k\n")
                .0
                .is_ok()
        );
    }

    /// git takes sizes as `unsigned long`. On Unix that is 64 bits: after
    ///
    /// ```text
    /// git init -q r && printf '[core]\n\tpackedGitLimit = 18446744073709551615\n' >>r/.git/config
    /// ```
    ///
    /// `git -C r rev-parse --git-dir` prints `.git`; one more is out of
    /// range, and `8589934592g` (2^63) is taken. Git for Windows'
    /// `unsigned long` is 32 bits, and grft follows it there (`fits_ulong`):
    /// `4294967295` is taken and `4294967296` is out of range.
    #[test]
    fn sizes_are_unsigned_longs() {
        let (taken, too_big): (&[&str], &[&str]) = if cfg!(windows) {
            (
                &["4294967295", "0xffffffff", "3g", "0x10k"],
                &["4294967296", "4g", "18446744073709551616", "17179869184g"],
            )
        } else {
            (
                &[
                    "9223372036854775808",
                    "18446744073709551615",
                    "8589934592g",
                    "0x10k",
                ],
                &["18446744073709551616", "17179869184g"],
            )
        };
        for key in ["core.packedGitLimit", "pack.packSizeLimit"] {
            let (section, name) = key.split_once('.').unwrap();
            let config = |value: &str| format!("[{section}]\n\t{name} = {value}\n");
            for value in taken {
                assert!(read(&config(value)).0.is_ok(), "{key} = {value}");
            }
            let lower = key.to_ascii_lowercase();
            let refused = |value: &str, reason: &str| {
                format!(
                    "bad numeric config value '{value}' for '{lower}' in file .git/config: {reason}"
                )
            };
            for value in too_big {
                assert_eq!(refusal(&config(value)).1, refused(value, "out of range"));
            }
            assert_eq!(
                refusal(&config("16777215t")).1,
                refused("16777215t", "invalid unit")
            );
        }
        let max = refusal("[index]\n\tmaxpathlen = 18446744073709551615\n");
        if cfg!(windows) {
            // Out of an `unsigned long` before it is above the maximum.
            assert_eq!(
                max.1,
                "bad numeric config value '18446744073709551615' for 'index.maxpathlen' in file .git/config: out of range"
            );
        } else {
            assert_eq!(
                max.0,
                ["value for 'index.maxpathlen' exceeds maximum of 2147483647"]
            );
        }
    }

    /// `git init -q r && printf '[core]\n\tuntrackedCache\n' >>r/.git/config
    /// && git -C r rev-parse --git-dir` (with no argument, nothing).
    #[test]
    fn untracked_cache_needs_a_value() {
        assert_eq!(
            refusal("[core]\n\tuntrackedCache\n"),
            (
                vec!["missing value for 'core.untrackedcache'".into()],
                "bad config variable 'core.untrackedcache' in file '.git/config' at line 2".into()
            )
        );
        assert!(
            check_config(b"[core]\n\tuntrackedCache\n", b"c", false)
                .1
                .is_ok()
        );
    }

    #[test]
    fn a_config_name_cut_at_a_nul_attaches_to_an_existing_lowercased_key() {
        // Existing then NUL-cut missing value for `core.editor`.
        assert_eq!(
            refusal("[core]\n\teditor = vim\n[core \"Editor\0\"]\n\ty\n"),
            (
                vec!["missing value for 'core.editor'".into()],
                "bad config variable 'core.editor' in file '.git/config' at line 4".into()
            )
        );
        // Existing in an earlier file then NUL-cut in a later file.
        let cx = IncludeContext::default();
        let mut reader = Reader::default();
        reader.read(
            ConfigFile::Data(b"[core]\n\teditor = vim\n".to_vec()),
            Scope::Global,
            b"global",
        );
        reader.read(
            ConfigFile::Data(b"[core \"Editor\0\"]\n\ty\n".to_vec()),
            Scope::Local,
            b".git/config",
        );
        let err = reader.finish(true, &cx, &mut Vec::new()).unwrap_err();
        assert_eq!(err.errors(), ["missing value for 'core.editor'"]);
        assert_eq!(
            err.to_string(),
            "bad config variable 'core.editor' in file '.git/config' at line 2"
        );

        // Existing then NUL-cut bad boolean for `core.autocrlf` names lowercase.
        assert_eq!(
            refusal("[core]\n\tautocrlf = false\n[core \"Autocrlf\0\"]\n\ty = notabool\n"),
            (
                vec![],
                "bad boolean config value 'notabool' for 'core.autocrlf'".into()
            )
        );
        // Existing then NUL-cut bad integer for `core.compression` names lowercase.
        assert_eq!(
            refusal("[core]\n\tcompression = 0\n[core \"Compression\0\"]\n\ty = notanint\n"),
            (
                vec![],
                "bad numeric config value 'notanint' for 'core.compression' in file .git/config: invalid unit".into()
            )
        );

        // NUL-cut without an existing lowercased key is ignored.
        for ok in [
            "[core \"Editor\0\"]\n\ty\n",
            "[core \"Autocrlf\0\"]\n\ty = notabool\n",
            "[core \"Autocrlf\0\"]\n\ty = notabool\n[core]\n\tautocrlf = false\n",
            "[core \"Editor\0\"]\n\ty = vim\n[core \"Editor\0\"]\n\tz\n",
            "[core]\n\teditor = vim\n[core \"Editor.x\0\"]\n\ty\n",
        ] {
            assert!(read(ok).0.is_ok(), "{ok:?}");
        }

        // NUL-before-normal does not poison the normal key; the normal entry still fails on its own line.
        assert_eq!(
            refusal("[core \"Editor\0\"]\n\ty = vim\n[core]\n\teditor\n"),
            (
                vec!["missing value for 'core.editor'".into()],
                "bad config variable 'core.editor' in file '.git/config' at line 4".into()
            )
        );

        // Lowercase NUL-cut already equals the lowercased key and is checked alone.
        assert_eq!(
            refusal("[core \"autocrlf\0\"]\n\ty = notabool\n"),
            (
                vec![],
                "bad boolean config value 'notabool' for 'core.autocrlf'".into()
            )
        );
        assert_eq!(
            refusal("[core \"editor\0\"]\n\ty\n"),
            (
                vec!["missing value for 'core.editor'".into()],
                "bad config variable 'core.editor' in file '.git/config' at line 2".into()
            )
        );

        // Repository keys and `core.bare` follow the same rule.
        assert_eq!(
            refusal("[core]\n\tcommitgraph = true\n[core \"CommitGraph\0\"]\n\ty = maybe\n"),
            (
                vec![],
                "bad boolean config value 'maybe' for 'core.commitgraph'".into()
            )
        );
        assert!(
            read(
                "[core]\n\tcommitgraph = true\n[core \"CommitGraph\0\"]\n\ty = maybe\n[core]\n\tcommitgraph = false\n"
            )
            .0
            .is_ok()
        );
        assert_eq!(
            refusal("[core]\n\tbare = false\n[core \"Bare\0\"]\n\ty = maybe\n"),
            (
                vec![],
                "bad boolean config value 'maybe' for 'core.bare'".into()
            )
        );
        let mut reader = Reader::default();
        reader.read(
            ConfigFile::Data(b"[core]\n\tbare = false\n[core \"Bare\0\"]\n\ty\n".to_vec()),
            Scope::Local,
            b".git/config",
        );
        assert_eq!(
            reader.finish(true, &cx, &mut Vec::new()).unwrap().bare,
            Some(true)
        );
    }
}
