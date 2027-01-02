//! Pure, I/O-free parser for `gitrevisions` single and range syntax.

use crate::RevisionError;

/// Target type for `^{...}` peel suffixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PeelKind {
    /// `^{}`: dereference tags recursively until a non-tag object is found.
    Any,
    /// `^{commit}`: dereference tags to a commit.
    Commit,
    /// `^{tree}`: dereference tags and commits to a tree.
    Tree,
    /// `^{blob}`: dereference tags to a blob.
    Blob,
    /// `^{tag}`: ensure the object is an annotated tag without dereferencing.
    Tag,
    /// `^{object}`: verify the object exists without dereferencing.
    Object,
}

/// Commit message search pattern for `:/<text>` and `<rev>^{/<text>}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SearchPattern {
    /// Substring bytes to search for in commit messages.
    pub text: Vec<u8>,
    /// Whether `!-` negated the match (`:/!-<text>` or `^{/!-<text>}`).
    pub negated: bool,
}

/// Selector inside a `@{...}` suffix.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReflogSelector {
    /// `@{<n>}`: 0-based reflog index from newest.
    Index(usize),
    /// `@{-<n>}`: 1-based previously checked-out branch or commit.
    PrevBranch(usize),
    /// `@{upstream}` or `@{u}` (case-insensitive).
    Upstream,
    /// `@{push}` (case-insensitive).
    Push,
    /// `@{<date>}`: date/time specification.
    Date(Vec<u8>),
}

/// Base target of a revision expression before suffixes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RevBase {
    /// Explicit object ID, abbreviated object ID, refname, or `describe` output.
    Name(Vec<u8>),
    /// Bare `@` (alias for `HEAD`).
    At,
    /// Empty base before `@{...}` (implicit current branch / `HEAD`).
    Empty,
}

/// One postfix suffix applied to a revision base.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RevSuffix {
    /// `^` (`None`) or `^<n>` (`Some(n)`): nth parent, or `^0` to peel to commit.
    Parent(Option<usize>),
    /// `~` (`None`) or `~<n>` (`Some(n)`): nth first-parent ancestor.
    Ancestor(Option<usize>),
    /// `^{}` or `^{<type>}`.
    Peel(PeelKind),
    /// `^{/<text>}` or `^{/!<text>}`.
    SearchMessage(SearchPattern),
    /// `@{...}`.
    Reflog(ReflogSelector),
    /// `:<path>`: tree-relative or `./` / `../` cwd-relative path.
    Path(Vec<u8>),
}

/// A parsed single git revision expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RevSpec {
    /// `<base><suffixes...>` (for example, `HEAD~2^2` or `main:README`).
    Chain {
        /// Base object/ref name, `@`, or implicit empty base.
        base: RevBase,
        /// Suffixes applied from left to right.
        suffixes: Vec<RevSuffix>,
    },
    /// Top-level `:/<text>` search across all refs and `HEAD`.
    SearchAllRefs(SearchPattern),
    /// Index entry specification `:[<n>:]<path>`.
    IndexPath {
        /// Optional merge stage (`0..=3`, defaulting to `0` when omitted).
        stage: Option<u8>,
        /// Index path bytes.
        path: Vec<u8>,
    },
}

/// A parsed git revision or range expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RangeSpec {
    /// A single revision `<rev>`.
    Single(RevSpec),
    /// Excluded revision `^<rev>`.
    Exclude(RevSpec),
    /// Two-dot range `<left>..<right>` (omitted sides default to `HEAD`).
    TwoDot {
        /// Excluded left endpoint (`None` means `HEAD`).
        left: Option<RevSpec>,
        /// Included right endpoint (`None` means `HEAD`).
        right: Option<RevSpec>,
    },
    /// Three-dot symmetric difference `<left>...<right>` (omitted sides default to `HEAD`).
    ThreeDot {
        /// Left endpoint (`None` means `HEAD`).
        left: Option<RevSpec>,
        /// Right endpoint (`None` means `HEAD`).
        right: Option<RevSpec>,
    },
    /// `<rev>^@`: all parents of `<rev>`.
    AllParents(RevSpec),
    /// `<rev>^!`: `<rev>` excluding all of its parents.
    ExcludeParents(RevSpec),
    /// `<rev>^-<n>` (or `<rev>^-` with `n = 1`): `<rev>` excluding its nth parent.
    ExcludeNthParent {
        /// The target revision.
        rev: RevSpec,
        /// 1-based parent index (`>= 1`).
        parent: usize,
    },
}

enum ParsedChainTail {
    Single(RevSpec),
    AllParents(RevSpec),
    ExcludeParents(RevSpec),
    ExcludeNthParent { rev: RevSpec, parent: usize },
}

