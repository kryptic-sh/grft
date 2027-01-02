//! What each field prints for one ref.

use grft_core::hash::ObjectId;
use grft_core::object::ObjectType;
use grft_core::odb::{
    Odb,
    OdbError,
};
use grft_core::refs::RefStore;

use super::atom::{
    Abbrev,
    Atom,
    Contents,
    DateSpec,
    EmailForm,
    Kind,
    NameForm,
    Part,
    Role,
};
use super::message::Message;
use super::object::{
    Header,
    Object,
};
use super::{
    FieldError,
    Fields,
    date,
    ident,
    object,
};
use crate::pretty::{
    DateMode,
    sanitized_subject,
};
use crate::rev_diag::format_odb_oid;

/// One field of one ref.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Value {
    pub(super) text: Vec<u8>,
    /// What sorting compares for a numeric field.
    pub(super) number: u64,
    /// A date with a format, from an object of the kind that has the date,
    /// found or not: once one is read, the field sorts by its text.
    pub(super) by_text: bool,
}

impl Value {
    fn text(text: impl Into<Vec<u8>>) -> Self {
        Self {
            text: text.into(),
            number: 0,
            by_text: false,
        }
    }

    fn number(number: u64) -> Self {
        Self {
            text: number.to_string().into_bytes(),
            number,
            by_text: false,
        }
    }
}

/// A ref to show.
pub struct RefInput<'a> {
    pub name: &'a [u8],
    pub oid: ObjectId,
    /// What a symbolic ref points at.
    pub symref: Option<&'a [u8]>,
    /// What `packed-refs` records the ref's tag as peeling to.
    pub peeled: Option<ObjectId>,
    /// Whether `HEAD` is on it.
    pub is_head: bool,
}

/// Where fields are read from.
pub struct Reader<'a> {
    pub store: &'a RefStore,
    /// Needed when [`Fields::needs_objects`].
    pub odb: Option<&'a Odb>,
    /// `core.abbrev`.
    pub abbrev: Option<usize>,
    /// What relative dates count from.
    pub now: i64,
}

impl Fields {
    /// Whether any field reads the object database.
    pub fn needs_objects(&self) -> bool {
        self.atoms.iter().any(|atom| {
            atom.deref
                || atom.needs_content()
                || matches!(
                    atom.kind,
                    Kind::ObjectType | Kind::ObjectSize | Kind::ObjectName(Abbrev::Short(_))
                )
        })
    }
}

