//! Pretty commit formatting, date formatting, and ref decoration helpers
//! shared by `log` and `show`.

mod date;
mod decoration;
mod message;
mod user_format;

#[cfg(test)]
mod tests;

use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::object::{
    Commit,
    Identity,
};
use grft_core::odb::{
    Odb,
    OdbError,
};

pub use date::{
    Clock,
    DateMode,
    DateModeParse,
    civil_from_days,
    format_date,
    format_human_date,
    parse_date_mode,
};
pub use decoration::{
    Decoration,
    load_decorations,
};
use decoration::{
    DecorationStyle,
    write_decorations,
};
use message::write_indented_message;
pub use message::{
    commit_body,
    commit_subject,
    sanitized_subject,
};
use user_format::{
    Settings,
    expand_user_format,
};
pub use user_format::{
    Template,
    terminal_columns,
};

use crate::fatal_bytes;
use crate::rev_diag::format_odb_oid;

/// Built-in and user-specified commit pretty formats.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PrettyFormat {
    #[default]
    Medium,
    Oneline,
    Short,
    Full,
    Fuller,
    Reference,
    Raw,
    Format(Template),
    Tformat(Template),
}

impl PrettyFormat {
    /// Whether consecutive commits or enclosing tags are separated by a blank
    /// line (`\n`) in `log` and `show`.
    pub const fn uses_blank_separator(&self) -> bool {
        matches!(
            self,
            Self::Medium | Self::Short | Self::Full | Self::Fuller | Self::Raw | Self::Format(_)
        )
    }

    /// The parsed string of a user format.
    const fn template(&self) -> Option<&Template> {
        match self {
            Self::Format(template) | Self::Tformat(template) => Some(template),
            _ => None,
        }
    }

    /// Whether a user format shows ref names.
    pub fn needs_decorations(&self) -> bool {
        self.template().is_some_and(Template::needs_decorations)
    }
}

/// Result of parsing `--pretty=<value>` or `--format=<value>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrettyParse {
    Ok(PrettyFormat),
    NotImplemented,
    Invalid,
}

/// Parses `--pretty=<raw>` or `--format=<raw>`, for a terminal `columns`
/// wide.
pub fn parse_pretty(raw: &[u8], columns: i32) -> PrettyParse {
    if let Some(rest) = raw.strip_prefix(b"format:") {
        return PrettyParse::Ok(PrettyFormat::Format(Template::parse(rest, columns)));
    }
    if let Some(rest) = raw.strip_prefix(b"tformat:") {
        return PrettyParse::Ok(PrettyFormat::Tformat(Template::parse(rest, columns)));
    }
    match raw {
        b"" => PrettyParse::Ok(PrettyFormat::Tformat(Template::default())),
        b"medium" => PrettyParse::Ok(PrettyFormat::Medium),
        b"oneline" => PrettyParse::Ok(PrettyFormat::Oneline),
        b"short" => PrettyParse::Ok(PrettyFormat::Short),
        b"full" => PrettyParse::Ok(PrettyFormat::Full),
        b"fuller" => PrettyParse::Ok(PrettyFormat::Fuller),
        b"reference" => PrettyParse::Ok(PrettyFormat::Reference),
        b"raw" => PrettyParse::Ok(PrettyFormat::Raw),
        b"email" | b"mboxrd" => PrettyParse::NotImplemented,
        _ if raw.contains(&b'%') => {
            PrettyParse::Ok(PrettyFormat::Tformat(Template::parse(raw, columns)))
        }
        _ => PrettyParse::Invalid,
    }
}

/// Options controlling commit formatting.
#[derive(Debug, Clone, Default)]
pub struct FormatOptions {
    pub pretty: PrettyFormat,
    /// Explicit `--date=<mode>` override (`None` selects `Default` for standard
    /// formats and `Short` for `reference`).
    pub date_mode: Option<DateMode>,
    pub abbrev_len: Option<usize>,
    pub abbrev_commit: bool,
    pub no_abbrev: bool,
    pub parents: bool,
    pub clock: Clock,
}

