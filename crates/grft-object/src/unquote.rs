//! Reading git's C-style quoting of a path, the reverse of
//! [`quote_path_c_style`](crate::quote_path_c_style).

/// The bytes that `quoted`, which starts with `"`, stands for up to the
/// closing `"`, and what follows that. `None` if there is no closing quote
/// or an escape git does not know.
pub fn unquote_c_style(quoted: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut rest = quoted.strip_prefix(b"\"")?;
    let mut out = Vec::new();
    loop {
        let (&byte, after) = rest.split_first()?;
        rest = after;
        match byte {
            b'"' => return Some((out, rest)),
            b'\\' => {
                let (&escape, after) = rest.split_first()?;
                rest = after;
                out.push(match escape {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    b'\\' | b'"' => escape,
                    // Three octal digits, of a value a byte holds.
                    b'0'..=b'3' => {
                        let ([second @ b'0'..=b'7', third @ b'0'..=b'7'], after) =
                            rest.split_first_chunk()?
                        else {
                            return None;
                        };
                        rest = after;
                        ((escape - b'0') << 6) | ((second - b'0') << 3) | (third - b'0')
                    }
                    _ => return None,
                });
            }
            byte => out.push(byte),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::unquote_c_style;

    /// As `git hash-object --stdin-paths` read these lines in git 2.56.1.
    #[test]
    fn lines_git_reads() {
        for (line, path) in [
            (&br#""sub/a""#[..], &b"sub/a"[..]),
            (br#""sub/a"x"#, b"sub/a"),
            (br#""\101""#, b"A"),
            (br#""a\"b""#, b"a\"b"),
            (br#""\a\b\f\n\r\t\v\\""#, b"\x07\x08\x0c\n\r\t\x0b\\"),
        ] {
            let got = unquote_c_style(line).map(|(path, _)| path);
            assert_eq!(got.as_deref(), Some(path), "{line:?}");
        }
    }

    #[test]
    fn lines_git_calls_badly_quoted() {
        for line in [
            &b"\""[..],
            br#""unterminated"#,
            br#""bad\q""#,
            br#""\1""#,
            br#""\18""#,
            br#""\378""#,
            br#""\400""#,
            br#""x\"#,
        ] {
            assert!(unquote_c_style(line).is_none(), "{line:?}");
        }
    }

    #[test]
    fn what_follows_the_closing_quote_is_left() {
        let got = unquote_c_style(br#""a"text x"#);
        assert_eq!(got, Some((b"a".to_vec(), &b"text x"[..])));
    }
}
