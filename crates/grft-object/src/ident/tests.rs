use super::{
    IdentError,
    Identity,
};

#[test]
fn valid_identities_parse_all_fields() {
    let ident = Identity::parse(b"A U Thor <author@example.com> 1700000000 +0000").unwrap();
    assert_eq!(ident.name, b"A U Thor");
    assert_eq!(ident.email, b"author@example.com");
    assert_eq!(ident.timestamp, 1_700_000_000);
    assert_eq!(ident.tz_offset, b"+0000");

    let neg = Identity::parse(b" <a@b.c> -42 -0530").unwrap();
    assert_eq!(neg.name, b"");
    assert_eq!(neg.email, b"a@b.c");
    assert_eq!(neg.timestamp, -42);
    assert_eq!(neg.tz_offset, b"-0530");

    let non_utf8 = Identity::parse(b"\xff\xfe <> +7 +0200").unwrap();
    assert_eq!(non_utf8.name, b"\xff\xfe");
    assert_eq!(non_utf8.email, b"");
    assert_eq!(non_utf8.timestamp, 7);
    assert_eq!(non_utf8.tz_offset, b"+0200");
}

#[test]
fn malformed_identities_are_refused() {
    assert_eq!(
        Identity::parse(b"A <a@b>\n 0 +0000"),
        Err(IdentError::UnexpectedNewline)
    );
    assert_eq!(
        Identity::parse(b"A a@b 0 +0000"),
        Err(IdentError::MissingEmailStart)
    );
    assert_eq!(
        Identity::parse(b"<a@b> 0 +0000"),
        Err(IdentError::MissingSpaceBeforeEmail)
    );
    assert_eq!(
        Identity::parse(b"A<a@b> 0 +0000"),
        Err(IdentError::MissingSpaceBeforeEmail)
    );
    assert_eq!(
        Identity::parse(b"A <a@b 0 +0000"),
        Err(IdentError::MissingEmailEnd)
    );
    assert_eq!(
        Identity::parse(b"A> <a@b> 0 +0000"),
        Err(IdentError::NestedAngleBracket)
    );
    assert_eq!(
        Identity::parse(b"A <a<b@c> 0 +0000"),
        Err(IdentError::NestedAngleBracket)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> > 0 +0000"),
        Err(IdentError::NestedAngleBracket)
    );
    assert_eq!(
        Identity::parse(b"A <a@b>0 +0000"),
        Err(IdentError::MissingSpaceBeforeTimestamp)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> 0"),
        Err(IdentError::MissingSpaceBeforeTimezone)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> abc +0000"),
        Err(IdentError::InvalidTimestamp)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> 99999999999999999999999 +0000"),
        Err(IdentError::InvalidTimestamp)
    );
    assert_eq!(
        Identity::parse(b"A <a@b>  0 +0000"),
        Err(IdentError::InvalidTimestamp)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> 0 0000"),
        Err(IdentError::InvalidTimezone)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> 0 +000"),
        Err(IdentError::InvalidTimezone)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> 0 +00000"),
        Err(IdentError::InvalidTimezone)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> 0 +0000 "),
        Err(IdentError::InvalidTimezone)
    );
    assert_eq!(
        Identity::parse(b"A <a@b> 0 +00a0"),
        Err(IdentError::InvalidTimezone)
    );
}
