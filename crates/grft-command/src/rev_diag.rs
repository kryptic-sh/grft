//! Shared revision diagnostics, object resolution, and OID abbreviation helpers.

use std::fs;
use std::io::Write;

use grft_core::hash::ObjectId;
use grft_core::object::{
    ObjectType,
    Tag,
};
use grft_core::odb::{
    Odb,
    OdbError,
};
use grft_core::refs::RefStore;
use grft_core::repo::{
    self,
    Repository,
    path,
};
use grft_core::revision::{
    RevisionError,
    resolve_single_with_cwd,
};

use crate::{
    MIN_ABBREV_LEN,
    fatal_bytes,
    format_oid,
};

/// Formats `oid` as lowercase hex, abbreviated using `odb` when `abbrev` is `Some(min_len)`.
pub fn format_odb_oid(
    odb: &Odb,
    oid: &ObjectId,
    abbrev: Option<usize>,
) -> Result<String, OdbError> {
    let len = match abbrev {
        Some(min_len) => Some(odb.shortest_unique_prefix_len(oid, min_len)?),
        None => None,
    };
    Ok(format_oid(oid, len))
}

/// Parses `--abbrev=<n>` values (`0` means full OID, negative clamps to `MIN_ABBREV_LEN`).
pub fn parse_abbrev_value(val: &[u8]) -> Option<Option<usize>> {
    let text = std::str::from_utf8(val).ok()?;
    let n: i64 = text.parse().ok()?;
    if n == 0 {
        Some(None)
    } else if n < 0 {
        Some(Some(MIN_ABBREV_LEN))
    } else {
        let len = usize::try_from(n).unwrap_or(usize::MAX);
        Some(Some(len.max(MIN_ABBREV_LEN)))
    }
}

/// Returns whether `repo_rel` (relative to the repository root) exists in the
/// working tree.
pub fn path_exists_in_worktree_rel(repo: &Repository, repo_rel: &[u8]) -> bool {
    let Some(work_tree) = repo.work_tree() else {
        return false;
    };
    if repo_rel.is_empty() {
        return false;
    }
    let joined = path::join(work_tree, repo_rel);
    path::to_os(&joined).is_ok_and(|os_path| fs::symlink_metadata(os_path.as_ref()).is_ok())
}

/// Resolves a single `<object>` / `<tree-ish>` argument using
/// [`resolve_single_with_cwd`], emitting git's ambiguity warning and exact
/// failure messages on `stderr`.
pub fn resolve_object_arg(
    odb: &Odb,
    store: &RefStore,
    repo: &Repository,
    arg: &[u8],
    stderr: &mut dyn Write,
) -> Result<ObjectId, u8> {
    match resolve_single_with_cwd(odb, store, repo.prefix(), arg) {
        Ok(res) => {
            if res.ref_ambiguous {
                let msg = [b"refname '", arg, b"' is ambiguous."].concat();
                let _ = stderr.write_all(&repo::report_line("warning", &msg));
            }
            Ok(res.oid)
        }
        Err(err) => Err(report_single_object_error(odb, repo, arg, &err, stderr)),
    }
}

/// Emits git's error message for a failed single-object lookup (`cat-file`,
/// `ls-tree`) and returns [`crate::FATAL`].
pub fn report_single_object_error(
    odb: &Odb,
    repo: &Repository,
    arg: &[u8],
    err: &RevisionError,
    stderr: &mut dyn Write,
) -> u8 {
    match err {
        RevisionError::Odb(OdbError::Shallow(err)) => {
            fatal_bytes(stderr, err.to_string().as_bytes())
        }
        RevisionError::AmbiguousObjectId { prefix, candidates } => {
            report_ambiguous_oid(odb, repo, prefix, candidates, stderr);
            fatal_bytes(stderr, &[b"Not a valid object name ", arg].concat())
        }
        RevisionError::InvalidObjectType {
            expected, actual, ..
        } => {
            report_invalid_object_type(arg, expected, *actual, stderr);
            fatal_bytes(stderr, &[b"Not a valid object name ", arg].concat())
        }
        RevisionError::PathNotFound(raw_path) | RevisionError::PathNotATree(raw_path) => {
            let msg = format_tree_path_not_found(repo, arg, raw_path);
            fatal_bytes(stderr, &msg)
        }
        RevisionError::PathOutsideWorktree(raw_path) => {
            let msg = format_path_outside_worktree(repo, raw_path);
            fatal_bytes(stderr, &msg)
        }
        RevisionError::ReflogOutOfRange { refname, count, .. } => {
            let msg = format_reflog_out_of_range(arg, refname, *count);
            fatal_bytes(stderr, &msg)
        }
        _ => fatal_bytes(stderr, &[b"Not a valid object name ", arg].concat()),
    }
}

