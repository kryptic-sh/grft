//! What the oracle cannot reach: large inputs, and a zone that only some
//! platforms' git can hold. Other expected values are git 2.56.1's.

use std::time::{
    Duration,
    Instant,
};

use super::message::Message;
use super::{
    FieldError,
    Fields,
    ParseError,
    Value,
    date,
    ident,
};
use crate::pretty::DateMode;

#[test]
fn the_email_and_date_are_sought_past_the_end_of_a_broken_line() {
    let object = b"tree x\nauthor N e> 1000\ncommitter x <y> 5 +0100\n\nm\n";
    let author = ident::header(object, b"author").unwrap();
    assert_eq!(ident::name(author), b"");
    assert_eq!(ident::bracketed_email(author), Some(&b"<y>"[..]));
    assert_eq!(ident::date(author), Some((1000, 0)));
    assert_eq!(ident::header(b"tree x\n\nauthor a\n", b"author"), None);
}

#[test]
fn a_timestamp_or_zone_too_large_to_hold_is_no_date() {
    for value in [
        &b"<e> 18446744073709551615 +0000"[..],
        b"<e> 99999999999999999999 +0000",
        b"<e> -1 +0000",
    ] {
        assert_eq!(ident::date(value), None, "{value:?}");
    }
    assert_eq!(ident::date(b"<e> x1000 +0100"), Some((0, 0)));
    assert_eq!(ident::date(b"<e> 1000 +4294967396"), Some((1000, 100)));
}

#[test]
fn a_date_past_the_calendar_shows_the_epoch() {
    let shown = date::format(100_000_000_000_000_000, 0, DateMode::Iso, 0);
    assert_eq!(shown, Ok(b"1970-01-01 00:00:00 +0000".to_vec()));
    let too_large = date::format(1 << 63, 0, DateMode::Iso, 0);
    assert_eq!(
        too_large,
        Err(FieldError::fatal(
            b"Timestamp too large for this system: 9223372036854775808".to_vec()
        ))
    );
}

// Too large for the git of some platforms, so not in the corpus.
#[test]
fn a_year_past_32_bits_is_written_as_the_negative_number_git_keeps() {
    let shown = date::format(67_768_036_191_676_799, 0, DateMode::Iso, 0);
    assert_eq!(shown, Ok(b"-2147481749-12-31 23:59:59 +0000".to_vec()));
    let past = |mode, now| date::format(67_768_036_191_676_000, 100, mode, now);
    for (mode, now, expected) in [
        (DateMode::Iso, 0, "1970-01-01 00:00:00 +0000"),
        (DateMode::IsoStrict, 0, "1970-01-01T00:00:00Z"),
        // The epoch's date, but the age of the timestamp.
        (DateMode::Human, 0, "in the future"),
        (DateMode::Human, 300_000, "Thu 00:00"),
        (DateMode::Human, 1_900_000_000, "Jan 1 1970"),
    ] {
        let shown = past(mode, now);
        assert_eq!(shown, Ok(expected.as_bytes().to_vec()), "{mode:?} {now}");
    }
}

// A cost quadratic in the lines would run for minutes here.
#[test]
fn a_message_of_many_lines_is_split_in_linear_time() {
    let mut object = b"tree x\n\n".to_vec();
    object.extend_from_slice(&b"s\n".repeat(500_000));
    object.extend_from_slice(&b"\n".repeat(500_000));
    object.extend_from_slice(&b"-----BEGIN PGP SIGNATURE-----\n".repeat(100_000));
    let started = Instant::now();
    let message = Message::of(&object);
    assert_eq!(message.subject().len(), 999_999);
    assert!(message.body().starts_with(b"-----BEGIN"));
    assert_eq!(message.lines(u32::MAX >> 1).last(), Some(&b'-'));
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_field_named_twice_is_held_once() {
    let mut fields = Fields::default();
    fields
        .parse_template(b"%(subject) %(contents:subject) %(subject:)", true)
        .unwrap();
    assert_eq!(fields.atoms.len(), 1);
}

#[test]
fn a_field_git_has_and_grft_does_not_is_named_as_it_was_asked_for() {
    for raw in [
        &b"upstream"[..],
        b"push:short",
        b"*raw",
        b"raw:size",
        b"ahead-behind:main",
        b"is-base:main",
        b"trailers:only",
        b"contents:trailers",
        b"authorname:mailmap",
        b"taggeremail:trim,mailmap",
        b"objectsize:disk",
        b"deltabase",
        b"worktreepath",
        b"signature:grade",
        b"describe",
        b"align:10",
        b"if:equals=x",
        b"then",
        b"else",
        b"end",
        b"color:red",
        b"flag",
        b"creatordate:local",
        b"authordate:format:%Y",
    ] {
        let mut fields = Fields::default();
        let format = [b"%(", raw, b")"].concat();
        fields.parse_template(&format, true).unwrap();
        let named = [b"--format=", format.as_slice()].concat();
        assert_eq!(fields.refused(), Some(named.as_slice()), "{raw:?}");
    }
}

#[test]
fn a_sort_by_version_is_refused_and_a_format_by_version_is_unknown() {
    let mut fields = Fields::default();
    assert!(
        fields
            .parse_sort_key(b"-v:refname", true)
            .unwrap()
            .is_none()
    );
    assert_eq!(fields.refused(), Some(&b"--sort=-v:refname"[..]));
    assert_eq!(
        Fields::default()
            .parse_template(b"%(v:refname)", true)
            .unwrap_err(),
        ParseError::Fatal(b"unknown field name: v:refname".to_vec())
    );
}

#[test]
fn a_human_date_is_refused_away_from_utc() {
    let mut fields = Fields::default();
    fields
        .parse_template(b"%(authordate:human)", false)
        .unwrap();
    assert!(fields.refused().is_some());
}

/// Sorts refs, each a timestamp, the text of its date and whether it has one,
/// by a date with a format: the order, and which refs were read and when.
fn sort_by_date(refs: &[(u64, &str, bool)]) -> (Vec<usize>, Vec<usize>) {
    let mut fields = Fields::default();
    let key = fields
        .parse_sort_key(b"committerdate:relative", true)
        .unwrap()
        .unwrap();
    let mut read = Vec::new();
    let sorted = fields
        .sort(&[key], refs.len(), |index| {
            read.push(index);
            let (number, text, by_text) = refs[index];
            Ok(vec![Value {
                text: text.into(),
                number,
                by_text,
            }])
        })
        .unwrap();
    (sorted.order, read)
}

// The refs and orders are as in git: the texts run against the numbers.
#[test]
fn a_formatted_date_sorts_as_a_number_until_one_has_been_read() {
    let two = [(1, "b", true), (2, "a", true)];
    assert_eq!(sort_by_date(&two).0, [0, 1]);
    // The last two are read and compared first, as numbers; the first then
    // meets them as text.
    let three = [(2, "b", true), (1, "c", true), (3, "a", true)];
    assert_eq!(sort_by_date(&three).0, [0, 1, 2]);
}

#[test]
fn a_ref_of_another_kind_does_not_make_a_date_sort_as_text() {
    let tags = [
        (0, "", false),
        (0, "", false),
        (1, "b", true),
        (2, "a", true),
    ];
    assert_eq!(sort_by_date(&tags).0, [0, 1, 2, 3]);
}

#[test]
fn refs_are_read_in_the_order_the_merge_sort_compares_them() {
    assert_eq!(sort_by_date(&[(1, "a", true)]).1, [0usize; 0]);
    let refs = [(1, "a", true), (2, "b", true), (3, "c", true)];
    assert_eq!(sort_by_date(&refs).1, [1, 2, 0]);
}
