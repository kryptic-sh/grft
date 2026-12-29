//! git's ANSI color parser (`--type=color`): foreground, background, and
//! attributes formatted into the SGR escape sequence git 2.56.1 prints.

use std::fmt::Write as _;

use crate::Lossy;

/// Why git refuses a color value. `Display` is git's `error:` line.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ColorError {
    /// Not a valid color name, number, `#rgb`/`#rrggbb` hex triple, or
    /// attribute, or more than two colors were given.
    #[error("invalid color value: {}", Lossy(.0))]
    Invalid(Vec<u8>),
}

/// A parsed slot color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Color {
    Normal,
    Default,
    Palette(u8),
    Rgb(u8, u8, u8),
}

impl Color {
    fn write_sgr(self, out: &mut String, background: bool, need_sep: &mut bool) {
        let base = if background { 40 } else { 30 };
        match self {
            Self::Normal => {}
            Self::Default => {
                sep(out, need_sep);
                let _ = write!(out, "{}", base + 9);
            }
            Self::Palette(n) if n < 8 => {
                sep(out, need_sep);
                let _ = write!(out, "{}", base + n);
            }
            Self::Palette(n) if n < 16 => {
                sep(out, need_sep);
                let _ = write!(out, "{}", base + 60 + (n - 8));
            }
            Self::Palette(n) => {
                sep(out, need_sep);
                let _ = write!(out, "{};5;{n}", base + 8);
            }
            Self::Rgb(r, g, b) => {
                sep(out, need_sep);
                let _ = write!(out, "{};2;{r};{g};{b}", base + 8);
            }
        }
    }
}

fn sep(out: &mut String, need_sep: &mut bool) {
    if *need_sep {
        out.push(';');
    }
    *need_sep = true;
}

/// Attribute bitmasks in the order git emits their SGR codes.
const ATTRS: &[(&[u8], u16, u8)] = &[
    (b"bold", 1 << 0, 1),
    (b"dim", 1 << 1, 2),
    (b"italic", 1 << 2, 3),
    (b"ul", 1 << 3, 4),
    (b"blink", 1 << 4, 5),
    (b"reverse", 1 << 5, 7),
    (b"strike", 1 << 6, 9),
];

const NO_ATTRS: &[(&[u8], u16, u8)] = &[
    (b"nobold", 1 << 7, 22),
    (b"no-bold", 1 << 7, 22),
    (b"nodim", 1 << 7, 22),
    (b"no-dim", 1 << 7, 22),
    (b"noitalic", 1 << 8, 23),
    (b"no-italic", 1 << 8, 23),
    (b"noul", 1 << 9, 24),
    (b"no-ul", 1 << 9, 24),
    (b"noblink", 1 << 10, 25),
    (b"no-blink", 1 << 10, 25),
    (b"noreverse", 1 << 11, 27),
    (b"no-reverse", 1 << 11, 27),
    (b"nostrike", 1 << 12, 29),
    (b"no-strike", 1 << 12, 29),
];

const NAMED_COLORS: &[(&[u8], u8)] = &[
    (b"black", 0),
    (b"red", 1),
    (b"green", 2),
    (b"yellow", 3),
    (b"blue", 4),
    (b"magenta", 5),
    (b"cyan", 6),
    (b"white", 7),
    (b"brightblack", 8),
    (b"brightred", 9),
    (b"brightgreen", 10),
    (b"brightyellow", 11),
    (b"brightblue", 12),
    (b"brightmagenta", 13),
    (b"brightcyan", 14),
    (b"brightwhite", 15),
];