/// Writes git's `error: short object ID ... is ambiguous` and `hint:` candidate lines to `stderr`.
pub fn report_ambiguous_oid(
    odb: &Odb,
    repo: &Repository,
    prefix: &[u8],
    candidates: &[ObjectId],
    stderr: &mut dyn Write,
) {
    let err_msg = [b"short object ID ", prefix, b" is ambiguous"].concat();
    let _ = stderr.write_all(&repo::report_line("error", &err_msg));
    let _ = stderr.write_all(&repo::report_line("hint", b"The candidates are:"));

    let abbrev = repo.abbrev();
    let mut entries: Vec<(u8, ObjectId, Vec<u8>)> = candidates
        .iter()
        .map(|&oid| describe_candidate(odb, oid, abbrev))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    for (_, _, line) in entries {
        let mut hint = Vec::with_capacity(2 + line.len());
        hint.extend_from_slice(b"  ");
        hint.extend_from_slice(&line);
        let _ = stderr.write_all(&repo::report_line("hint", &hint));
    }
}

fn describe_candidate(odb: &Odb, oid: ObjectId, abbrev: Option<usize>) -> (u8, ObjectId, Vec<u8>) {
    let short_hex = format_odb_oid(odb, &oid, abbrev).unwrap_or_else(|_| format_oid(&oid, abbrev));

    let Ok(obj) = odb.read_object(&oid) else {
        let line = format!("{short_hex} [bad object]");
        return (4, oid, line.into_bytes());
    };

    match obj.kind {
        ObjectType::Tag => {
            let mut line = format!("{short_hex} tag").into_bytes();
            if let Ok(tag) = Tag::parse(odb.format(), &obj.data) {
                if let Some(tagger) = tag.tagger {
                    let ymd = format_ymd(tagger.timestamp, tagger.tz_offset);
                    line.extend_from_slice(format!(" {ymd} - ").as_bytes());
                } else {
                    line.push(b' ');
                }
                line.extend_from_slice(tag.name);
            }
            (0, oid, line)
        }
        ObjectType::Commit => {
            let mut line = format!("{short_hex} commit").into_bytes();
            if let Ok(commit) = odb.parse_commit(&oid, &obj.data) {
                let ymd = format_ymd(commit.author.timestamp, commit.author.tz_offset);
                let subject = first_line(commit.message);
                line.extend_from_slice(format!(" {ymd} - ").as_bytes());
                line.extend_from_slice(subject);
            }
            (1, oid, line)
        }
        ObjectType::Tree => (2, oid, format!("{short_hex} tree").into_bytes()),
        ObjectType::Blob => (3, oid, format!("{short_hex} blob").into_bytes()),
    }
}

fn first_line(msg: &[u8]) -> &[u8] {
    let end = msg.iter().position(|&b| b == b'\n').unwrap_or(msg.len());
    msg[..end].strip_suffix(b"\r").unwrap_or(&msg[..end])
}