/// Parses a single `gitrevisions` specification without performing I/O.
///
/// # Errors
///
/// Returns [`RevisionError`] if `input` is empty, contains unclosed braces,
/// invalid peel/reflog/search syntax, overflows a numeric suffix, or uses
/// range-only notation (`^<rev>`, `..`, `...`, `^@`, `^!`, `^-`).
pub fn parse_rev_spec(input: &[u8]) -> Result<RevSpec, RevisionError> {
    if input.is_empty() {
        return Err(RevisionError::Empty);
    }
    if let Some(after_search) = input.strip_prefix(b":/") {
        return Ok(RevSpec::SearchAllRefs(parse_search_pattern(
            after_search,
            false,
            input,
        )?));
    }
    if let Some(after_colon) = input.strip_prefix(b":") {
        return parse_index_spec(after_colon, input);
    }

    match parse_chain(input, false)? {
        ParsedChainTail::Single(spec) => Ok(spec),
        _ => Err(RevisionError::InvalidSyntax {
            spec: input.to_vec(),
            reason: "range notation is not valid as a single revision",
        }),
    }
}

/// Parses a `gitrevisions` single or range specification without performing I/O.
///
/// # Errors
///
/// Returns [`RevisionError`] if `input` is empty or syntactically malformed.
pub fn parse_range_spec(input: &[u8]) -> Result<RangeSpec, RevisionError> {
    if input.is_empty() {
        return Err(RevisionError::Empty);
    }
    if input.starts_with(b":/") || input.starts_with(b":") {
        return Ok(RangeSpec::Single(parse_rev_spec(input)?));
    }
    if let Some(rest) = input.strip_prefix(b"^") {
        if rest.is_empty() {
            return Err(RevisionError::InvalidSyntax {
                spec: input.to_vec(),
                reason: "missing revision after '^'",
            });
        }
        return Ok(RangeSpec::Exclude(parse_rev_spec(rest)?));
    }

    if let Some((is_three, split_pos)) = find_range_operator(input)? {
        let left_bytes = &input[..split_pos];
        let right_bytes = &input[split_pos + if is_three { 3 } else { 2 }..];
        let left = (!left_bytes.is_empty())
            .then(|| parse_rev_spec(left_bytes))
            .transpose()?;
        let right = (!right_bytes.is_empty())
            .then(|| parse_rev_spec(right_bytes))
            .transpose()?;
        return Ok(if is_three {
            RangeSpec::ThreeDot { left, right }
        } else {
            RangeSpec::TwoDot { left, right }
        });
    }

    match parse_chain(input, true)? {
        ParsedChainTail::Single(rev) => Ok(RangeSpec::Single(rev)),
        ParsedChainTail::AllParents(rev) => Ok(RangeSpec::AllParents(rev)),
        ParsedChainTail::ExcludeParents(rev) => Ok(RangeSpec::ExcludeParents(rev)),
        ParsedChainTail::ExcludeNthParent { rev, parent } => {
            Ok(RangeSpec::ExcludeNthParent { rev, parent })
        }
    }
}

pub(crate) fn find_range_operator(input: &[u8]) -> Result<Option<(bool, usize)>, RevisionError> {
    let mut pos = 0;
    while pos < input.len() {
        if input[pos..].starts_with(b"^{") || input[pos..].starts_with(b"@{") {
            let close = find_matching_brace(input, pos + 1)?;
            pos = close + 1;
            continue;
        }
        if input[pos] == b':' {
            // Everything after `:` is a path, which may contain `..`.
            break;
        }
        if input[pos..].starts_with(b"...") {
            return Ok(Some((true, pos)));
        }
        if input[pos..].starts_with(b"..") {
            return Ok(Some((false, pos)));
        }
        pos += 1;
    }
    Ok(None)
}

fn parse_index_spec(after_colon: &[u8], full_spec: &[u8]) -> Result<RevSpec, RevisionError> {
    if after_colon.is_empty() {
        return Err(RevisionError::InvalidSyntax {
            spec: full_spec.to_vec(),
            reason: "empty index path",
        });
    }
    if after_colon.len() >= 2 && after_colon[1] == b':' && (b'0'..=b'3').contains(&after_colon[0]) {
        let stage_byte = after_colon[0];
        let path = &after_colon[2..];
        if path.is_empty() {
            return Err(RevisionError::InvalidSyntax {
                spec: full_spec.to_vec(),
                reason: "empty index path",
            });
        }
        return Ok(RevSpec::IndexPath {
            stage: Some(stage_byte - b'0'),
            path: path.to_vec(),
        });
    }
    Ok(RevSpec::IndexPath {
        stage: None,
        path: after_colon.to_vec(),
    })
}