impl Reader<'_> {
    /// The value of each of `fields` for `input`, reading each object once.
    ///
    /// Which failure is reported depends on the order the values are made in:
    /// the ref's own before a tag is peeled for the `*` ones, and in each group
    /// the `author` fields first and the `creator` fields last.
    ///
    /// # Errors
    ///
    /// Returns [`FieldError`] where git stops: a missing or broken object, or
    /// a date it cannot show.
    pub fn values(&self, fields: &Fields, input: &RefInput<'_>) -> Result<Vec<Value>, FieldError> {
        let mut values: Vec<Value> = fields.atoms.iter().map(|_| Value::default()).collect();
        let own = self.own(fields, input)?;
        self.fill(fields, input, own.as_ref(), false, &mut values)?;
        let peeled = self.peeled(fields, input, own.as_ref())?;
        self.fill(fields, input, peeled.as_ref(), true, &mut values)?;
        Ok(values)
    }

    /// Makes the values of the `*` fields, or of the others, from `object`.
    fn fill(
        &self,
        fields: &Fields,
        input: &RefInput<'_>,
        object: Option<&Object>,
        deref: bool,
        values: &mut [Value],
    ) -> Result<(), FieldError> {
        for turn in 0..=2 {
            for (atom, value) in fields.atoms.iter().zip(values.iter_mut()) {
                if atom.deref == deref && atom.turn() == turn {
                    *value = self.value(atom, input, object)?;
                }
            }
        }
        Ok(())
    }

    /// The object the ref names, where any field needs it.
    fn own(&self, fields: &Fields, input: &RefInput<'_>) -> Result<Option<Object>, FieldError> {
        let Some(odb) = self.odb else {
            return Ok(None);
        };
        let parse = fields
            .atoms
            .iter()
            .any(|atom| atom.deref || atom.needs_content());
        let header = fields
            .atoms
            .iter()
            .any(|atom| matches!(atom.kind, Kind::ObjectType | Kind::ObjectSize));
        if !parse && !header {
            return Ok(None);
        }

        let found = object::load(odb, input.oid, parse);
        let mut own = found.map_err(|err| match err {
            OdbError::NotFound(_) => object::missing(&input.oid, input.name),
            err => FieldError::fatal(err.to_string().into_bytes()),
        })?;
        if parse {
            own = object::check(input.oid.format(), own)
                .map_err(|bogus| object::parse_failure(&input.oid, input.name, bogus))?;
        }
        Ok(Some(own))
    }

    /// What a tag points at, past any further tags, where there is a `*` field:
    /// any such field peels the tag, whether or not it reads the object.
    fn peeled(
        &self,
        fields: &Fields,
        input: &RefInput<'_>,
        own: Option<&Object>,
    ) -> Result<Option<Object>, FieldError> {
        let (Some(odb), Some(own)) = (self.odb, own) else {
            return Ok(None);
        };
        if own.kind != ObjectType::Tag || !fields.atoms.iter().any(|atom| atom.deref) {
            return Ok(None);
        }
        let content = fields
            .atoms
            .iter()
            .any(|atom| atom.deref && atom.needs_content());
        match input.peeled {
            Some(oid) => object::packed_peeled(odb, oid, content, input.name),
            None => object::peel(odb, own, content, input.name),
        }
        .map(Some)
    }

    fn value(
        &self,
        atom: &Atom,
        input: &RefInput<'_>,
        object: Option<&Object>,
    ) -> Result<Value, FieldError> {
        Ok(match &atom.kind {
            Kind::Refname(form) => self.name(Some(input.name), *form, atom.deref)?,
            Kind::Symref(form) => self.name(input.symref, *form, atom.deref)?,
            Kind::Head => Value::text(if input.is_head { "*" } else { " " }),
            // Without `*` the ref itself names the object.
            Kind::ObjectName(abbrev) => {
                let oid = if atom.deref {
                    object.map(|object| object.oid)
                } else {
                    Some(input.oid)
                };
                match oid {
                    Some(oid) => Value::text(self.object_id(&oid, *abbrev)?),
                    None => Value::default(),
                }
            }
            Kind::ObjectType => {
                object.map_or_else(Value::default, |object| Value::text(object.kind.as_bytes()))
            }
            Kind::ObjectSize => {
                object.map_or_else(Value::default, |object| Value::number(object.size))
            }
            Kind::Tree(abbrev) => match object.map(|object| &object.header) {
                Some(Header::Commit { tree, .. }) => Value::text(self.object_id(tree, *abbrev)?),
                _ => Value::default(),
            },
            Kind::Parent(abbrev) => match object.map(|object| &object.header) {
                Some(Header::Commit { parents, .. }) => {
                    let parents = parents
                        .iter()
                        .map(|parent| self.object_id(parent, *abbrev))
                        .collect::<Result<Vec<_>, _>>()?;
                    Value::text(parents.join(&b' '))
                }
                _ => Value::default(),
            },
            Kind::NumParent => match object.map(|object| &object.header) {
                Some(Header::Commit { parents, .. }) => {
                    Value::number(u64::try_from(parents.len()).unwrap_or(u64::MAX))
                }
                _ => Value::default(),
            },
            Kind::Object => match object.map(|object| &object.header) {
                Some(Header::Tag { target, .. }) => Value::text(target.to_string()),
                _ => Value::default(),
            },
            Kind::Type => match object.map(|object| &object.header) {
                Some(Header::Tag { kind, .. }) => Value::text(kind.as_bytes()),
                _ => Value::default(),
            },
            Kind::Tag => match object.map(|object| &object.header) {
                Some(Header::Tag { name, .. }) => Value::text(name.as_slice()),
                _ => Value::default(),
            },
            Kind::Person(role, part) => match object {
                Some(object) => self.person(object, *role, part)?,
                None => Value::default(),
            },
            Kind::Subject | Kind::SanitizedSubject | Kind::Body | Kind::Contents(_) => match object
            {
                Some(object) if matches!(object.kind, ObjectType::Commit | ObjectType::Tag) => {
                    message_value(&atom.kind, &Message::of(&object.content))
                }
                _ => Value::default(),
            },
            Kind::Nothing | Kind::Rest => Value::default(),
        })
    }

    /// `name`, or nothing for a ref that is not symbolic, then `^{}` for a
    /// `*` field.
    fn name(&self, name: Option<&[u8]>, form: NameForm, deref: bool) -> Result<Value, FieldError> {
        let mut text = match (name, form) {
            (None, _) => Vec::new(),
            (Some(name), NameForm::Full) => name.to_vec(),
            (Some(name), NameForm::Short) => self
                .store
                .shorten_ref(name, true)
                .map_err(|err| FieldError::fatal(err.to_string().into_bytes()))?,
            (Some(name), NameForm::LeftStrip(count)) => strip_left(name, count).to_vec(),
            (Some(name), NameForm::RightStrip(count)) => strip_right(name, count).to_vec(),
        };
        if deref {
            text.extend_from_slice(b"^{}");
        }
        Ok(Value::text(text))
    }

    fn object_id(&self, oid: &ObjectId, abbrev: Abbrev) -> Result<Vec<u8>, FieldError> {
        let length = match abbrev {
            Abbrev::Full => None,
            Abbrev::Short(length) => length.or(self.abbrev),
        };
        let text = match (length, self.odb) {
            (Some(_), Some(odb)) => format_odb_oid(odb, oid, length)
                .map_err(|err| FieldError::fatal(err.to_string().into_bytes()))?,
            _ => oid.to_string(),
        };
        Ok(text.into_bytes())
    }

    /// A field of the `author`, `committer` or `tagger` header, which only
    /// one kind of object has.
    fn person(&self, object: &Object, role: Role, part: &Part) -> Result<Value, FieldError> {
        let who: &[u8] = match (role, object.kind) {
            (Role::Author, ObjectType::Commit) => b"author",
            (Role::Committer | Role::Creator, ObjectType::Commit) => b"committer",
            (Role::Tagger | Role::Creator, ObjectType::Tag) => b"tagger",
            _ => return Ok(Value::default()),
        };
        let value = ident::header(&object.content, who);
        Ok(match part {
            Part::Line => {
                value.map_or_else(Value::default, |value| Value::text(ident::line(value)))
            }
            Part::Name => {
                value.map_or_else(Value::default, |value| Value::text(ident::name(value)))
            }
            Part::Email(form) => value
                .and_then(ident::bracketed_email)
                .map_or_else(Value::default, |email| {
                    Value::text(shape_email(email, *form))
                }),
            // A bad format is fatal with no date to show, too.
            Part::Date(spec) => {
                let mode = match spec {
                    DateSpec::Default => DateMode::Default,
                    DateSpec::Mode(mode) => *mode,
                    DateSpec::Bad(message) => {
                        return Err(FieldError::fatal(message.clone()));
                    }
                };
                let by_text = matches!(spec, DateSpec::Mode(_));
                let Some((timestamp, zone)) = value.and_then(ident::date) else {
                    return Ok(Value {
                        by_text,
                        ..Value::default()
                    });
                };
                Value {
                    text: date::format(timestamp, zone, mode, self.now)?,
                    number: timestamp,
                    by_text,
                }
            }
        })
    }
}

