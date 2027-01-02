//! A commit message's subject, body and indented form.

fn is_blank_line(line: &[u8]) -> bool {
    line.iter().all(|&b| matches!(b, b' ' | b'\t' | b'\r'))
}

fn trimmed_message_lines(message: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = message
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .collect();
    let text = |line: &&[u8]| !is_blank_line(line);
    let end = lines.iter().rposition(text).map_or(0, |at| at + 1);
    lines.truncate(end);
    let start = lines.iter().position(text).unwrap_or(0);
    lines.drain(..start);
    lines
}

pub(super) fn write_indented_message(
    message: &[u8],
    first_paragraph_only: bool,
    out: &mut Vec<u8>,
) {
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
        subject.extend_from_slice(trim_line_end(line));
    }
    subject
}

/// A line without the white space git drops from its end in a subject.
fn trim_line_end(mut line: &[u8]) -> &[u8] {
    while let [rest @ .., b' ' | b'\t' | b'\r' | b'\n'] = line {
        line = rest;
    }
    line
}

/// The subject as a file name (`%f`): the first line of the subject, with
/// each run of other bytes than ASCII letters, digits, `.` and `_` as one
/// `-`, runs of `.` as one, and no `.` or `-` at the end.
pub(super) fn sanitized_subject(message: &[u8]) -> Vec<u8> {
    let line = trimmed_message_lines(message)
        .first()
        .copied()
        .unwrap_or_default();
    let mut out: Vec<u8> = Vec::new();
    let mut gap = false;
    for &b in line {
        if b.is_ascii_alphanumeric() || b == b'.' || b == b'_' {
            if gap && !out.is_empty() {
                out.push(b'-');
            }
            gap = false;
            if b != b'.' || out.last() != Some(&b'.') {
                out.push(b);
            }
        } else {
            gap = true;
        }
    }
    while matches!(out.last(), Some(b'.' | b'-')) {
        out.pop();
    }
    out
}

/// Extracts the commit message body (`%b`): every byte after the first
/// paragraph and the blank lines that follow it.
pub fn commit_body(message: &[u8]) -> Vec<u8> {
    let mut rest = message;
    let mut next_line = |blank: bool| {
        while !rest.is_empty() {
            let len = rest
                .iter()
                .position(|&b| b == b'\n')
                .map_or(rest.len(), |end| end + 1);
            let line = &rest[..len];
            if is_blank_line(line.strip_suffix(b"\n").unwrap_or(line)) != blank {
                break;
            }
            rest = &rest[len..];
        }
        rest
    };
    // Leading blank lines, the subject, the blank lines after it.
    next_line(true);
    next_line(false);
    next_line(true).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_subject_and_body_trim_blanks_and_unwrap_subject() {
        let msg = b"\n\n   \nFirst line\nSecond line\n\nBody 1\n\n  Indented\n\n\n";
        assert_eq!(commit_subject(msg), b"First line Second line");
        assert_eq!(commit_body(msg), b"Body 1\n\n  Indented\n\n\n");

        assert_eq!(commit_subject(b""), b"");
        assert_eq!(commit_body(b""), b"");

        assert_eq!(commit_subject(b"Only subject\n"), b"Only subject");
        assert_eq!(commit_body(b"Only subject\n"), b"");
    }

    // Expected values are git 2.56.1's for the same messages.
    #[test]
    fn subject_lines_lose_their_trailing_white_space_only() {
        assert_eq!(commit_subject(b"  x\ty  \nl2 \r\n"), b"  x\ty l2");
        assert_eq!(commit_subject(b"a\x0c\x0b \n"), b"a\x0c\x0b");
        assert_eq!(commit_body(b"s\n \nb  \n\n"), b"b  \n\n");
        assert_eq!(commit_body(b"s\r\n\r\nb\r\nm\r\n"), b"b\r\nm\r\n");
    }

    // A cost quadratic in the blank lines would run for minutes here.
    #[test]
    fn many_leading_blank_lines_are_skipped_in_linear_time() {
        let mut message = vec![b'\n'; 1_000_000];
        message.extend_from_slice(b"subject\n\nbody\n");
        let started = std::time::Instant::now();
        assert_eq!(commit_subject(&message), b"subject");
        assert_eq!(commit_body(&message), b"body\n");
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }

    // Expected values are git 2.56.1's `%f` for the same messages.
    #[test]
    fn a_sanitized_subject_is_a_file_name() {
        for (message, name) in [
            (&b"first\nsecond\n"[..], &b"first"[..]),
            (b"  lead  trail  \n", b"lead-trail"),
            (b"...dots...mid..x.\n", b".dots.mid.x"),
            (b"-a- - b -\n", b"a-b"),
            (b"a . . b\n", b"a-.-.-b"),
            (b"_x_ y\n", b"_x_-y"),
            (b"a.. .\n", b"a"),
            (b"-.a\n", b".a"),
            (b"\xc3\xa9t\xc3\xa9 caf\xc3\xa9\n", b"t-caf"),
            (b"1+2=3\n", b"1-2-3"),
            (b"!!!\n", b""),
            (b"\n\n\nblank first\n", b"blank-first"),
            (b"", b""),
        ] {
            assert_eq!(sanitized_subject(message), name, "{message:?}");
        }
    }
}