fn parse_chain(input: &[u8], allow_trailing_range: bool) -> Result<ParsedChainTail, RevisionError> {
    let (base, mut pos) = split_base(input)?;
    let mut suffixes = Vec::new();

    while pos < input.len() {
        match input[pos] {
            b'^' => {
                if pos + 1 < input.len() && input[pos + 1] == b'{' {
                    let close = find_matching_brace(input, pos + 1)?;
                    let inner = &input[pos + 2..close];
                    suffixes.push(parse_caret_brace(inner, input)?);
                    pos = close + 1;
                } else if pos + 1 < input.len() && matches!(input[pos + 1], b'@' | b'!' | b'-') {
                    if !allow_trailing_range {
                        return Err(RevisionError::InvalidSyntax {
                            spec: input.to_vec(),
                            reason: "range notation is not valid as a single revision",
                        });
                    }
                    let rev = RevSpec::Chain { base, suffixes };
                    return parse_trailing_caret_range(rev, input, pos + 1);
                } else {
                    let (count, next) = parse_optional_usize(&input[pos + 1..], input)?;
                    suffixes.push(RevSuffix::Parent(count));
                    pos = pos + 1 + next;
                }
            }
            b'~' => {
                let (count, next) = parse_optional_usize(&input[pos + 1..], input)?;
                suffixes.push(RevSuffix::Ancestor(count));
                pos = pos + 1 + next;
            }
            b'@' => {
                if pos + 1 >= input.len() || input[pos + 1] != b'{' {
                    return Err(RevisionError::InvalidSyntax {
                        spec: input.to_vec(),
                        reason: "unexpected '@' in suffix",
                    });
                }
                let close = find_matching_brace(input, pos + 1)?;
                let inner = &input[pos + 2..close];
                let selector = parse_reflog_selector(inner, input)?;
                if matches!(selector, ReflogSelector::PrevBranch(_))
                    && (!matches!(base, RevBase::Empty) || !suffixes.is_empty())
                {
                    return Err(RevisionError::InvalidSyntax {
                        spec: input.to_vec(),
                        reason: "@{-<n>} cannot follow a reference name or suffix",
                    });
                }
                suffixes.push(RevSuffix::Reflog(selector));
                pos = close + 1;
            }
            b':' => {
                suffixes.push(RevSuffix::Path(input[pos + 1..].to_vec()));
                break;
            }
            _ => {
                return Err(RevisionError::InvalidSyntax {
                    spec: input.to_vec(),
                    reason: "unexpected trailing characters after suffix",
                });
            }
        }
    }

    Ok(ParsedChainTail::Single(RevSpec::Chain { base, suffixes }))
}

fn split_base(input: &[u8]) -> Result<(RevBase, usize), RevisionError> {
    if input.starts_with(b"@{") {
        return Ok((RevBase::Empty, 0));
    }
    if input == b"@"
        || input.starts_with(b"@@{")
        || (input.starts_with(b"@") && matches!(input[1], b'^' | b'~' | b':'))
    {
        return Ok((RevBase::At, 1));
    }

    let mut end = 0;
    while end < input.len() {
        if matches!(input[end], b'^' | b'~' | b':') || input[end..].starts_with(b"@{") {
            break;
        }
        end += 1;
    }

    let base_bytes = &input[..end];
    if base_bytes.is_empty() {
        return Err(RevisionError::InvalidSyntax {
            spec: input.to_vec(),
            reason: "missing base revision",
        });
    }
    if base_bytes.windows(2).any(|w| w == b"..") {
        return Err(RevisionError::InvalidSyntax {
            spec: input.to_vec(),
            reason: "range operator '..' is not valid in a revision name",
        });
    }
    Ok((RevBase::Name(base_bytes.to_vec()), end))
}

fn parse_trailing_caret_range(
    rev: RevSpec,
    input: &[u8],
    marker_pos: usize,
) -> Result<ParsedChainTail, RevisionError> {
    match input[marker_pos] {
        b'@' => {
            if marker_pos + 1 != input.len() {
                return Err(RevisionError::InvalidSyntax {
                    spec: input.to_vec(),
                    reason: "trailing characters after '^@'",
                });
            }
            Ok(ParsedChainTail::AllParents(rev))
        }
        b'!' => {
            if marker_pos + 1 != input.len() {
                return Err(RevisionError::InvalidSyntax {
                    spec: input.to_vec(),
                    reason: "trailing characters after '^!'",
                });
            }
            Ok(ParsedChainTail::ExcludeParents(rev))
        }
        b'-' => {
            let tail = &input[marker_pos + 1..];
            if tail.is_empty() {
                return Ok(ParsedChainTail::ExcludeNthParent { rev, parent: 1 });
            }
            if !tail.iter().all(u8::is_ascii_digit) {
                return Err(RevisionError::InvalidSyntax {
                    spec: input.to_vec(),
                    reason: "expected positive parent index after '^-'",
                });
            }
            let parent = parse_usize(tail, input)?;
            if parent == 0 {
                return Err(RevisionError::InvalidSyntax {
                    spec: input.to_vec(),
                    reason: "parent index after '^-' must be at least 1",
                });
            }
            Ok(ParsedChainTail::ExcludeNthParent { rev, parent })
        }
        _ => unreachable!("checked by caller"),
    }
}