impl FormatOptions {
    /// The first option or placeholder that grft cannot honour, as it was
    /// asked for: checked before anything is printed.
    pub fn refused(&self) -> Option<Vec<u8>> {
        let local_is_utc = self.clock.local_is_utc;
        if self.date_mode == Some(DateMode::Human) && !local_is_utc {
            return Some(b"--date=human".to_vec());
        }
        self.pretty
            .template()
            .and_then(|template| template.refused(local_is_utc))
            .map(|name| [b"--format=", name.as_slice()].concat())
    }

    /// Minimum abbreviation length for abbreviated fields (`Merge:`, `%h`,
    /// `%t`, `%p`, `reference`), or `None` when `--no-abbrev` or
    /// `core.abbrev=no` applies.
    pub fn abbrev(&self, repo_abbrev: Option<usize>) -> Option<usize> {
        if self.no_abbrev {
            None
        } else {
            self.abbrev_len.or(repo_abbrev)
        }
    }

    /// Minimum abbreviation length for header commit OIDs (`commit <oid>`,
    /// `oneline`, `--parents`).
    pub fn commit_abbrev(&self, repo_abbrev: Option<usize>) -> Option<usize> {
        if self.abbrev_commit {
            self.abbrev(repo_abbrev)
        } else {
            None
        }
    }

    /// Effective date mode for commit/tag headers and `%ad`/`%cd`.
    pub fn effective_date_mode(&self) -> DateMode {
        self.date_mode.unwrap_or(match self.pretty {
            PrettyFormat::Reference => DateMode::Short,
            _ => DateMode::Default,
        })
    }
}

/// Commit data and metadata passed to [`format_commit`].
pub struct CommitView<'a> {
    pub oid: &'a ObjectId,
    pub commit: &'a Commit<'a>,
    pub boundary: bool,
    pub decorations: &'a [Decoration],
    /// The name the walk came from (`%S`), or `None` when it named none.
    pub source: Option<&'a [u8]>,
    /// Whether a left tip of `a...b` reaches the commit (`%m`).
    pub left: bool,
    /// The parents the commit object names, where `commit` has those of
    /// history instead: the raw format shows the object's.
    pub written_parents: Option<&'a [ObjectId]>,
}

/// Why a commit could not be formatted.
#[derive(Debug)]
pub enum FormatError {
    /// Reading from the object database failed.
    Odb(OdbError),
    /// `%C(always,<name>)` names no color.
    InvalidColor(Vec<u8>),
    /// An object to be shown could not be read.
    Object(String),
}

impl From<OdbError> for FormatError {
    fn from(err: OdbError) -> Self {
        Self::Odb(err)
    }
}

impl FormatError {
    /// Writes git's lines for the failure and returns [`crate::FATAL`].
    pub fn report(&self, stderr: &mut dyn Write) -> u8 {
        match self {
            Self::Odb(err) => fatal_bytes(stderr, err.to_string().as_bytes()),
            Self::Object(msg) => fatal_bytes(stderr, msg.as_bytes()),
            Self::InvalidColor(name) => {
                let msg = [b"invalid color value: ", name.as_slice()].concat();
                let _ = stderr.write_all(&grft_core::repo::report_line("error", &msg));
                fatal_bytes(stderr, b"unable to parse --pretty format")
            }
        }
    }
}

