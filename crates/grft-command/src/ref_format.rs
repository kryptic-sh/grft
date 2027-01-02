//! The fields of a ref that `--format` and `--sort` name: what they parse to,
//! what each prints for a ref, and how refs are ordered by them.

mod atom;
mod date;
mod ident;
mod message;
mod object;
mod sort;
mod value;

#[cfg(test)]
mod tests;

use atom::{
    Atom,
    Kind,
};
pub use sort::{
    SortKey,
    Sorted,
};
pub use value::{
    Reader,
    RefInput,
    Value,
};

/// The atoms of one command's format and sort keys, each held once: a ref is
/// read once and gets one [`Value`] for each.
#[derive(Debug, Default)]
pub struct Fields {
    atoms: Vec<Atom>,
    /// The first field or sort key git knows and grft does not, as the option
    /// that named it.
    refused: Option<Vec<u8>>,
}

/// A parsed `--format` string.
#[derive(Debug)]
pub struct Template {
    pieces: Vec<Piece>,
}

#[derive(Debug)]
enum Piece {
    Literal(Vec<u8>),
    /// An index into [`Fields`].
    Field(usize),
}

/// Why a format or a sort key could not be parsed.
#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// git's `fatal:` message.
    Fatal(Vec<u8>),
    /// A `%(` with no `)`: the format from there on.
    Malformed(Vec<u8>),
}

/// Why a ref could not be shown: git's `error:` line, when it has one, and its
/// `fatal:` message. Nothing is refused this late.
#[derive(Debug, PartialEq, Eq)]
pub struct FieldError {
    pub error: Option<Vec<u8>>,
    pub fatal: Vec<u8>,
}

impl FieldError {
    pub const fn fatal(fatal: Vec<u8>) -> Self {
        Self { error: None, fatal }
    }
}

impl Fields {
    /// The first thing asked for that grft does not have.
    pub fn refused(&self) -> Option<&[u8]> {
        self.refused.as_deref()
    }

    fn intern(&mut self, atom: Atom) -> usize {
        if let Some(at) = self.atoms.iter().position(|known| *known == atom) {
            return at;
        }
        self.atoms.push(atom);
        self.atoms.len() - 1
    }

    /// The index of the field `raw` names, or `None` when it is refused, in
    /// which case `option` and `shown` name it.
    fn field(
        &mut self,
        raw: &[u8],
        local_is_utc: bool,
        option: &[u8],
        shown: &[u8],
    ) -> Result<Option<usize>, ParseError> {
        match atom::parse(raw, local_is_utc)? {
            Some(atom) => Ok(Some(self.intern(atom))),
            None => {
                self.refuse(option, shown);
                Ok(None)
            }
        }
    }

    fn refuse(&mut self, option: &[u8], shown: &[u8]) {
        if self.refused.is_none() {
            self.refused = Some([option, shown].concat());
        }
    }

    /// Parses a format: literal bytes, `%%`, `%xx` and `%(field)`.
    pub fn parse_template(
        &mut self,
        format: &[u8],
        local_is_utc: bool,
    ) -> Result<Template, ParseError> {
        let mut pieces = Vec::new();
        let mut literal = Vec::new();
        let mut rest = format;
        while let Some((&first, after)) = rest.split_first() {
            if first != b'%' {
                literal.push(first);
                rest = after;
                continue;
            }
            match after {
                [b'%', tail @ ..] => {
                    literal.push(b'%');
                    rest = tail;
                }
                [b'(', body @ ..] => {
                    let Some(end) = body.iter().position(|&b| b == b')') else {
                        return Err(ParseError::Malformed(rest.to_vec()));
                    };
                    if !literal.is_empty() {
                        pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                    }
                    let raw = &body[..end];
                    let shown = [b"%(", raw, b")"].concat();
                    if let Some(field) = self.field(raw, local_is_utc, b"--format=", &shown)? {
                        if matches!(self.atoms.get(field), Some(atom) if atom.kind == Kind::Rest) {
                            let message = [b"this command reject atom ", shown.as_slice()];
                            return Err(ParseError::Fatal(message.concat()));
                        }
                        pieces.push(Piece::Field(field));
                    }
                    rest = &body[end + 1..];
                }
                [high, low, tail @ ..] => match (hex_nibble(*high), hex_nibble(*low)) {
                    (Some(high), Some(low)) => {
                        literal.push((high << 4) | low);
                        rest = tail;
                    }
                    _ => {
                        literal.push(b'%');
                        rest = after;
                    }
                },
                _ => {
                    literal.push(b'%');
                    rest = after;
                }
            }
        }
        if !literal.is_empty() {
            pieces.push(Piece::Literal(literal));
        }
        Ok(Template { pieces })
    }

    /// Parses `[-]<field>`, or `None` when it is refused.
    pub fn parse_sort_key(
        &mut self,
        raw: &[u8],
        local_is_utc: bool,
    ) -> Result<Option<SortKey>, ParseError> {
        let (descending, name) = match raw.strip_prefix(b"-") {
            Some(rest) => (true, rest),
            None => (false, raw),
        };
        let version = name
            .strip_prefix(b"version:")
            .or_else(|| name.strip_prefix(b"v:"));
        let field = self.field(version.unwrap_or(name), local_is_utc, b"--sort=", raw)?;
        if version.is_some() {
            self.refuse(b"--sort=", raw);
            return Ok(None);
        }
        Ok(field.map(|field| SortKey { field, descending }))
    }
}

impl Template {
    /// Whether a line holds anything of the ref.
    pub fn has_fields(&self) -> bool {
        self.pieces
            .iter()
            .any(|piece| matches!(piece, Piece::Field(_)))
    }

    /// Appends one ref's line, without its line feed.
    pub fn write(&self, values: &[Value], out: &mut Vec<u8>) {
        for piece in &self.pieces {
            match piece {
                Piece::Literal(bytes) => out.extend_from_slice(bytes),
                Piece::Field(field) => {
                    if let Some(value) = values.get(*field) {
                        out.extend_from_slice(&value.text);
                    }
                }
            }
        }
    }
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
