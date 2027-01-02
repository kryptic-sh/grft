//! A field's name and argument, and git's message for a bad one.

use super::ParseError;
use crate::MIN_ABBREV_LEN;
use crate::pretty::{
    DateMode,
    DateModeParse,
    parse_date_mode,
};

/// One parsed `%(...)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Atom {
    /// `*`: of the object a tag points at.
    pub deref: bool,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    Refname(NameForm),
    Symref(NameForm),
    ObjectName(Abbrev),
    ObjectType,
    ObjectSize,
    Head,
    Tree(Abbrev),
    Parent(Abbrev),
    NumParent,
    Object,
    Type,
    Tag,
    Person(Role, Part),
    Subject,
    SanitizedSubject,
    Body,
    Contents(Contents),
    /// A field whose argument git takes and then prints nothing for.
    Nothing,
    /// `rest`, which only a sort key may name: empty for every ref.
    Rest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NameForm {
    Full,
    Short,
    /// Components dropped from the front, or, when negative, kept.
    LeftStrip(i32),
    /// The same from the back.
    RightStrip(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Abbrev {
    Full,
    /// At least this long, or else as `core.abbrev` says.
    Short(Option<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Author,
    Committer,
    Tagger,
    /// The committer of a commit, the tagger of a tag.
    Creator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Part {
    /// The whole header line.
    Line,
    Name,
    Email(EmailForm),
    Date(DateSpec),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EmailForm {
    Bracketed,
    Trimmed,
    LocalPart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DateSpec {
    /// No format named: sorted as a number.
    Default,
    Mode(DateMode),
    /// git's message, fatal as soon as the object is of a kind that has the
    /// header, whether or not it has one.
    Bad(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Contents {
    All,
    /// The body without the signature.
    Body,
    Signature,
    Size,
    Lines(u32),
}

impl Atom {
    /// When the field's value is made among those of its object, which decides
    /// the failure that is reported: 0, 1 or 2, lowest first.
    pub(super) const fn turn(&self) -> u8 {
        match self.kind {
            Kind::Person(Role::Author, _) => 0,
            Kind::Person(Role::Creator, _) => 2,
            _ => 1,
        }
    }

    /// Whether sorting compares numbers. A date with a format stops doing so,
    /// as [`super::sort`] says.
    pub(super) const fn is_numeric(&self) -> bool {
        matches!(
            self.kind,
            Kind::ObjectSize
                | Kind::NumParent
                | Kind::Contents(Contents::Size)
                | Kind::Person(_, Part::Date(DateSpec::Default | DateSpec::Mode(_)))
        )
    }

    /// Whether the field is read from the object's content.
    pub(super) const fn needs_content(&self) -> bool {
        !matches!(
            self.kind,
            Kind::Refname(_)
                | Kind::Symref(_)
                | Kind::ObjectName(_)
                | Kind::ObjectType
                | Kind::ObjectSize
                | Kind::Head
                | Kind::Rest
        )
    }
}

/// Fields git has and grft does not, whatever their argument.
const REFUSED: &[&[u8]] = &[
    b"ahead-behind",
    b"align",
    b"color",
    b"deltabase",
    b"describe",
    b"else",
    b"end",
    b"flag",
    b"if",
    b"is-base",
    b"push",
    b"raw",
    b"signature",
    b"then",
    b"trailers",
    b"upstream",
    b"worktreepath",
];

/// Parses what is between `%(` and `)`: `Ok(None)` for something git knows
/// and grft does not.
pub(super) fn parse(raw: &[u8], local_is_utc: bool) -> Result<Option<Atom>, ParseError> {
    let (deref, spec) = match raw.strip_prefix(b"*") {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    if spec.is_empty() {
        return Err(fatal(&[b"malformed field name: ", raw]));
    }
    let (name, argument) = match spec.iter().position(|&b| b == b':') {
        Some(colon) => (&spec[..colon], Some(&spec[colon + 1..])),
        None => (spec, None),
    };
    if REFUSED.contains(&name) {
        return Ok(None);
    }
    // For all but dates, an empty argument is none.
    let some_argument = argument.filter(|a| !a.is_empty());
    // git leaves the `*` out of the message for some fields.
    let star: &[u8] = if deref && !matches!(name, b"objectsize" | b"subject" | b"contents") {
        b"*"
    } else {
        b""
    };
    let unrecognized =
        |argument: &[u8]| fatal(&[b"unrecognized %(", star, name, b") argument: ", argument]);
    let no_argument = |kind: Kind| match some_argument {
        Some(_) => Err(fatal(&[b"%(", name, b") does not take arguments"])),
        None => Ok(Some(kind)),
    };

    let kind = match name {
        b"refname" | b"symref" => {
            let form = match some_argument {
                None => NameForm::Full,
                Some(argument) => name_form(argument)?.ok_or_else(|| unrecognized(argument))?,
            };
            Some(if name == b"refname" {
                Kind::Refname(form)
            } else {
                Kind::Symref(form)
            })
        }
        b"objectname" | b"tree" | b"parent" => {
            let abbrev = match some_argument {
                None => Abbrev::Full,
                Some(b"short") => Abbrev::Short(None),
                Some(argument) => {
                    let Some(length) = argument.strip_prefix(b"short=") else {
                        return Err(unrecognized(argument));
                    };
                    let length = unsigned(length).filter(|&n| n > 0).ok_or_else(|| {
                        fatal(&[b"positive value expected '", length, b"' in %(", raw, b")"])
                    })?;
                    // git reads it as signed: past `i32` is the default.
                    Abbrev::Short(
                        i32::try_from(length)
                            .ok()
                            .and_then(|n| usize::try_from(n).ok())
                            .map(|n| n.max(MIN_ABBREV_LEN)),
                    )
                }
            };
            Some(match name {
                b"objectname" => Kind::ObjectName(abbrev),
                b"tree" => Kind::Tree(abbrev),
                _ => Kind::Parent(abbrev),
            })
        }
        b"objecttype" => no_argument(Kind::ObjectType)?,
        b"objectsize" => match some_argument {
            None => Some(Kind::ObjectSize),
            Some(b"disk") => None,
            Some(argument) => return Err(unrecognized(argument)),
        },
        b"HEAD" => no_argument(Kind::Head)?,
        b"body" => match argument {
            Some(b"") => Some(Kind::Nothing),
            _ => no_argument(Kind::Body)?,
        },
        b"rest" => no_argument(Kind::Rest)?,
        b"numparent" => Some(Kind::NumParent),
        b"object" => Some(Kind::Object),
        b"type" => Some(Kind::Type),
        b"tag" => Some(Kind::Tag),
        // Any argument, an empty one too, leaves these with nothing.
        b"author" | b"committer" | b"tagger" => Some(match argument {
            None => Kind::Person(role(name), Part::Line),
            Some(_) => Kind::Nothing,
        }),
        b"creator" => Some(Kind::Person(Role::Creator, Part::Line)),
        b"authorname" | b"committername" | b"taggername" => match some_argument {
            None => Some(Kind::Person(role(name), Part::Name)),
            Some(b"mailmap") => None,
            Some(argument) => return Err(unrecognized(argument)),
        },
        b"authoremail" | b"committeremail" | b"taggeremail" => {
            let form = match some_argument {
                None => Some(EmailForm::Bracketed),
                Some(argument) => email_form(argument).map_err(unrecognized)?,
            };
            form.map(|form| Kind::Person(role(name), Part::Email(form)))
        }
        b"authordate" | b"committerdate" | b"taggerdate" | b"creatordate" => {
            date_spec(argument, local_is_utc).map(|date| Kind::Person(role(name), Part::Date(date)))
        }
        b"subject" => match some_argument {
            None => Some(Kind::Subject),
            Some(b"sanitize") => Some(Kind::SanitizedSubject),
            Some(argument) => return Err(unrecognized(argument)),
        },
        b"contents" => match some_argument {
            None => Some(Kind::Contents(Contents::All)),
            Some(b"subject") => Some(Kind::Subject),
            Some(b"body") => Some(Kind::Contents(Contents::Body)),
            Some(b"signature") => Some(Kind::Contents(Contents::Signature)),
            Some(b"size") => Some(Kind::Contents(Contents::Size)),
            Some(argument) if argument == b"trailers" || argument.starts_with(b"trailers:") => None,
            Some(argument) => {
                let Some(count) = argument.strip_prefix(b"lines=") else {
                    return Err(unrecognized(argument));
                };
                let count = unsigned(count)
                    .ok_or_else(|| fatal(&[b"positive value expected contents:lines=", count]))?;
                // Signed in git: past `i32` is no lines.
                let count = if i32::try_from(count).is_ok() {
                    count
                } else {
                    0
                };
                Some(Kind::Contents(Contents::Lines(count)))
            }
        },
        _ => return Err(fatal(&[b"unknown field name: ", raw])),
    };
    Ok(kind.map(|kind| Atom { deref, kind }))
}

fn fatal(parts: &[&[u8]]) -> ParseError {
    ParseError::Fatal(parts.concat())
}

/// The role a field name starts with.
fn role(name: &[u8]) -> Role {
    if name.starts_with(b"author") {
        Role::Author
    } else if name.starts_with(b"committer") {
        Role::Committer
    } else if name.starts_with(b"tagger") {
        Role::Tagger
    } else {
        Role::Creator
    }
}

/// `short`, `lstrip=<n>`, `strip=<n>` or `rstrip=<n>`, or `None`.
fn name_form(argument: &[u8]) -> Result<Option<NameForm>, ParseError> {
    if argument == b"short" {
        return Ok(Some(NameForm::Short));
    }
    let number = |value: &[u8], option: &[u8]| {
        signed(value)
            .ok_or_else(|| fatal(&[b"Integer value expected refname:", option, b"=", value]))
    };
    if let Some(value) = argument
        .strip_prefix(b"lstrip=")
        .or_else(|| argument.strip_prefix(b"strip="))
    {
        return Ok(Some(NameForm::LeftStrip(number(value, b"lstrip")?)));
    }
    if let Some(value) = argument.strip_prefix(b"rstrip=") {
        return Ok(Some(NameForm::RightStrip(number(value, b"rstrip")?)));
    }
    Ok(None)
}

/// Comma-separated `trim`, `localpart` and `mailmap`: `None` for one with
/// `mailmap`, or the unread rest of a bad list.
fn email_form(argument: &[u8]) -> Result<Option<EmailForm>, &[u8]> {
    let (mut trim, mut local, mut mailmap) = (false, false, false);
    let mut rest = argument;
    loop {
        rest = if let Some(after) = rest.strip_prefix(b"trim") {
            trim = true;
            after
        } else if let Some(after) = rest.strip_prefix(b"localpart") {
            local = true;
            after
        } else if let Some(after) = rest.strip_prefix(b"mailmap") {
            mailmap = true;
            after
        } else {
            return Err(rest);
        };
        match rest.split_first() {
            None => break,
            Some((b',', after)) => rest = after,
            Some(_) => return Err(rest),
        }
    }
    Ok((!mailmap).then_some(if local {
        EmailForm::LocalPart
    } else if trim {
        EmailForm::Trimmed
    } else {
        EmailForm::Bracketed
    }))
}

/// What follows a date field's `:`, or `None` for a mode grft does not have.
fn date_spec(argument: Option<&[u8]>, local_is_utc: bool) -> Option<DateSpec> {
    let Some(argument) = argument else {
        return Some(DateSpec::Default);
    };
    match parse_date_mode(argument) {
        DateModeParse::Ok(DateMode::Human) if !local_is_utc => None,
        DateModeParse::Ok(mode) => Some(DateSpec::Mode(mode)),
        DateModeParse::NotImplemented => None,
        DateModeParse::Unknown => {
            let message: &[u8] = if argument.starts_with(b"format") {
                b"date format missing colon separator: "
            } else {
                b"unknown date format "
            };
            Some(DateSpec::Bad([message, argument].concat()))
        }
    }
}

/// C's white space.
pub(super) const fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// A whole `i32`, with the leading space and sign C's `strtol` takes.
fn signed(text: &[u8]) -> Option<i32> {
    let start = text.iter().position(|&b| !is_space(b))?;
    std::str::from_utf8(&text[start..]).ok()?.parse().ok()
}

/// The same for a `u32`, which takes no `-`.
fn unsigned(text: &[u8]) -> Option<u32> {
    let start = text.iter().position(|&b| !is_space(b))?;
    std::str::from_utf8(&text[start..]).ok()?.parse().ok()
}