/// Formats a commit according to `opts` into `out`.
///
/// # Errors
///
/// Returns [`FormatError`] if abbreviating an object ID fails while reading
/// from `odb`, or a user format names no color where it must.
pub fn format_commit(
    odb: &Odb,
    repo_abbrev: Option<usize>,
    view: &CommitView<'_>,
    opts: &FormatOptions,
    out: &mut Vec<u8>,
) -> Result<(), FormatError> {
    let oid = view.oid;
    let commit = view.commit;
    let boundary = view.boundary;
    let decorations = view.decorations;
    let abbrev = opts.abbrev(repo_abbrev);
    let commit_abbrev = opts.commit_abbrev(repo_abbrev);
    let date_mode = opts.effective_date_mode();
    let now = opts.clock.now;
    let settings = Settings {
        abbrev,
        date_mode,
        now,
    };

    match &opts.pretty {
        PrettyFormat::Medium => {
            write_commit_header_line(
                odb,
                oid,
                &commit.parents,
                boundary,
                decorations,
                commit_abbrev,
                opts.parents,
                out,
            )?;
            write_merge_line(odb, &commit.parents, abbrev, out)?;
            write_identity_line(b"Author: ", &commit.author, out);
            write_date_line(b"Date:   ", &commit.author, date_mode, now, out);
            write_indented_message(commit.message, false, out);
        }
        PrettyFormat::Short => {
            write_commit_header_line(
                odb,
                oid,
                &commit.parents,
                boundary,
                decorations,
                commit_abbrev,
                opts.parents,
                out,
            )?;
            write_merge_line(odb, &commit.parents, abbrev, out)?;
            write_identity_line(b"Author: ", &commit.author, out);
            write_indented_message(commit.message, true, out);
        }
        PrettyFormat::Full => {
            write_commit_header_line(
                odb,
                oid,
                &commit.parents,
                boundary,
                decorations,
                commit_abbrev,
                opts.parents,
                out,
            )?;
            write_merge_line(odb, &commit.parents, abbrev, out)?;
            write_identity_line(b"Author: ", &commit.author, out);
            write_identity_line(b"Commit: ", &commit.committer, out);
            write_indented_message(commit.message, false, out);
        }
        PrettyFormat::Fuller => {
            write_commit_header_line(
                odb,
                oid,
                &commit.parents,
                boundary,
                decorations,
                commit_abbrev,
                opts.parents,
                out,
            )?;
            write_merge_line(odb, &commit.parents, abbrev, out)?;
            write_identity_line(b"Author:     ", &commit.author, out);
            write_date_line(b"AuthorDate: ", &commit.author, date_mode, now, out);
            write_identity_line(b"Commit:     ", &commit.committer, out);
            write_date_line(b"CommitDate: ", &commit.committer, date_mode, now, out);
            write_indented_message(commit.message, false, out);
        }
        PrettyFormat::Raw => {
            write_commit_header_line(
                odb,
                oid,
                &commit.parents,
                boundary,
                decorations,
                commit_abbrev,
                opts.parents,
                out,
            )?;
            out.extend_from_slice(b"tree ");
            out.extend_from_slice(commit.tree.to_string().as_bytes());
            out.push(b'\n');
            for parent in view.written_parents.unwrap_or(&commit.parents) {
                out.extend_from_slice(b"parent ");
                out.extend_from_slice(parent.to_string().as_bytes());
                out.push(b'\n');
            }
            write_raw_identity(b"author ", &commit.author, out);
            write_raw_identity(b"committer ", &commit.committer, out);
            if let Some(enc) = commit.encoding {
                out.extend_from_slice(b"encoding ");
                out.extend_from_slice(enc);
                out.push(b'\n');
            }
            for (name, val) in &commit.extra_headers {
                out.extend_from_slice(name);
                out.push(b' ');
                for (line_idx, line) in val.split(|&b| b == b'\n').enumerate() {
                    if line_idx > 0 {
                        out.extend_from_slice(b"\n ");
                    }
                    out.extend_from_slice(line);
                }
                out.push(b'\n');
            }
            write_indented_message(commit.message, false, out);
        }
        PrettyFormat::Oneline => {
            if boundary {
                out.extend_from_slice(b"- ");
            }
            let oid_str = format_odb_oid(odb, oid, commit_abbrev)?;
            out.extend_from_slice(oid_str.as_bytes());
            if opts.parents {
                for parent in &commit.parents {
                    out.push(b' ');
                    let p_str = format_odb_oid(odb, parent, commit_abbrev)?;
                    out.extend_from_slice(p_str.as_bytes());
                }
            }
            write_decorations(decorations, false, &DecorationStyle::default(), out);
            out.push(b' ');
            out.extend_from_slice(&commit_subject(commit.message));
            out.push(b'\n');
        }
        PrettyFormat::Reference => {
            let oid_str = format_odb_oid(odb, oid, abbrev)?;
            out.extend_from_slice(oid_str.as_bytes());
            out.extend_from_slice(b" (");
            out.extend_from_slice(&commit_subject(commit.message));
            out.extend_from_slice(b", ");
            out.extend_from_slice(&format_date(
                commit.author.timestamp,
                commit.author.tz_offset,
                date_mode,
                now,
            ));
            out.extend_from_slice(b")\n");
        }
        PrettyFormat::Format(template) => {
            expand_user_format(odb, view, settings, template, out)?;
        }
        PrettyFormat::Tformat(template) => {
            if !template.is_empty() {
                expand_user_format(odb, view, settings, template, out)?;
                out.push(b'\n');
            }
        }
    }

    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "renders the commit header line from precomputed options and decorations"
)]
fn write_commit_header_line(
    odb: &Odb,
    oid: &ObjectId,
    parents: &[ObjectId],
    boundary: bool,
    decorations: &[Decoration],
    commit_abbrev: Option<usize>,
    show_parents: bool,
    out: &mut Vec<u8>,
) -> Result<(), OdbError> {
    out.extend_from_slice(b"commit ");
    if boundary {
        out.extend_from_slice(b"- ");
    }
    let oid_str = format_odb_oid(odb, oid, commit_abbrev)?;
    out.extend_from_slice(oid_str.as_bytes());
    if show_parents {
        for parent in parents {
            out.push(b' ');
            let p_str = format_odb_oid(odb, parent, commit_abbrev)?;
            out.extend_from_slice(p_str.as_bytes());
        }
    }
    write_decorations(decorations, false, &DecorationStyle::default(), out);
    out.push(b'\n');
    Ok(())
}

