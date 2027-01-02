//! Reading a `gitattributes` file only as far as telling whether git may
//! convert content because of it, or would say something about it. Patterns
//! are not matched against paths.

use crate::unquote_c_style;

/// The attributes that make git convert content.
const CONVERTING: [&[u8]; 6] = [
    b"text",
    b"eol",
    b"crlf",
    b"ident",
    b"filter",
    b"working-tree-encoding",
];

/// The length a line may not reach: git warns of one and passes over it.
const LINE_MAX_BYTES: usize = 2048;

/// What an attributes file may have git do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributesScan {
    /// Neither of the others.
    Inert,
    /// Some line sets an attribute that converts content, whichever paths
    /// its pattern names.
    Converts,
    /// git warns about some line: one too long, a negative pattern, a name
    /// it refuses, or a macro where none may be defined.
    Warns,
}

/// Scans the content `data` of an attributes file. `macros_allowed` is
/// false for a `.gitattributes` below the top of the work tree.
pub fn scan_attributes(data: &[u8], macros_allowed: bool) -> AttributesScan {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut found = AttributesScan::Inert;
    for line in data.split(|&b| b == b'\n') {
        match scan_line(line, macros_allowed) {
            AttributesScan::Warns => return AttributesScan::Warns,
            AttributesScan::Converts => found = AttributesScan::Converts,
            AttributesScan::Inert => {}
        }
    }
    found
}

/// git's blanks here; a form feed or a vertical tab is not one.
const fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// Whether git takes `name` for an attribute.
fn is_attribute_name(name: &[u8]) -> bool {
    !name.is_empty()
        && !name.starts_with(b"-")
        && !name.starts_with(b"builtin_")
        && name
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

fn scan_line(line: &[u8], macros_allowed: bool) -> AttributesScan {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    // The line ends at a NUL, for its length too.
    let line = line.split(|&b| b == 0).next().unwrap_or_default();
    if line.len() >= LINE_MAX_BYTES {
        return AttributesScan::Warns;
    }
    let start = line.iter().position(|&b| !is_blank(b));
    let line = start.map_or(&[][..], |start| &line[start..]);
    if line.is_empty() || line.starts_with(b"#") {
        return AttributesScan::Inert;
    }
    // A pattern in quotes ends at the closing one, with or without a blank
    // after it. One badly quoted is read as it stands.
    let quoted = line
        .starts_with(b"\"")
        .then(|| unquote_c_style(line))
        .flatten();
    let (pattern, attributes) = match quoted {
        Some((pattern, rest)) => (pattern, rest),
        None => {
            let end = line.iter().position(|&b| is_blank(b)).unwrap_or(line.len());
            let (pattern, rest) = line.split_at(end);
            (pattern.to_vec(), rest)
        }
    };
    match pattern.strip_prefix(b"[attr]") {
        Some(name) if !name.is_empty() => {
            if !macros_allowed || !is_attribute_name(name) {
                return AttributesScan::Warns;
            }
        }
        _ if pattern.starts_with(b"!") => return AttributesScan::Warns,
        _ => {}
    }
    let mut found = AttributesScan::Inert;
    for word in attributes.split(|&b| is_blank(b)).filter(|w| !w.is_empty()) {
        let bare = word.strip_prefix(b"-").or_else(|| word.strip_prefix(b"!"));
        let name = bare
            .unwrap_or(word)
            .split(|&b| b == b'=')
            .next()
            .unwrap_or_default();
        if !is_attribute_name(name) {
            return AttributesScan::Warns;
        }
        // Unsetting an attribute converts nothing.
        if bare.is_none() && CONVERTING.contains(&name) {
            found = AttributesScan::Converts;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As git 2.56.1 read each file, with whether a `.gitattributes` may
    /// define macros.
    #[test]
    fn files_are_read_as_git_reads_them() {
        use AttributesScan::{
            Converts,
            Inert,
            Warns,
        };
        for (data, expected) in [
            (&b"*.txt text"[..], Converts),
            (b"\"*.txt\"text", Converts),
            (b"\"*.txt\" eol=lf", Converts),
            (b"*.c\teol=lf", Converts),
            (b"\xef\xbb\xbf* ident", Converts),
            (b" \r\t* text=auto\r", Converts),
            (b"\x0c# ident", Converts),
            (b"# ident", Inert),
            (b"text diff", Inert),
            (b"*.png binary -text !eol", Inert),
            (b"f\0 ident", Inert),
            (b"f\x0cident", Inert),
            (b"[attr]mine filter=x", Converts),
            (b"[attr] ident", Converts),
            (b"* [x", Warns),
            (b"* ident\x0c", Warns),
            (b"!f diff", Warns),
            (b"\"!f\" diff", Warns),
            (b"\\!f diff", Inert),
            (b"f =x", Warns),
            (b"f builtin_x", Warns),
            (b"[attr]m@ diff", Warns),
        ] {
            assert_eq!(scan_attributes(data, true), expected, "{data:?}");
        }
        assert_eq!(scan_attributes(b"[attr]x diff", false), Warns);
        let line = |len| [&b"f "[..], &vec![b'x'; len - 2]].concat();
        assert_eq!(scan_attributes(&line(2047), true), Inert);
        assert_eq!(scan_attributes(&line(2048), true), Warns);
    }
}
