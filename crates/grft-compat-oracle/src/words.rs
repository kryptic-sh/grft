//! Splitting a case's command line into argv words.

/// Split `line` into words the way a POSIX shell would for the subset the
/// corpus uses: blanks separate words, `'...'` is literal, `"..."` keeps
/// blanks and takes `\"` and `\\` as escapes, and a backslash outside quotes
/// escapes the next character. Nothing is expanded.
pub fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err(format!("unterminated ' in {line:?}")),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => word.push(c),
                            Some(c) => {
                                word.push('\\');
                                word.push(c);
                            }
                            None => return Err(format!("unterminated \" in {line:?}")),
                        },
                        Some(c) => word.push(c),
                        None => return Err(format!("unterminated \" in {line:?}")),
                    }
                }
            }
            '\\' => {
                in_word = true;
                match chars.next() {
                    Some(c) => word.push(c),
                    None => return Err(format!("trailing \\ in {line:?}")),
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::split_words;

    fn split(line: &str) -> Vec<String> {
        split_words(line).unwrap()
    }

    #[test]
    fn blanks_separate_words() {
        assert_eq!(split("  cat-file\t-p  HEAD "), ["cat-file", "-p", "HEAD"]);
        assert!(split("   ").is_empty());
    }

    #[test]
    fn single_quotes_are_literal() {
        assert_eq!(split(r"commit -m 'a \ b'"), ["commit", "-m", r"a \ b"]);
    }

    #[test]
    fn double_quotes_take_two_escapes() {
        assert_eq!(
            split(r#"-m "say \"hi\" \\ \n""#),
            ["-m", r#"say "hi" \ \n"#]
        );
    }

    #[test]
    fn quotes_join_the_word_around_them() {
        assert_eq!(split(r#"--format='%H '"%s""#), ["--format=%H %s"]);
        assert_eq!(split("''"), [""]);
    }

    #[test]
    fn a_backslash_escapes_outside_quotes() {
        assert_eq!(split(r"a\ b c"), ["a b", "c"]);
    }

    #[test]
    fn unterminated_input_is_an_error() {
        assert!(split_words("'open").is_err());
        assert!(split_words("\"open").is_err());
        assert!(split_words("end\\").is_err());
    }
}
