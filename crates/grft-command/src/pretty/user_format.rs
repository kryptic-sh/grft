//! `format:` and `tformat:` strings: the parsed placeholders and their
//! expansion for a commit.

mod parse;
mod refused;

use grft_core::object::Identity;
use grft_core::odb::Odb;

use super::decoration::{
    DecorationStyle,
    write_decorations,
};
use super::message::sanitized_subject;
use super::{
    CommitView,
    DateMode,
    FormatError,
    commit_body,
    commit_subject,
    format_date,
};
use crate::rev_diag::format_odb_oid;

pub use parse::terminal_columns;

/// A parsed user format.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Template {
    items: Vec<Item>,
    /// The first placeholder that git expands and grft does not.
    refused: Option<Vec<u8>>,
}

impl Template {
    /// The first placeholder grft cannot expand, given whether the local time
    /// zone is known.
    pub(super) fn refused(&self, local_is_utc: bool) -> Option<Vec<u8>> {
        let human = (!local_is_utc).then(|| {
            self.items.iter().find_map(|item| match item {
                Item::Expand(_, Placeholder::Person(who, Field::Date(Some(DateMode::Human)))) => {
                    Some(match who {
                        Who::Author => b"%ah".to_vec(),
                        Who::Committer => b"%ch".to_vec(),
                    })
                }
                _ => None,
            })
        });
        self.refused.clone().or_else(|| human.flatten())
    }

    /// Whether the format has no bytes at all.
    pub(super) const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn has(&self, wanted: impl Fn(&Placeholder) -> bool) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item, Item::Expand(_, what) if wanted(what)))
    }

    /// Whether ref names are shown.
    pub(super) fn needs_decorations(&self) -> bool {
        self.has(|what| matches!(what, Placeholder::Decorate(_)))
    }

    /// Whether the walk has to say how it reached each commit (`%S`, `%m`).
    pub(super) fn needs_marks(&self) -> bool {
        self.has(|what| matches!(what, Placeholder::Source | Placeholder::Mark))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Literal(Vec<u8>),
    Expand(Magic, Placeholder),
}

/// The `+`, `-` or space between `%` and a placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Magic {
    None,
    /// A line feed before an expansion that is not empty.
    LineFeed,
    /// No line feeds before an expansion that is empty.
    DeleteLineFeeds,
    /// A space before an expansion that is not empty.
    Space,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Placeholder {
    /// Bytes that are the same for every commit: `%n`, `%x41`, colors.
    Text(Vec<u8>),
    /// A `%C(always,...)` that names no color, with that name.
    BadColor(Vec<u8>),
    Commit {
        abbrev: bool,
    },
    Tree {
        abbrev: bool,
    },
    Parents {
        abbrev: bool,
    },
    Subject,
    SanitizedSubject,
    Body,
    RawBody,
    Encoding,
    Decorate(DecorationStyle),
    Source,
    Mark,
    Person(Who, Field),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Author,
    Committer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Email,
    /// The email up to its first `@`.
    LocalPart,
    /// In the given mode, or else the one `--date` chose.
    Date(Option<DateMode>),
    Timestamp,
}

/// What the expansion takes from the options, beside the commit.
#[derive(Debug, Clone, Copy)]
pub(super) struct Settings {
    pub abbrev: Option<usize>,
    pub date_mode: DateMode,
    pub now: i64,
}

/// Appends the expansion of `template` for the commit of `view`.
pub(super) fn expand_user_format(
    odb: &Odb,
    view: &CommitView<'_>,
    settings: Settings,
    template: &Template,
    out: &mut Vec<u8>,
) -> Result<(), FormatError> {
    for item in &template.items {
        match item {
            Item::Literal(bytes) => out.extend_from_slice(bytes),
            Item::Expand(magic, what) => {
                let start = out.len();
                // git takes `%S` for no placeholder where the walk named
                // nothing: the magic applies to nothing, and it stays.
                let unnamed = *what == Placeholder::Source && view.source.is_none();
                if !unnamed {
                    expand(odb, view, settings, what, out)?;
                }
                let empty = out.len() == start;
                match magic {
                    Magic::DeleteLineFeeds if empty => {
                        while out.last() == Some(&b'\n') {
                            out.pop();
                        }
                    }
                    Magic::LineFeed if !empty => out.insert(start, b'\n'),
                    Magic::Space if !empty => out.insert(start, b' '),
                    _ => {}
                }
                if unnamed {
                    out.extend_from_slice(if *magic == Magic::None { b"%S" } else { b"S" });
                }
            }
        }
    }
    Ok(())
}

fn expand(
    odb: &Odb,
    view: &CommitView<'_>,
    settings: Settings,
    what: &Placeholder,
    out: &mut Vec<u8>,
) -> Result<(), FormatError> {
    let commit = view.commit;
    let shorten = |abbrev: bool| if abbrev { settings.abbrev } else { None };
    match what {
        Placeholder::Text(bytes) => out.extend_from_slice(bytes),
        Placeholder::BadColor(name) => return Err(FormatError::InvalidColor(name.clone())),
        Placeholder::Commit { abbrev: false } => {
            out.extend_from_slice(view.oid.to_string().as_bytes());
        }
        Placeholder::Commit { abbrev: true } => {
            let s = format_odb_oid(odb, view.oid, settings.abbrev)?;
            out.extend_from_slice(s.as_bytes());
        }
        Placeholder::Tree { abbrev } => {
            let s = format_odb_oid(odb, &commit.tree, shorten(*abbrev))?;
            out.extend_from_slice(s.as_bytes());
        }
        Placeholder::Parents { abbrev } => {
            for (idx, parent) in commit.parents.iter().enumerate() {
                if idx > 0 {
                    out.push(b' ');
                }
                let s = format_odb_oid(odb, parent, shorten(*abbrev))?;
                out.extend_from_slice(s.as_bytes());
            }
        }
        Placeholder::Subject => out.extend_from_slice(&commit_subject(commit.message)),
        Placeholder::SanitizedSubject => {
            out.extend_from_slice(&sanitized_subject(commit.message));
        }
        Placeholder::Body => out.extend_from_slice(&commit_body(commit.message)),
        Placeholder::RawBody => out.extend_from_slice(commit.message),
        Placeholder::Encoding => out.extend_from_slice(commit.encoding.unwrap_or_default()),
        Placeholder::Decorate(style) => {
            write_decorations(view.decorations, false, style, out);
        }
        Placeholder::Source => out.extend_from_slice(view.source.unwrap_or_default()),
        Placeholder::Mark => out.push(if view.boundary {
            b'-'
        } else if view.left {
            b'<'
        } else {
            b'>'
        }),
        Placeholder::Person(who, field) => {
            let ident = match who {
                Who::Author => &commit.author,
                Who::Committer => &commit.committer,
            };
            expand_ident(ident, *field, settings, out);
        }
    }
    Ok(())
}

fn expand_ident(ident: &Identity<'_>, field: Field, settings: Settings, out: &mut Vec<u8>) {
    match field {
        Field::Name => out.extend_from_slice(ident.name),
        Field::Email => out.extend_from_slice(ident.email),
        Field::LocalPart => {
            let local = ident.email.split(|&b| b == b'@').next();
            out.extend_from_slice(local.unwrap_or_default());
        }
        Field::Date(mode) => out.extend_from_slice(&format_date(
            ident.timestamp,
            ident.tz_offset,
            mode.unwrap_or(settings.date_mode),
            settings.now,
        )),
        Field::Timestamp => out.extend_from_slice(ident.timestamp.to_string().as_bytes()),
    }
}