/// Parse a git color configuration value into its ANSI SGR escape sequence.
///
/// An empty or `normal`-only value produces an empty string, as git does.
///
/// # Errors
///
/// Returns [`ColorError::Invalid`] if any token is unrecognized, out of range
/// (outside `-1..=255`), or if more than two colors (foreground and background)
/// are specified.
pub fn parse_color(value: &[u8]) -> Result<String, ColorError> {
    let invalid = || ColorError::Invalid(value.to_vec());
    let mut fg: Option<Color> = None;
    let mut bg: Option<Color> = None;
    let mut attrs: u16 = 0;
    let mut has_reset = false;

    for word in value
        .split(|&b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        .filter(|w| !w.is_empty())
    {
        if word.eq_ignore_ascii_case(b"reset") {
            has_reset = true;
            continue;
        }
        if let Some(&(_, bit, _)) = ATTRS
            .iter()
            .chain(NO_ATTRS)
            .find(|&&(name, _, _)| name == word)
        {
            attrs |= bit;
            continue;
        }
        let color = parse_single_color(word).ok_or_else(invalid)?;
        if fg.is_none() {
            fg = Some(color);
        } else if bg.is_none() {
            bg = Some(color);
        } else {
            return Err(invalid());
        }
    }

    let fg = fg.unwrap_or(Color::Normal);
    let bg = bg.unwrap_or(Color::Normal);
    if !has_reset && attrs == 0 && fg == Color::Normal && bg == Color::Normal {
        return Ok(String::new());
    }

    let mut out = String::from("\x1b[");
    let mut need_sep = has_reset;
    for &(_, bit, code) in ATTRS {
        if attrs & bit != 0 {
            sep(&mut out, &mut need_sep);
            let _ = write!(out, "{code}");
        }
    }
    // Deduplicate bit masks for `NO_ATTRS` (`nobold` and `nodim` share SGR 22).
    for &(bit, code) in &[
        (1 << 7, 22u8),
        (1 << 8, 23),
        (1 << 9, 24),
        (1 << 10, 25),
        (1 << 11, 27),
        (1 << 12, 29),
    ] {
        if attrs & bit != 0 {
            sep(&mut out, &mut need_sep);
            let _ = write!(out, "{code}");
        }
    }
    fg.write_sgr(&mut out, false, &mut need_sep);
    bg.write_sgr(&mut out, true, &mut need_sep);
    out.push('m');
    Ok(out)
}

fn parse_single_color(word: &[u8]) -> Option<Color> {
    if word.eq_ignore_ascii_case(b"normal") {
        return Some(Color::Normal);
    }
    if word.eq_ignore_ascii_case(b"default") {
        return Some(Color::Default);
    }
    if let Some(&(_, idx)) = NAMED_COLORS
        .iter()
        .find(|&&(name, _)| word.eq_ignore_ascii_case(name))
    {
        return Some(Color::Palette(idx));
    }
    if let Some(hex) = word.strip_prefix(b"#") {
        return parse_hex_color(hex);
    }
    parse_palette_number(word)
}

fn parse_hex_color(hex: &[u8]) -> Option<Color> {
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    match *hex {
        [r, g, b] => Some(Color::Rgb(
            nibble(r)? * 0x11,
            nibble(g)? * 0x11,
            nibble(b)? * 0x11,
        )),
        [r1, r2, g1, g2, b1, b2] => Some(Color::Rgb(
            (nibble(r1)? << 4) | nibble(r2)?,
            (nibble(g1)? << 4) | nibble(g2)?,
            (nibble(b1)? << 4) | nibble(b2)?,
        )),
        _ => None,
    }
}

fn parse_palette_number(word: &[u8]) -> Option<Color> {
    let (negative, digits) = match word.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, word),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut val: i32 = 0;
    for &d in digits {
        val = val.checked_mul(10)?.checked_add(i32::from(d - b'0'))?;
        // Stop early on huge numbers, though still validate remaining digits above.
        if val > 256 {
            return None;
        }
    }
    let signed = if negative { -val } else { val };
    if signed == -1 {
        Some(Color::Normal)
    } else {
        u8::try_from(signed).ok().map(Color::Palette)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_normal_produce_empty_string() {
        for input in [
            "",
            "   ",
            "\t\r\n",
            "normal",
            "normal normal",
            "-1",
            "-1 -1",
        ] {
            assert_eq!(parse_color(input.as_bytes()).unwrap(), "", "{input:?}");
        }
    }

    #[test]
    fn standard_and_bright_colors_and_reset() {
        assert_eq!(parse_color(b"reset").unwrap(), "\x1b[m");
        assert_eq!(parse_color(b"reset reset").unwrap(), "\x1b[m");
        assert_eq!(parse_color(b"reset bold red").unwrap(), "\x1b[;1;31m");
        assert_eq!(parse_color(b"red reset blue").unwrap(), "\x1b[;31;44m");
        assert_eq!(parse_color(b"default red").unwrap(), "\x1b[39;41m");
        assert_eq!(parse_color(b"red default").unwrap(), "\x1b[31;49m");
        assert_eq!(parse_color(b"brightred").unwrap(), "\x1b[91m");
        assert_eq!(parse_color(b"black brightwhite").unwrap(), "\x1b[30;107m");
        assert_eq!(parse_color(b"normal brightred").unwrap(), "\x1b[101m");
    }

    #[test]
    fn numeric_and_hex_colors() {
        assert_eq!(parse_color(b"-0").unwrap(), "\x1b[30m");
        assert_eq!(parse_color(b"+0").unwrap(), "\x1b[30m");
        assert_eq!(parse_color(b"0000000000005").unwrap(), "\x1b[35m");
        assert_eq!(parse_color(b"8").unwrap(), "\x1b[90m");
        assert_eq!(parse_color(b"15").unwrap(), "\x1b[97m");
        assert_eq!(parse_color(b"16").unwrap(), "\x1b[38;5;16m");
        assert_eq!(parse_color(b"123 +234").unwrap(), "\x1b[38;5;123;48;5;234m");
        assert_eq!(parse_color(b"#fff").unwrap(), "\x1b[38;2;255;255;255m");
        assert_eq!(
            parse_color(b"#123456 bold #abcdef").unwrap(),
            "\x1b[1;38;2;18;52;86;48;2;171;205;239m"
        );
    }

    #[test]
    fn attributes_are_deduplicated_and_ordered() {
        assert_eq!(
            parse_color(b"strike italic reverse blink ul dim bold").unwrap(),
            "\x1b[1;2;3;4;5;7;9m"
        );
        assert_eq!(
            parse_color(b"no-strike no-reverse noblink no-ul noitalic nodim nobold").unwrap(),
            "\x1b[22;23;24;25;27;29m"
        );
        assert_eq!(parse_color(b"bold nobold").unwrap(), "\x1b[1;22m");
    }

    #[test]
    fn color_names_and_reset_are_case_insensitive_while_attributes_are_lowercase() {
        assert_eq!(parse_color(b"RESET").unwrap(), "\x1b[m");
        assert_eq!(parse_color(b"NORMAL").unwrap(), "");
        assert_eq!(parse_color(b"DEFAULT").unwrap(), "\x1b[39m");
        assert_eq!(parse_color(b"Red BrightCyan").unwrap(), "\x1b[31;106m");
        assert_eq!(parse_color(b"bold BrIgHtReD").unwrap(), "\x1b[1;91m");
        assert!(parse_color(b"Bold red").is_err());
        assert!(parse_color(b"NoBold").is_err());
    }

    #[test]
    fn invalid_colors_are_refused() {
        for bad in [
            "256",
            "-2",
            "0x10",
            "12a",
            "99999999999999999999999",
            "BoLd",
            "brightdefault",
            "#1234567",
            "#12345g",
            "red blue green",
            "red normal blue",
            "red\x0bblue",
            "red\x0cblue",
        ] {
            assert_eq!(
                parse_color(bad.as_bytes()).unwrap_err().to_string(),
                format!("invalid color value: {bad}")
            );
        }
    }
}