fn parse_caret_brace(inner: &[u8], full_spec: &[u8]) -> Result<RevSuffix, RevisionError> {
    if let Some(search) = inner.strip_prefix(b"/") {
        return Ok(RevSuffix::SearchMessage(parse_search_pattern(
            search, true, full_spec,
        )?));
    }
    let kind = match inner {
        b"" => PeelKind::Any,
        b"commit" => PeelKind::Commit,
        b"tree" => PeelKind::Tree,
        b"blob" => PeelKind::Blob,
        b"tag" => PeelKind::Tag,
        b"object" => PeelKind::Object,
        _ => {
            return Err(RevisionError::InvalidPeelType {
                kind: inner.to_vec(),
            });
        }
    };
    Ok(RevSuffix::Peel(kind))
}

fn parse_search_pattern(
    raw: &[u8],
    allow_empty: bool,
    full_spec: &[u8],
) -> Result<SearchPattern, RevisionError> {
    if !allow_empty && raw.is_empty() {
        return Err(RevisionError::InvalidSyntax {
            spec: full_spec.to_vec(),
            reason: "empty commit message search pattern",
        });
    }
    if let Some(after_bang) = raw.strip_prefix(b"!") {
        if let Some(neg) = after_bang.strip_prefix(b"-") {
            return Ok(SearchPattern {
                text: neg.to_vec(),
                negated: true,
            });
        }
        if let Some(lit) = after_bang.strip_prefix(b"!") {
            let mut text = Vec::with_capacity(1 + lit.len());
            text.push(b'!');
            text.extend_from_slice(lit);
            return Ok(SearchPattern {
                text,
                negated: false,
            });
        }
        return Err(RevisionError::InvalidSyntax {
            spec: full_spec.to_vec(),
            reason: "reserved '!' modifier in commit message search",
        });
    }
    Ok(SearchPattern {
        text: raw.to_vec(),
        negated: false,
    })
}

fn parse_reflog_selector(inner: &[u8], full_spec: &[u8]) -> Result<ReflogSelector, RevisionError> {
    if inner.is_empty() {
        return Err(RevisionError::InvalidSyntax {
            spec: full_spec.to_vec(),
            reason: "empty '@{}' selector",
        });
    }
    if inner.eq_ignore_ascii_case(b"upstream") || inner.eq_ignore_ascii_case(b"u") {
        return Ok(ReflogSelector::Upstream);
    }
    if inner.eq_ignore_ascii_case(b"push") {
        return Ok(ReflogSelector::Push);
    }
    if let Some(neg_digits) = inner.strip_prefix(b"-")
        && !neg_digits.is_empty()
        && neg_digits.iter().all(u8::is_ascii_digit)
    {
        let n = parse_usize(neg_digits, full_spec)?;
        if n == 0 {
            return Err(RevisionError::InvalidSyntax {
                spec: full_spec.to_vec(),
                reason: "'@{-0}' is not valid",
            });
        }
        return Ok(ReflogSelector::PrevBranch(n));
    }
    if inner.iter().all(u8::is_ascii_digit) {
        return Ok(ReflogSelector::Index(parse_usize(inner, full_spec)?));
    }
    Ok(ReflogSelector::Date(inner.to_vec()))
}

fn find_matching_brace(input: &[u8], open_pos: usize) -> Result<usize, RevisionError> {
    let mut depth = 1usize;
    let mut pos = open_pos + 1;
    while pos < input.len() {
        match input[pos] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(pos);
                }
            }
            _ => {}
        }
        pos += 1;
    }
    Err(RevisionError::UnclosedBrace {
        spec: input.to_vec(),
    })
}

fn parse_optional_usize(
    rest: &[u8],
    full_spec: &[u8],
) -> Result<(Option<usize>, usize), RevisionError> {
    let digit_len = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return Ok((None, 0));
    }
    let val = parse_usize(&rest[..digit_len], full_spec)?;
    Ok((Some(val), digit_len))
}

fn parse_usize(digits: &[u8], full_spec: &[u8]) -> Result<usize, RevisionError> {
    let s = std::str::from_utf8(digits).map_err(|_| RevisionError::InvalidNumber {
        spec: full_spec.to_vec(),
    })?;
    s.parse::<usize>()
        .map_err(|_| RevisionError::InvalidNumber {
            spec: full_spec.to_vec(),
        })
}