/// `email`, which is `<...>`, as `form` shows it.
fn shape_email(email: &[u8], form: EmailForm) -> &[u8] {
    let inside = email
        .strip_prefix(b"<")
        .and_then(|rest| rest.strip_suffix(b">"))
        .unwrap_or_default();
    match form {
        EmailForm::Bracketed => email,
        EmailForm::Trimmed => inside,
        EmailForm::LocalPart => inside.split(|&b| b == b'@').next().unwrap_or_default(),
    }
}

fn message_value(kind: &Kind, message: &Message<'_>) -> Value {
    match kind {
        Kind::Subject => Value::text(message.subject()),
        Kind::SanitizedSubject => Value::text(sanitized_subject(&message.subject())),
        Kind::Body => Value::text(message.body()),
        Kind::Contents(Contents::All) => Value::text(message.contents),
        Kind::Contents(Contents::Body) => Value::text(message.unsigned_body()),
        Kind::Contents(Contents::Signature) => Value::text(message.signature()),
        Kind::Contents(Contents::Size) => {
            Value::number(u64::try_from(message.contents.len()).unwrap_or(u64::MAX))
        }
        Kind::Contents(Contents::Lines(count)) => Value::text(message.lines(*count)),
        _ => Value::default(),
    }
}

/// `name` without its first `count` components, or with only its last
/// `-count`.
fn strip_left(mut name: &[u8], count: i32) -> &[u8] {
    if count >= 0 {
        for _ in 0..count {
            match name.iter().position(|&b| b == b'/') {
                Some(slash) => name = &name[slash + 1..],
                None => return b"",
            }
        }
        return name;
    }
    let keep = usize::try_from(count.unsigned_abs()).unwrap_or(usize::MAX);
    name.iter()
        .enumerate()
        .rev()
        .filter(|&(_, &b)| b == b'/')
        .nth(keep - 1)
        .map_or(name, |(slash, _)| &name[slash + 1..])
}

/// The same from the other end.
fn strip_right(mut name: &[u8], count: i32) -> &[u8] {
    if count >= 0 {
        for _ in 0..count {
            match name.iter().rposition(|&b| b == b'/') {
                Some(slash) => name = &name[..slash],
                None => return b"",
            }
        }
        return name;
    }
    let keep = usize::try_from(count.unsigned_abs()).unwrap_or(usize::MAX);
    name.iter()
        .enumerate()
        .filter(|&(_, &b)| b == b'/')
        .nth(keep - 1)
        .map_or(name, |(slash, _)| &name[..slash])
}
