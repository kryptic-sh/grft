//! A commit message's subject, body and indented form.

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

#[cfg(test)]
mod tests {
    use super::*;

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