fn format_ymd(timestamp: i64, tz_offset: &[u8]) -> String {
    let offset_secs = parse_tz_offset_secs(tz_offset);
    let local_ts = timestamp.saturating_add(offset_secs);
    let days = local_ts.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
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

/// Howard Hinnant's `civil_from_days` algorithm (days since 1970-01-01).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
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

/// Writes `error: <spec>: expected <expected> type, but the object dereferences to <actual> type`.
pub fn report_invalid_object_type(
    spec: &[u8],
    expected: &str,
    actual: ObjectType,
    stderr: &mut dyn Write,
) {
    let expected = if expected == "tree-ish" {
        "tree"
    } else {
        expected
    };
    let msg = [
        spec,
        b": expected ",
        expected.as_bytes(),
        b" type, but the object dereferences to ",
        actual.as_bytes(),
        b" type",
    ]
    .concat();
    let _ = stderr.write_all(&repo::report_line("error", &msg));
}

/// Formats `path '<display_path>' does not exist in '<rev>'` (or `exists on disk, but not in '<rev>'`).
pub fn format_tree_path_not_found(repo: &Repository, full_arg: &[u8], raw_path: &[u8]) -> Vec<u8> {
    let rev_part = if full_arg.len() > raw_path.len()
        && full_arg[full_arg.len() - raw_path.len() - 1] == b':'
    {
        &full_arg[..full_arg.len() - raw_path.len() - 1]
    } else {
        full_arg
    };

    let display_path = if raw_path.starts_with(b"./") || raw_path.starts_with(b"../") {
        let mut stack: Vec<&[u8]> = repo
            .prefix()
            .unwrap_or_default()
            .split(|&b| b == b'/')
            .filter(|c| !c.is_empty() && *c != b".")
            .collect();
        let trailing_slash = raw_path.ends_with(b"/");
        let trimmed = raw_path.strip_suffix(b"/").unwrap_or(raw_path);
        for comp in trimmed.split(|&b| b == b'/') {
            match comp {
                b"" | b"." => {}
                b".." => {
                    stack.pop();
                }
                _ => stack.push(comp),
            }
        }
        let mut joined = stack.join(&b'/');
        if trailing_slash && !joined.is_empty() {
            joined.push(b'/');
        }
        joined
    } else {
        raw_path.to_vec()
    };

    if path_exists_in_worktree_rel(repo, &display_path) {
        [
            b"path '",
            display_path.as_slice(),
            b"' exists on disk, but not in '",
            rev_part,
            b"'",
        ]
        .concat()
    } else {
        [
            b"path '",
            display_path.as_slice(),
            b"' does not exist in '",
            rev_part,
            b"'",
        ]
        .concat()
    }
}

/// Formats `'<raw_path>' is outside repository at '<work_tree>'`.
pub fn format_path_outside_worktree(repo: &Repository, raw_path: &[u8]) -> Vec<u8> {
    let root = repo.work_tree().unwrap_or_else(|| repo.git_dir());
    [b"'", raw_path, b"' is outside repository at '", root, b"'"].concat()
}

/// Formats `log for '<name>' only has <count> entries`.
pub fn format_reflog_out_of_range(full_arg: &[u8], refname: &[u8], count: usize) -> Vec<u8> {
    let display = if full_arg.starts_with(b"@{") {
        refname.strip_prefix(b"refs/heads/").unwrap_or(refname)
    } else if let Some(pos) = full_arg.windows(2).position(|w| w == b"@{") {
        &full_arg[..pos]
    } else {
        refname
    };
    let tail = format!("' only has {count} entries");
    [b"log for '", display, tail.as_bytes()].concat()
}

/// Emits git's `ambiguous argument '<arg>': unknown revision or path not in the working tree.`
/// fatal diagnostic and returns [`crate::FATAL`].
pub fn ambiguous_argument_fatal(arg: &[u8], stderr: &mut dyn Write) -> u8 {
    let msg = [
        b"ambiguous argument '",
        arg,
        b"': unknown revision or path not in the working tree.\n\
          Use '--' to separate paths from revisions, like this:\n\
          'git <command> [<revision>...] -- [<file>...]'",
    ]
    .concat();
    fatal_bytes(stderr, &msg)
}
