use std::path::Path;

use grft_core::config::{
    Origin,
    Parser,
};
use grft_core::repo::config::Scope;

use super::parse::Options;
use super::{
    report_entry_fatal,
    write_prefix,
};

fn origin_column(origin: &Origin, null: bool) -> Vec<u8> {
    let opts = Options {
        show_origin: true,
        null,
        ..Options::default()
    };
    let mut out = Vec::new();
    write_prefix(Scope::Command, origin, &opts, &mut out);
    out
}

/// On Windows, where a `\` is a separator, git still prints the one it was
/// given.
#[test]
fn a_file_name_is_quoted_as_it_was_opened() {
    let origin = Origin::File(r"a\b/né".into());
    assert_eq!(
        origin_column(&origin, false),
        b"file:\"a\\\\b/n\\303\\251\"\t"
    );
    assert_eq!(origin_column(&origin, true), "file:a\\b/né\0".as_bytes());
}

#[test]
fn a_bad_value_names_its_file_as_it_was_opened() {
    let entry = Parser::file(b"[a]\n\tk\n", Path::new(r"a\b"))
        .next()
        .unwrap()
        .unwrap();
    let mut said = Vec::new();
    report_entry_fatal(&entry, &mut said);
    assert_eq!(said, b"fatal: bad config line 2 in file a\\b\n");
}
