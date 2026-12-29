//! Pretty commit formatting, date formatting, and ref decoration helpers
//! shared by `log` and `show`.

use std::collections::HashMap;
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
use grft_core::refs::{
    RefStore,
    RefTarget,
};

use crate::rev_diag::format_odb_oid;
use crate::{
    fatal_bytes,
    peel_tag,
};

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Supported `--date=<mode>` date formatting modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateMode {
    /// Git's default date format: `Mon Jan 1 05:06:07 2024 +0200`.
    #[default]
    Default,
    /// ISO 8601-like format: `2024-01-01 05:06:07 +0200`.
    Iso,
    /// Strict ISO 8601 format: `2024-01-01T05:06:07+02:00` (or `Z` for UTC).
    IsoStrict,
    /// Date only: `2024-01-01`.
    Short,
    /// Unix epoch seconds: `1704078367`.
    Unix,
    /// Raw git timestamp and timezone: `1704078367 +0200`.
    Raw,
    /// RFC 2822 format: `Mon, 1 Jan 2024 05:06:07 +0200`.
    Rfc,
}

/// Result of parsing a `--date=<mode>` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateModeParse {
    Ok(DateMode),
    NotImplemented,
    Unknown,
}

/// Parses `--date=<mode>` into a [`DateModeParse`].
pub fn parse_date_mode(raw: &[u8]) -> DateModeParse {
    match raw {
        b"default" => DateModeParse::Ok(DateMode::Default),
        b"iso" | b"iso8601" => DateModeParse::Ok(DateMode::Iso),
        b"iso-strict" | b"iso8601-strict" => DateModeParse::Ok(DateMode::IsoStrict),
        b"short" => DateModeParse::Ok(DateMode::Short),
        b"unix" => DateModeParse::Ok(DateMode::Unix),
        b"raw" => DateModeParse::Ok(DateMode::Raw),
        b"rfc" | b"rfc2822" => DateModeParse::Ok(DateMode::Rfc),
        b"local"
        | b"relative"
        | b"human"
        | b"default-local"
        | b"iso-local"
        | b"iso8601-local"
        | b"iso-strict-local"
        | b"iso8601-strict-local"
        | b"short-local"
        | b"rfc-local"
        | b"rfc2822-local"
        | b"raw-local"
        | b"unix-local" => DateModeParse::NotImplemented,
        _ if raw.starts_with(b"auto:")
            || raw.starts_with(b"format:")
            || raw.starts_with(b"format-local:") =>
        {
            DateModeParse::NotImplemented
        }
        _ => DateModeParse::Unknown,
    }
}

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
    Format(Vec<u8>),
    Tformat(Vec<u8>),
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

    /// Whether custom placeholders `%d` or `%D` appear in a user format string.
    pub fn needs_decorations(&self) -> bool {
        match self {
            Self::Format(fmt) | Self::Tformat(fmt) => {
                fmt.windows(2).any(|w| w == b"%d" || w == b"%D")
            }
            _ => false,
        }
    }
}

/// Result of parsing `--pretty=<value>` or `--format=<value>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrettyParse {
    Ok(PrettyFormat),
    NotImplemented,
    Invalid,
}