fn write_merge_line(
    odb: &Odb,
    parents: &[ObjectId],
    abbrev: Option<usize>,
    out: &mut Vec<u8>,
) -> Result<(), OdbError> {
    if parents.len() < 2 {
        return Ok(());
    }
    out.extend_from_slice(b"Merge:");
    for parent in parents {
        out.push(b' ');
        let p_str = format_odb_oid(odb, parent, abbrev)?;
        out.extend_from_slice(p_str.as_bytes());
    }
    out.push(b'\n');
    Ok(())
}

/// Writes `<prefix><name> <<email>>\n`.
pub fn write_identity_line(prefix: &[u8], ident: &Identity<'_>, out: &mut Vec<u8>) {
    out.extend_from_slice(prefix);
    out.extend_from_slice(ident.name);
    out.extend_from_slice(b" <");
    out.extend_from_slice(ident.email);
    out.extend_from_slice(b">\n");
}

/// Writes `<prefix><formatted-date>\n`.
pub fn write_date_line(
    prefix: &[u8],
    ident: &Identity<'_>,
    mode: DateMode,
    now: i64,
    out: &mut Vec<u8>,
) {
    out.extend_from_slice(prefix);
    out.extend_from_slice(&format_date(ident.timestamp, ident.tz_offset, mode, now));
    out.push(b'\n');
}

fn write_raw_identity(prefix: &[u8], ident: &Identity<'_>, out: &mut Vec<u8>) {
    out.extend_from_slice(prefix);
    out.extend_from_slice(ident.name);
    out.extend_from_slice(b" <");
    out.extend_from_slice(ident.email);
    out.extend_from_slice(b"> ");
    out.extend_from_slice(ident.timestamp.to_string().as_bytes());
    out.push(b' ');
    out.extend_from_slice(ident.tz_offset);
    out.push(b'\n');
}

/// Emits `fatal: unrecognized argument: <arg>` and returns [`crate::FATAL`].
pub fn unrecognized_argument_fatal(arg: &[u8], stderr: &mut dyn Write) -> u8 {
    fatal_bytes(stderr, &[b"unrecognized argument: ", arg].concat())
}
