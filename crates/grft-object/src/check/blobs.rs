//! The checks git makes of the blob that a tree's `.gitmodules` or
//! `.gitattributes` entry names. What git finds there it says, and takes the
//! tree all the same.

use super::fsck;

/// The largest `.gitattributes` git reads.
pub const ATTRIBUTES_MAX_BYTES: u64 = 100 << 20;

/// The length a line of `.gitattributes` may not reach.
const ATTRIBUTES_LINE_MAX_BYTES: usize = 2048;

/// A file of a tree whose blob git looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DotFile {
    /// `.gitmodules`.
    Modules,
    /// `.gitattributes`.
    Attributes,
}

impl DotFile {
    const fn parts(self) -> (&'static str, &'static str) {
        match self {
            Self::Modules => ("gitmodules", ".gitmodules"),
            Self::Attributes => ("gitattributes", ".gitattributes"),
        }
    }

    /// git's message for an entry naming an object that is not there.
    pub fn missing(self) -> Vec<u8> {
        let (id, name) = self.parts();
        fsck(
            &format!("{id}Missing"),
            &format!("unable to read {name} blob"),
        )
    }

    /// git's message for an entry naming something else than a blob.
    pub fn not_a_blob(self) -> Vec<u8> {
        let (id, name) = self.parts();
        fsck(&format!("{id}Blob"), &format!("non-blob found at {name}"))
    }
}

/// git's message for a `.gitattributes` over [`ATTRIBUTES_MAX_BYTES`].
pub fn attributes_too_large() -> Vec<u8> {
    fsck("gitattributesLarge", ".gitattributes too large to parse")
}

/// git's message for the content of a `.gitattributes`, if it has one. Only
/// what comes before a NUL is looked at.
pub fn check_attributes(data: &[u8]) -> Option<Vec<u8>> {
    data.split(|&b| b == 0)
        .next()
        .unwrap_or_default()
        .split(|&b| b == b'\n')
        .any(|line| line.len() >= ATTRIBUTES_LINE_MAX_BYTES)
        .then(|| {
            fsck(
                "gitattributesLineLength",
                ".gitattributes has too long lines to parse",
            )
        })
}

/// git's message for a `.gitmodules` that is no config file.
pub fn modules_unparsable() -> Vec<u8> {
    fsck("gitmodulesParse", "could not parse gitmodules blob")
}

/// git's messages for one variable of a `.gitmodules`, by its full name
/// (`submodule.<name>.<key>`). `None` for a URL that grft cannot tell
/// whether git takes.
pub fn check_submodule(variable: &[u8], value: Option<&[u8]>) -> Option<Vec<Vec<u8>>> {
    let mut said = Vec::new();
    let Some(rest) = variable.strip_prefix(b"submodule.") else {
        return Some(said);
    };
    let Some(dot) = rest.iter().rposition(|&b| b == b'.') else {
        return Some(said);
    };
    let (name, key) = (&rest[..dot], &rest[dot + 1..]);
    let disallowed = |id: &str, what: &str, found: &[u8]| {
        let mut message = fsck(id, &format!("disallowed submodule {what}: "));
        message.extend_from_slice(found);
        message
    };
    if name.is_empty() || name.split(|&b| b == b'/' || b == b'\\').any(|p| p == b"..") {
        said.push(disallowed("gitmodulesName", "name", name));
    }
    let Some(value) = value else {
        return Some(said);
    };
    match key {
        b"url" if value.starts_with(b"-") => {
            said.push(disallowed("gitmodulesUrl", "url", value));
        }
        b"url" if !is_plain_url(value) => return None,
        b"path" if value.starts_with(b"-") => {
            said.push(disallowed("gitmodulesPath", "path", value));
        }
        b"update" if value.starts_with(b"!") => {
            said.push(disallowed("gitmodulesUpdate", "update setting", value));
        }
        _ => {}
    }
    Some(said)
}

/// Whether `url`, which does not start with `-`, is of a form git 2.56.1
/// was seen to take. git also takes others.
fn is_plain_url(url: &[u8]) -> bool {
    if url
        .iter()
        .any(|&b| b.is_ascii_control() || b == b'%' || b == b'\\')
    {
        return false;
    }
    if url.starts_with(b"./") || url.starts_with(b"../") {
        let mut rest = url;
        while let Some(after) = rest
            .strip_prefix(b"./")
            .or_else(|| rest.strip_prefix(b"../"))
        {
            rest = after;
        }
        return !matches!(rest.first(), Some(b':' | b'/'));
    }
    let web = [&b"http"[..], b"https", b"ftp", b"ftps"]
        .into_iter()
        .any(|scheme| {
            url.split_at_checked(scheme.len())
                .is_some_and(|(start, rest)| {
                    start.eq_ignore_ascii_case(scheme) && matches!(rest.first(), None | Some(b':'))
                })
        });
    // Anything else, but for a remote helper's `<name>::`, is taken.
    if !web && !url.windows(2).any(|w| w == b"::") {
        return true;
    }
    is_plain_web_url(url)
}

/// `<scheme>://[<user>@]<host>[:<port>][/<path>]` with nothing unusual in
/// any part.
fn is_plain_web_url(url: &[u8]) -> bool {
    let Some(rest) = [&b"http://"[..], b"https://", b"ftp://", b"ftps://"]
        .into_iter()
        .find_map(|scheme| url.strip_prefix(scheme))
    else {
        return false;
    };
    let word = |part: &[u8], more: &[u8]| {
        !part.is_empty()
            && part
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || more.contains(&b))
    };
    let slash = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
    let (mut host, path) = rest.split_at(slash);
    if let Some(at) = host.iter().position(|&b| b == b'@') {
        if !word(&host[..at], b"_.") {
            return false;
        }
        host = &host[at + 1..];
    }
    if let Some(colon) = host.iter().position(|&b| b == b':') {
        let port = &host[colon + 1..];
        let number = std::str::from_utf8(port)
            .ok()
            .and_then(|port| port.parse::<u16>().ok());
        if !port.iter().all(u8::is_ascii_digit) || port.starts_with(b"0") || number.is_none() {
            return false;
        }
        host = &host[..colon];
    }
    host.split(|&b| b == b'.').all(|label| word(label, b""))
        && path.split(|&b| b == b'/').all(|segment| {
            segment != b"." && segment != b".." && (segment.is_empty() || word(segment, b"_.~+"))
        })
}