/// Parses `--pretty=<raw>` or `--format=<raw>`.
pub fn parse_pretty(raw: &[u8]) -> PrettyParse {
    if let Some(rest) = raw.strip_prefix(b"format:") {
        return PrettyParse::Ok(PrettyFormat::Format(rest.to_vec()));
    }
    if let Some(rest) = raw.strip_prefix(b"tformat:") {
        return PrettyParse::Ok(PrettyFormat::Tformat(rest.to_vec()));
    }
    match raw {
        b"" => PrettyParse::Ok(PrettyFormat::Tformat(Vec::new())),
        b"medium" => PrettyParse::Ok(PrettyFormat::Medium),
        b"oneline" => PrettyParse::Ok(PrettyFormat::Oneline),
        b"short" => PrettyParse::Ok(PrettyFormat::Short),
        b"full" => PrettyParse::Ok(PrettyFormat::Full),
        b"fuller" => PrettyParse::Ok(PrettyFormat::Fuller),
        b"reference" => PrettyParse::Ok(PrettyFormat::Reference),
        b"raw" => PrettyParse::Ok(PrettyFormat::Raw),
        b"email" | b"mboxrd" => PrettyParse::NotImplemented,
        _ if raw.contains(&b'%') => PrettyParse::Ok(PrettyFormat::Tformat(raw.to_vec())),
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
}

impl FormatOptions {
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

/// Kind of ref decoration attached to a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecorationKind {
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

/// Loads commit decorations from `store` and `odb` mapped by target OID.
pub fn load_decorations(
    store: &RefStore,
    odb: &Odb,
) -> Result<HashMap<ObjectId, Vec<Decoration>>, String> {
    let mut map: HashMap<ObjectId, Vec<Decoration>> = HashMap::new();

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

/// Appends ` (<decorations>)` (when `with_parens`) or `<decorations>` to `out`.
fn write_decorations(
    decorations: &[Decoration],
    full_names: bool,
    with_parens: bool,
    out: &mut Vec<u8>,
) {
    if decorations.is_empty() {
        return;
    }
    if with_parens {
        out.extend_from_slice(b" (");
    }
    for (idx, dec) in decorations.iter().enumerate() {
        if idx > 0 {
            out.extend_from_slice(b", ");
        }
        let name = if full_names {
            &dec.full_name
        } else {
            &dec.short_name
        };
        match dec.kind {
            DecorationKind::Head => out.extend_from_slice(b"HEAD"),
            DecorationKind::HeadBranch => {
                out.extend_from_slice(b"HEAD -> ");
                out.extend_from_slice(name);
            }
            DecorationKind::Tag => {
                out.extend_from_slice(b"tag: ");
                out.extend_from_slice(name);
            }
            DecorationKind::Branch | DecorationKind::Remote | DecorationKind::Other => {
                out.extend_from_slice(name);
            }
        }
    }
    if with_parens {
        out.push(b')');
    }
}

/// Commit data and metadata passed to [`format_commit`].
pub struct CommitView<'a> {
    pub oid: &'a ObjectId,
    pub commit: &'a Commit<'a>,
    pub boundary: bool,
    pub decorations: &'a [Decoration],
}

/// Formats a commit according to `opts` into `out`.
///
/// # Errors
///
/// Returns [`OdbError`] if abbreviating an object ID fails while reading from `odb`.
pub fn format_commit(
    odb: &Odb,
    repo_abbrev: Option<usize>,
    view: &CommitView<'_>,
    opts: &FormatOptions,
    out: &mut Vec<u8>,
) -> Result<(), OdbError> {
    let oid = view.oid;
    let commit = view.commit;
    let boundary = view.boundary;
    let decorations = view.decorations;
    let abbrev = opts.abbrev(repo_abbrev);
    let commit_abbrev = opts.commit_abbrev(repo_abbrev);
    let date_mode = opts.effective_date_mode();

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
            write_date_line(b"Date:   ", &commit.author, date_mode, out);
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
            write_date_line(b"AuthorDate: ", &commit.author, date_mode, out);
            write_identity_line(b"Commit:     ", &commit.committer, out);
            write_date_line(b"CommitDate: ", &commit.committer, date_mode, out);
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
            for parent in &commit.parents {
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
            write_decorations(decorations, false, true, out);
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
            ));
            out.extend_from_slice(b")\n");
        }
        PrettyFormat::Format(fmt) => {
            expand_user_format(odb, oid, commit, decorations, abbrev, date_mode, fmt, out)?;
        }
        PrettyFormat::Tformat(fmt) => {
            if !fmt.is_empty() {
                expand_user_format(odb, oid, commit, decorations, abbrev, date_mode, fmt, out)?;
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
    write_decorations(decorations, false, true, out);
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
pub fn write_date_line(prefix: &[u8], ident: &Identity<'_>, mode: DateMode, out: &mut Vec<u8>) {
    out.extend_from_slice(prefix);
    out.extend_from_slice(&format_date(ident.timestamp, ident.tz_offset, mode));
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

fn is_blank_line(line: &[u8]) -> bool {
    line.iter().all(|&b| matches!(b, b' ' | b'\t' | b'\r'))
}

fn trimmed_message_lines(message: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = message
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .collect();
    while lines.first().is_some_and(|l| is_blank_line(l)) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| is_blank_line(l)) {
        lines.pop();
    }
    lines
}

fn write_indented_message(message: &[u8], first_paragraph_only: bool, out: &mut Vec<u8>) {
    let lines = trimmed_message_lines(message);
    if lines.is_empty() {
        return;
    }
    out.push(b'\n');
    for line in lines {
        if is_blank_line(line) {
            if first_paragraph_only {
                break;
            }
            out.extend_from_slice(b"    \n");
        } else {
            out.extend_from_slice(b"    ");
            out.extend_from_slice(line);
            out.push(b'\n');
        }
    }
}

/// Extracts the unwrapped first paragraph (`%s` / `oneline` subject) from a
/// commit message.
pub fn commit_subject(message: &[u8]) -> Vec<u8> {
    let lines = trimmed_message_lines(message);
    let mut subject = Vec::new();
    for line in lines {
        if is_blank_line(line) {
            break;
        }
        if !subject.is_empty() {
            subject.push(b' ');
        }
        subject.extend_from_slice(line);
    }
    subject
}

/// Extracts the commit message body after the first paragraph (`%b`).
pub fn commit_body(message: &[u8]) -> Vec<u8> {
    let raw_lines: Vec<&[u8]> = message.split(|&b| b == b'\n').collect();
    let mut i = 0usize;
    while i < raw_lines.len() && is_blank_line(raw_lines[i]) {
        i += 1;
    }
    while i < raw_lines.len() && !is_blank_line(raw_lines[i]) {
        i += 1;
    }
    while i < raw_lines.len() && is_blank_line(raw_lines[i]) {
        i += 1;
    }
    let mut end = raw_lines.len();
    while end > i && is_blank_line(raw_lines[end - 1]) {
        end -= 1;
    }
    if i >= end {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (idx, line) in raw_lines[i..end].iter().enumerate() {
        if idx > 0 {
            out.push(b'\n');
        }
        let cleaned = line.strip_suffix(b"\r").unwrap_or(line);
        if !is_blank_line(cleaned) {
            out.extend_from_slice(cleaned);
        }
    }
    if end < raw_lines.len() {
        out.push(b'\n');
    }
    out
}

#[expect(
    clippy::too_many_arguments,
    reason = "expands user format placeholders over a commit's parsed fields"
)]
fn expand_user_format(
    odb: &Odb,
    oid: &ObjectId,
    commit: &Commit<'_>,
    decorations: &[Decoration],
    abbrev: Option<usize>,
    date_mode: DateMode,
    fmt: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), OdbError> {
    let mut i = 0usize;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            let start = i;
            while i < fmt.len() && fmt[i] != b'%' {
                i += 1;
            }
            out.extend_from_slice(&fmt[start..i]);
            continue;
        }
        if i + 1 >= fmt.len() {
            out.push(b'%');
            break;
        }
        match fmt[i + 1] {
            b'%' => {
                out.push(b'%');
                i += 2;
            }
            b'n' => {
                out.push(b'\n');
                i += 2;
            }
            b'H' => {
                out.extend_from_slice(oid.to_string().as_bytes());
                i += 2;
            }
            b'h' => {
                let s = format_odb_oid(odb, oid, abbrev)?;
                out.extend_from_slice(s.as_bytes());
                i += 2;
            }
            b'T' => {
                out.extend_from_slice(commit.tree.to_string().as_bytes());
                i += 2;
            }
            b't' => {
                let s = format_odb_oid(odb, &commit.tree, abbrev)?;
                out.extend_from_slice(s.as_bytes());
                i += 2;
            }
            b'P' => {
                for (idx, p) in commit.parents.iter().enumerate() {
                    if idx > 0 {
                        out.push(b' ');
                    }
                    out.extend_from_slice(p.to_string().as_bytes());
                }
                i += 2;
            }
            b'p' => {
                for (idx, p) in commit.parents.iter().enumerate() {
                    if idx > 0 {
                        out.push(b' ');
                    }
                    let s = format_odb_oid(odb, p, abbrev)?;
                    out.extend_from_slice(s.as_bytes());
                }
                i += 2;
            }
            b's' => {
                out.extend_from_slice(&commit_subject(commit.message));
                i += 2;
            }
            b'b' => {
                out.extend_from_slice(&commit_body(commit.message));
                i += 2;
            }
            b'B' => {
                out.extend_from_slice(commit.message);
                i += 2;
            }
            b'd' => {
                write_decorations(decorations, false, true, out);
                i += 2;
            }
            b'D' => {
                write_decorations(decorations, false, false, out);
                i += 2;
            }
            b'x' => {
                if let Some(byte) = fmt.get(i + 2..i + 4).and_then(parse_hex_byte) {
                    out.push(byte);
                    i += 4;
                } else {
                    out.extend_from_slice(b"%x");
                    i += 2;
                }
            }
            b'a' => {
                if expand_ident_placeholder(&commit.author, fmt.get(i + 2).copied(), date_mode, out)
                {
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'c' => {
                if expand_ident_placeholder(
                    &commit.committer,
                    fmt.get(i + 2).copied(),
                    date_mode,
                    out,
                ) {
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            _ => {
                out.push(b'%');
                i += 1;
            }
        }
    }
    Ok(())
}

fn expand_ident_placeholder(
    ident: &Identity<'_>,
    kind: Option<u8>,
    date_mode: DateMode,
    out: &mut Vec<u8>,
) -> bool {
    match kind {
        Some(b'n') => out.extend_from_slice(ident.name),
        Some(b'e') => out.extend_from_slice(ident.email),
        Some(b'd') => {
            out.extend_from_slice(&format_date(ident.timestamp, ident.tz_offset, date_mode))
        }
        Some(b't') => out.extend_from_slice(ident.timestamp.to_string().as_bytes()),
        Some(b'i') => {
            out.extend_from_slice(&format_date(
                ident.timestamp,
                ident.tz_offset,
                DateMode::Iso,
            ));
        }
        Some(b'I') => {
            out.extend_from_slice(&format_date(
                ident.timestamp,
                ident.tz_offset,
                DateMode::IsoStrict,
            ));
        }
        _ => return false,
    }
    true
}

fn parse_hex_byte(pair: &[u8]) -> Option<u8> {
    if pair.len() != 2 {
        return None;
    }
    let hi = hex_nibble(pair[0])?;
    let lo = hex_nibble(pair[1])?;
    Some((hi << 4) | lo)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Formats a Unix timestamp and 5-byte `[+-]HHMM` timezone offset according to `mode`.
pub fn format_date(timestamp: i64, tz_offset: &[u8], mode: DateMode) -> Vec<u8> {
    let offset_secs = parse_tz_offset_secs(tz_offset);
    match mode {
        DateMode::Unix => timestamp.to_string().into_bytes(),
        DateMode::Raw => format!("{timestamp} {}", format_tz_hhmm(offset_secs)).into_bytes(),
        DateMode::Default
        | DateMode::Iso
        | DateMode::IsoStrict
        | DateMode::Short
        | DateMode::Rfc => {
            let local_ts = timestamp.saturating_add(offset_secs);
            let days = local_ts.div_euclid(86_400);
            let secs_of_day = local_ts.rem_euclid(86_400);
            let (year, month, day) = civil_from_days(days);
            let weekday_idx = usize::try_from((days + 4).rem_euclid(7)).unwrap_or(0);
            let weekday = WEEKDAYS[weekday_idx];
            let month_name = MONTHS[usize::try_from(month.saturating_sub(1))
                .unwrap_or(0)
                .min(11)];
            let hour = secs_of_day / 3600;
            let min = (secs_of_day % 3600) / 60;
            let sec = secs_of_day % 60;
            let tz_str = format_tz_hhmm(offset_secs);

            match mode {
                DateMode::Default => format!(
                    "{weekday} {month_name} {day} {hour:02}:{min:02}:{sec:02} {year} {tz_str}"
                )
                .into_bytes(),
                DateMode::Iso => {
                    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02} {tz_str}")
                        .into_bytes()
                }
                DateMode::IsoStrict => {
                    if offset_secs == 0 {
                        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
                            .into_bytes()
                    } else {
                        let sign = if offset_secs < 0 { '-' } else { '+' };
                        let abs_mins = offset_secs.abs() / 60;
                        let hh = abs_mins / 60;
                        let mm = abs_mins % 60;
                        format!(
                            "{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}{sign}{hh:02}:{mm:02}"
                        )
                        .into_bytes()
                    }
                }
                DateMode::Short => format!("{year:04}-{month:02}-{day:02}").into_bytes(),
                DateMode::Rfc => format!(
                    "{weekday}, {day} {month_name} {year} {hour:02}:{min:02}:{sec:02} {tz_str}"
                )
                .into_bytes(),
                DateMode::Unix | DateMode::Raw => unreachable!(),
            }
        }
    }
}

fn format_tz_hhmm(offset_secs: i64) -> String {
    if offset_secs == 0 {
        return "+0000".to_owned();
    }
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs_mins = offset_secs.abs() / 60;
    let hh = abs_mins / 60;
    let mm = abs_mins % 60;
    format!("{sign}{hh:02}{mm:02}")
}

fn parse_tz_offset_secs(tz: &[u8]) -> i64 {
    if tz.len() != 5 || !matches!(tz[0], b'+' | b'-') || !tz[1..].iter().all(u8::is_ascii_digit) {
        return 0;
    }
    let hh = i64::from((tz[1] - b'0') * 10 + (tz[2] - b'0'));
    let mm = i64::from((tz[3] - b'0') * 10 + (tz[4] - b'0'));
    let mag = (hh * 60 + mm) * 60;
    if tz[0] == b'-' { -mag } else { mag }
}

/// Howard Hinnant's `civil_from_days` algorithm (days since `1970-01-01`).
pub fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// Emits `fatal: unrecognized argument: <arg>` and returns [`crate::FATAL`].
pub fn unrecognized_argument_fatal(arg: &[u8], stderr: &mut dyn Write) -> u8 {
    fatal_bytes(stderr, &[b"unrecognized argument: ", arg].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_formatting_matches_git_across_modes_and_timezones() {
        let ts = 1_704_078_367; // 2024-01-01 03:06:07 UTC
        let tz = b"+0200";
        assert_eq!(
            format_date(ts, tz, DateMode::Default),
            b"Mon Jan 1 05:06:07 2024 +0200"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::Iso),
            b"2024-01-01 05:06:07 +0200"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::IsoStrict),
            b"2024-01-01T05:06:07+02:00"
        );
        assert_eq!(format_date(ts, tz, DateMode::Short), b"2024-01-01");
        assert_eq!(format_date(ts, tz, DateMode::Unix), b"1704078367");
        assert_eq!(format_date(ts, tz, DateMode::Raw), b"1704078367 +0200");
        assert_eq!(
            format_date(ts, tz, DateMode::Rfc),
            b"Mon, 1 Jan 2024 05:06:07 +0200"
        );

        // Negative timezone crossing midnight backward into previous year.
        assert_eq!(
            format_date(ts, b"-0330", DateMode::Iso),
            b"2023-12-31 23:36:07 -0330"
        );
        assert_eq!(
            format_date(ts, b"-0330", DateMode::Default),
            b"Sun Dec 31 23:36:07 2023 -0330"
        );

        // Zero offset uses 'Z' in iso-strict.
        assert_eq!(
            format_date(951_782_400, b"+0000", DateMode::IsoStrict),
            b"2000-02-29T00:00:00Z"
        );
        assert_eq!(
            format_date(951_782_400, b"+0000", DateMode::Default),
            b"Tue Feb 29 00:00:00 2000 +0000"
        );
    }

    #[test]
    fn date_formatting_handles_epoch_and_pre_1970_timestamps() {
        assert_eq!(
            format_date(0, b"+0000", DateMode::IsoStrict),
            b"1970-01-01T00:00:00Z"
        );
        assert_eq!(
            format_date(-1, b"+0000", DateMode::Iso),
            b"1969-12-31 23:59:59 +0000"
        );
        assert_eq!(
            format_date(-86_400, b"+0000", DateMode::Default),
            b"Wed Dec 31 00:00:00 1969 +0000"
        );
    }

    #[test]
    fn date_formatting_normalizes_negative_zero_timezone() {
        let ts = 1_704_078_367; // 2024-01-01 03:06:07 UTC
        let tz = b"-0000";
        assert_eq!(
            format_date(ts, tz, DateMode::Default),
            b"Mon Jan 1 03:06:07 2024 +0000"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::Iso),
            b"2024-01-01 03:06:07 +0000"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::IsoStrict),
            b"2024-01-01T03:06:07Z"
        );
        assert_eq!(format_date(ts, tz, DateMode::Short), b"2024-01-01");
        assert_eq!(format_date(ts, tz, DateMode::Unix), b"1704078367");
        assert_eq!(format_date(ts, tz, DateMode::Raw), b"1704078367 +0000");
        assert_eq!(
            format_date(ts, tz, DateMode::Rfc),
            b"Mon, 1 Jan 2024 03:06:07 +0000"
        );
    }

    #[test]
    fn commit_subject_and_body_trim_blanks_and_unwrap_subject() {
        let msg = b"\n\n   \nFirst line\nSecond line\n\nBody 1\n\n  Indented\n\n\n";
        assert_eq!(commit_subject(msg), b"First line Second line");
        assert_eq!(commit_body(msg), b"Body 1\n\n  Indented\n");

        assert_eq!(commit_subject(b""), b"");
        assert_eq!(commit_body(b""), b"");

        assert_eq!(commit_subject(b"Only subject\n"), b"Only subject");
        assert_eq!(commit_body(b"Only subject\n"), b"");
    }
}
