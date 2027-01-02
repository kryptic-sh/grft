//! What git 2.56.1 takes for a placeholder, and what it prints as typed.

use super::*;

fn parse(format: &str) -> Template {
    Template::parse(format.as_bytes(), 80)
}

#[test]
fn what_git_does_not_know_stays_literal_text() {
    for format in [
        "%",
        "%Q",
        "%a",
        "%aZ",
        "%x4",
        "%xZZ",
        "%G",
        "%g",
        "%GX",
        "%w",
        "%w(",
        "%w( )",
        "%w(5 )",
        "%w(-1)",
        "%w(5,1,2,3)",
        "%w(16385)",
        "%w(5x)",
        "%<",
        "%<|",
        "%<(",
        "%<(5",
        "%<(x)s",
        "%<(0)",
        "%<(-5)",
        "%<(- 5)",
        "%<(0x5)",
        "%<(16385)",
        "%<(2147483648)",
        "%<(5,)",
        "%<(5,bad)",
        "%<(5, trunc)",
        "%<(5,trunc )",
        "%<(5,trunc,)",
        "%<|(0)",
        "%<|(-81)",
        "%>(-5)",
        "%>><(5)",
        "%>x",
        "%> (5)",
        "%C",
        "%C(red",
        "%Cfoo",
        "%(foo)",
        "%(trailersx)",
        "%(trailers",
        "%(trailers:bad)",
        "%(trailers:key)",
        "%(trailers:,)",
        "%(trailers:,only)",
        "%(trailers:only,,only)",
        "%(trailers:only=bogus)",
        "%(trailers:only=1.5)",
        "%(trailers:only=2147483648)",
        "%(describe:abbrev)",
        "%(describe:abbrev=x)",
        "%(describe:abbrev=0x3)",
        "%(describe:match=)",
        "%(describe:bad)",
        "%(describe:,tags)",
        "%(decorate",
        "%(decorate:bad)",
        "%(decorate:,prefix=a)",
        "%(decorate:prefix =a)",
        "%<(0,bad)|%Q",
        "%<(5,bad)|%+w",
    ] {
        let template = parse(format);
        let printed = format.as_bytes().to_vec();
        assert_eq!(template.items, [Item::Literal(printed)], "{format}");
        assert_eq!(template.refused(true), None, "{format}");
    }
}

#[test]
fn what_git_expands_and_grft_does_not_is_refused_by_name() {
    for format in [
        "%aN",
        "%aE",
        "%aL",
        "%cN",
        "%cE",
        "%cL",
        "%N",
        "%gD",
        "%gd",
        "%gn",
        "%gN",
        "%ge",
        "%gE",
        "%gs",
        "%GG",
        "%G?",
        "%GS",
        "%GK",
        "%GF",
        "%GP",
        "%GT",
        "%w()",
        "%w(0)",
        "%w(5,1,2)",
        "%w(,,)",
        "%w(-0)",
        "%w(+5)",
        "%w(16384)",
        "%<(5)",
        "%<(5x)",
        "%<( 5)",
        "%<(5 ,trunc)",
        "%<(5,ltrunc)",
        "%<(4294967301)",
        "%<|(5)",
        "%<|(-80)",
        "%>(5)",
        "%>|(5)",
        "%>>(5)",
        "%>>|(5)",
        "%><(5)",
        "%><|(5,mtrunc)",
        "%(trailers)",
        "%(trailers:)",
        "%(trailers:key=a,)",
        "%(trailers:only=1k,separator)",
        "%(trailers:unfold=off,keyonly,valueonly,key_value_separator=x)",
        "%(describe)",
        "%(describe:tags=bogus,abbrev= 3)",
        "%(describe:match=v*,exclude=v)",
    ] {
        assert_eq!(
            parse(format).refused(true),
            Some(format.as_bytes().to_vec()),
            "{format}"
        );
    }
    // The first is the one named, with or without magic before it.
    assert_eq!(parse("%h %+aN %N").refused(true), Some(b"%aN".to_vec()));
    // An escaped `%` starts no placeholder.
    let escaped = parse("%%aN %%d");
    assert_eq!(escaped.refused(true), None);
    assert!(!escaped.needs_decorations());
}

#[test]
fn a_malformed_padding_that_pads_the_next_placeholder_is_refused() {
    for (format, named) in [
        ("%<(5,bad)|%Q", "%<(5,bad)"),
        ("%<(5,)%n", "%<(5,)"),
        ("%<(5,trunc|%h", "%<(5,"),
        ("%>(5, trunc)%%%", "%>(5, trunc)"),
    ] {
        assert_eq!(
            parse(format).refused(true),
            Some(named.as_bytes().to_vec()),
            "{format}"
        );
    }
    assert_eq!(parse("%<(5,bad)|%%|100%%").refused(true), None);
}

// A cost quadratic in the openings would run for minutes here.
#[test]
fn unclosed_openings_are_read_in_linear_time() {
    let started = std::time::Instant::now();
    for (opening, end) in [
        ("%<(", ""),
        ("%<(5", ""),
        ("%C(", ""),
        ("%w(", ""),
        ("%(trailers:", ""),
        ("%(trailers:", ")"),
        ("%(decorate:prefix=", ""),
        ("%<(", ")"),
    ] {
        let format = opening.repeat(200_000) + end;
        assert!(!parse(&format).items.is_empty(), "{opening}{end}");
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

#[test]
fn a_negative_column_counts_back_from_the_terminal_width() {
    assert!(Template::parse(b"%<|(-9)", 10).refused(true).is_some());
    assert!(Template::parse(b"%<|(-11)", 10).refused(true).is_none());
}

#[test]
fn a_human_date_is_refused_without_a_known_local_zone() {
    assert_eq!(parse("%h %ch").refused(false), Some(b"%ch".to_vec()));
    assert_eq!(parse("%h %ch").refused(true), None);
}
