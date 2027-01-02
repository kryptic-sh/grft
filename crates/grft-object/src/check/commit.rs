//! The checks of a commit and of a tag, which share their header block and
//! their identity lines.

use grft_hash::ObjectFormat;

use super::fsck;
use crate::ObjectType;

/// The header block must end: at an empty line, or with the object's last
/// newline; and it holds no NUL.
fn check_header_block(data: &[u8]) -> Result<(), Vec<u8>> {
    for (offset, &byte) in data.iter().enumerate() {
        if byte == 0 {
            return Err(fsck(
                "nulInHeader",
                &format!("unterminated header: NUL at offset {offset}"),
            ));
        }
        if byte == b'\n' && data.get(offset + 1) == Some(&b'\n') {
            return Ok(());
        }
    }
    if data.last() == Some(&b'\n') {
        Ok(())
    } else {
        Err(fsck("unterminatedHeader", "unterminated header"))
    }
}

/// The value of the line at the start of `rest` if it starts with `name`,
/// taking the line from `rest`.
fn header<'a>(rest: &mut &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let value = rest.strip_prefix(name)?;
    let end = value
        .iter()
        .position(|&b| b == b'\n')
        .unwrap_or(value.len());
    *rest = value.get(end + 1..).unwrap_or_default();
    Some(&value[..end])
}

fn is_oid(format: ObjectFormat, value: &[u8]) -> bool {
    value.len() == format.hex_len() && value.iter().all(u8::is_ascii_hexdigit)
}

/// The checks of the `name <email> date zone` after `author`, `committer`
/// or `tagger`.
fn check_identity(line: &[u8]) -> Result<(), Vec<u8>> {
    let bad =
        |id: &str, what: &str| Err(fsck(id, &format!("invalid author/committer line - {what}")));
    let no_space_before_email = "missing space before email";
    if line.first() == Some(&b'<') {
        return bad("missingNameBeforeEmail", no_space_before_email);
    }
    let Some(open) = line.iter().position(|&b| b == b'<' || b == b'>') else {
        return bad("missingEmail", "missing email");
    };
    if line[open] == b'>' {
        return bad("badName", "bad name");
    }
    if open == 0 || line[open - 1] != b' ' {
        return bad("missingSpaceBeforeEmail", no_space_before_email);
    }
    let email = &line[open + 1..];
    let close = email.iter().position(|&b| b == b'<' || b == b'>');
    let Some(close) = close.filter(|&i| email[i] == b'>') else {
        return bad("badEmail", "bad email");
    };
    let Some(mut date) = email[close + 1..].strip_prefix(b" ") else {
        return bad("missingSpaceBeforeDate", "missing space before date");
    };
    while let [b' ' | b'\t', rest @ ..] = date {
        date = rest;
    }
    if date.first() == Some(&b'0') && date.get(1) != Some(&b' ') {
        return bad("zeroPaddedDate", "zero-padded date");
    }
    let digits = date.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return bad("badDate", "bad date");
    }
    let seconds = date[..digits].iter().try_fold(0i64, |n, &digit| {
        n.checked_mul(10)?.checked_add(i64::from(digit - b'0'))
    });
    if seconds.is_none() {
        return bad("badDateOverflow", "date causes integer overflow");
    }
    let Some(zone) = date[digits..].strip_prefix(b" ") else {
        return bad("badDate", "bad date");
    };
    match zone {
        [b'+' | b'-', hhmm @ ..] if hhmm.len() == 4 && hhmm.iter().all(u8::is_ascii_digit) => {
            Ok(())
        }
        _ => bad("badTimezone", "bad time zone"),
    }
}

pub(super) fn check_commit(format: ObjectFormat, data: &[u8]) -> Result<(), Vec<u8>> {
    check_header_block(data)?;
    let mut rest = data;
    let missing =
        |id: &str, name: &str| fsck(id, &format!("invalid format - expected '{name}' line"));
    let bad_oid =
        |id: &str, name: &str| fsck(id, &format!("invalid '{name}' line format - bad sha1"));
    let tree = header(&mut rest, b"tree ").ok_or_else(|| missing("missingTree", "tree"))?;
    if !is_oid(format, tree) {
        return Err(bad_oid("badTreeSha1", "tree"));
    }
    while let Some(parent) = header(&mut rest, b"parent ") {
        if !is_oid(format, parent) {
            return Err(bad_oid("badParentSha1", "parent"));
        }
    }
    let mut authors = 0usize;
    while let Some(author) = header(&mut rest, b"author ") {
        check_identity(author)?;
        authors += 1;
    }
    match authors {
        0 => return Err(missing("missingAuthor", "author")),
        1 => {}
        _ => {
            return Err(fsck(
                "multipleAuthors",
                "invalid format - multiple 'author' lines",
            ));
        }
    }
    let committer =
        header(&mut rest, b"committer ").ok_or_else(|| missing("missingCommitter", "committer"))?;
    check_identity(committer)?;
    // The headers hold none, so this one is in what follows them.
    if data.contains(&0) {
        return Err(fsck("nulInCommit", "NUL byte in the commit object body"));
    }
    Ok(())
}

pub(super) fn check_tag(
    format: ObjectFormat,
    data: &[u8],
    is_refname: &dyn Fn(&[u8]) -> bool,
) -> Result<Option<Vec<u8>>, Vec<u8>> {
    check_header_block(data)?;
    let mut rest = data;
    let missing =
        |id: &str, name: &str| fsck(id, &format!("invalid format - expected '{name}' line"));
    let object = header(&mut rest, b"object ").ok_or_else(|| missing("missingObject", "object"))?;
    if !is_oid(format, object) {
        return Err(fsck(
            "badObjectSha1",
            "invalid 'object' line format - bad sha1",
        ));
    }
    let kind = header(&mut rest, b"type ").ok_or_else(|| missing("missingTypeEntry", "type"))?;
    if ObjectType::from_bytes(kind).is_err() {
        return Err(fsck("badType", "invalid 'type' value"));
    }
    let name = header(&mut rest, b"tag ").ok_or_else(|| missing("missingTagEntry", "tag"))?;
    if !is_refname(&[b"refs/tags/", name].concat()) {
        let mut message = fsck("badTagName", "invalid 'tag' name: ");
        message.extend_from_slice(name);
        return Err(message);
    }
    let tagger =
        header(&mut rest, b"tagger ").ok_or_else(|| missing("missingTaggerEntry", "tagger"))?;
    match check_identity(tagger) {
        Ok(()) => Ok(None),
        // git prints what is wrong with the tagger and, where more headers
        // follow it, takes the tag all the same.
        Err(message) if has_more_headers(rest) => Ok(Some(message)),
        Err(message) => Err(message),
    }
}

/// Whether headers follow a tagger line: a line that is not empty, after
/// one signature header if there is one.
fn has_more_headers(mut rest: &[u8]) -> bool {
    if header(&mut rest, b"gpgsig ")
        .or_else(|| header(&mut rest, b"gpgsig-sha256 "))
        .is_some()
    {
        while header(&mut rest, b" ").is_some() {}
    }
    !matches!(rest, [] | [b'\n', ..])
}
