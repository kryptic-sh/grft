//! The message of a commit or tag, split into subject, body and signature as
//! git splits it for a ref, which is not how `log` does.

const SIGNATURE_STARTS: &[&[u8]] = &[
    b"-----BEGIN PGP SIGNATURE-----",
    b"-----BEGIN PGP MESSAGE-----",
    b"-----BEGIN SSH SIGNATURE-----",
    b"-----BEGIN SIGNED MESSAGE-----",
];

/// The parts of one message.
pub(super) struct Message<'a> {
    /// Everything after the headers, less leading line feeds.
    pub contents: &'a [u8],
    /// Where the last signature line starts, or the end.
    signature: usize,
}

impl<'a> Message<'a> {
    /// The message of the object whose content is `object`.
    pub(super) fn of(object: &'a [u8]) -> Self {
        let mut contents = object
            .windows(2)
            .position(|pair| pair == b"\n\n")
            .map_or(&[][..], |at| &object[at + 2..]);
        while let [b'\n', rest @ ..] = contents {
            contents = rest;
        }
        let mut signature = contents.len();
        let mut at = 0;
        for line in contents.split_inclusive(|&b| b == b'\n') {
            if SIGNATURE_STARTS.iter().any(|start| line.starts_with(start)) {
                signature = at;
            }
            at += line.len();
        }
        Self {
            contents,
            signature,
        }
    }

    pub(super) fn signature(&self) -> &'a [u8] {
        &self.contents[self.signature..]
    }

    /// Where the subject ends: at the first blank line, one with bare line
    /// feeds before one with `\r\n` wherever each is, and never past the
    /// signature.
    fn subject_end(&self) -> usize {
        let find = |blank: &[u8]| {
            self.contents
                .windows(blank.len())
                .position(|window| window == blank)
        };
        find(b"\n\n")
            .or_else(|| find(b"\r\n\r\n"))
            .map_or(self.signature, |at| at.min(self.signature))
    }

    /// The subject on one line: its last line ends dropped, and each other
    /// one a space.
    pub(super) fn subject(&self) -> Vec<u8> {
        let mut text = &self.contents[..self.subject_end()];
        while let [rest @ .., b'\r' | b'\n'] = text {
            text = rest;
        }
        let mut subject = Vec::with_capacity(text.len());
        for (index, line) in text.split(|&b| b == b'\n').enumerate() {
            if index > 0 {
                subject.push(b' ');
            }
            // The last line has no `\r` left to drop.
            subject.extend_from_slice(line.strip_suffix(b"\r").unwrap_or(line));
        }
        subject
    }

    /// Where the body starts: after the subject and any line ends.
    fn body_start(&self) -> usize {
        let end = self.subject_end();
        let blank = self.contents[end..]
            .iter()
            .take_while(|&&b| matches!(b, b'\r' | b'\n'))
            .count();
        end + blank
    }

    /// The body, signature included.
    pub(super) fn body(&self) -> &'a [u8] {
        &self.contents[self.body_start()..]
    }

    /// The body without the signature.
    pub(super) fn unsigned_body(&self) -> &'a [u8] {
        let start = self.body_start();
        &self.contents[start..self.signature.max(start)]
    }

    /// The first `count` lines before the signature, each after the first
    /// indented by four spaces.
    pub(super) fn lines(&self, count: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let lines = self.contents[..self.signature].split_inclusive(|&b| b == b'\n');
        for (index, line) in (0..count).zip(lines) {
            if index > 0 {
                out.extend_from_slice(b"\n    ");
            }
            out.extend_from_slice(line.strip_suffix(b"\n").unwrap_or(line));
        }
        out
    }
}
