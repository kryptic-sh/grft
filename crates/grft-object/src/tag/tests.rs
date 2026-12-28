use grft_hash::{
    ObjectFormat,
    ObjectId,
    ObjectIdError,
};

use super::{
    Tag,
    TagError,
};
use crate::{
    IdentError,
    ObjectType,
    ObjectTypeError,
    hash_object,
};

fn id(format: ObjectFormat, hex: &str) -> ObjectId {
    ObjectId::from_hex(format, hex.as_bytes()).unwrap()
}

#[test]
fn tags_with_and_without_tagger_match_git_in_sha1_and_sha256() {
    struct Case {
        format: ObjectFormat,
        target: &'static str,
        signed_tag_oid: &'static str,
        bare_tag_oid: &'static str,
    }

    let cases = [
        Case {
            format: ObjectFormat::Sha1,
            target: "e162fc081c03f6f18a3b0fd9915006b89ff6c9e4",
            signed_tag_oid: "eb11a52fefb643f607f85d00af194f31d3dff24d",
            bare_tag_oid: "cd51f0bbff45f82df2be31fc4f06729dd8c71ce0",
        },
        Case {
            format: ObjectFormat::Sha256,
            target: "063408a143e9b30750b469f4b323126bb64d8dff5d051d5e9c52d3657b239445",
            signed_tag_oid: "4c5673155c4252d4cf54a712cb79c990fef966ae204e077245a18b2469535673",
            bare_tag_oid: "d84367c916712e6691111a58717d79c5e9d28ec8115d72d7f9cccbd77732cb6c",
        },
    ];

    for c in cases {
        let with_tagger = format!(
            "object {}\n\
             type commit\n\
             tag v1.0\n\
             tagger T A Gger <tagger@example.com> 1700000300 +0000\n\
             \n\
             Release v1.0\n",
            c.target
        );
        assert_eq!(
            hash_object(c.format, ObjectType::Tag, with_tagger.as_bytes()),
            Ok(id(c.format, c.signed_tag_oid))
        );
        let parsed = Tag::parse(c.format, with_tagger.as_bytes()).unwrap();
        assert_eq!(parsed.object, id(c.format, c.target));
        assert_eq!(parsed.object_type, ObjectType::Commit);
        assert_eq!(parsed.name, b"v1.0");
        assert_eq!(parsed.tagger.unwrap().name, b"T A Gger");
        assert_eq!(parsed.message, b"Release v1.0\n");

        let bare = format!(
            "object {}\n\
             type commit\n\
             tag lightweight-ish\n",
            c.target
        );
        assert_eq!(
            hash_object(c.format, ObjectType::Tag, bare.as_bytes()),
            Ok(id(c.format, c.bare_tag_oid))
        );
        let parsed_bare = Tag::parse(c.format, bare.as_bytes()).unwrap();
        assert_eq!(parsed_bare.name, b"lightweight-ish");
        assert_eq!(parsed_bare.tagger, None);
        assert_eq!(parsed_bare.message, b"");
    }
}

#[test]
fn tag_extra_headers_support_multiline_continuations() {
    let raw = b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\n\
        type commit\n\
        tag v2.0\n\
        extra line1\n line2\n \n line4\n\
        \n\
        body\n";
    let parsed = Tag::parse(ObjectFormat::Sha1, raw).unwrap();
    assert_eq!(
        parsed.extra_headers,
        vec![(b"extra".as_slice(), b"line1\nline2\n\nline4".to_vec())]
    );
    assert_eq!(parsed.message, b"body\n");
}

#[test]
fn malformed_tags_are_refused() {
    assert_eq!(
        Tag::parse(ObjectFormat::Sha1, b" cont\n"),
        Err(TagError::OrphanContinuation)
    );
    assert_eq!(
        Tag::parse(ObjectFormat::Sha1, b"badline\n"),
        Err(TagError::MissingHeaderSeparator)
    );
    assert_eq!(
        Tag::parse(ObjectFormat::Sha1, b""),
        Err(TagError::MissingObject)
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\n"
        ),
        Err(TagError::MissingType)
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype commit\n"
        ),
        Err(TagError::MissingTag)
    );
    assert_eq!(
        Tag::parse(ObjectFormat::Sha1, b"type commit\ntag v1\n"),
        Err(TagError::UnexpectedHeaderOrder(b"type".to_vec()))
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntag v1\ntype commit\n"
        ),
        Err(TagError::UnexpectedHeaderOrder(b"tag".to_vec()))
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype commit\ntagger A <a@b> 0 +0000\ntag v1\n"
        ),
        Err(TagError::UnexpectedHeaderOrder(b"tagger".to_vec()))
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype commit\ntag v1\nextra v\ntagger A <a@b> 0 +0000\n"
        ),
        Err(TagError::UnexpectedHeaderOrder(b"tagger".to_vec()))
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype commit\ntag \n"
        ),
        Err(TagError::EmptyTagName)
    );
    assert_eq!(
        Tag::parse(ObjectFormat::Sha1, b"object bad\ntype commit\ntag v1\n"),
        Err(TagError::InvalidOid(ObjectIdError::HexLength {
            format: ObjectFormat::Sha1,
            len: 3
        }))
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype bogus\ntag v1\n"
        ),
        Err(TagError::InvalidObjectType(ObjectTypeError::Unknown(
            b"bogus".to_vec()
        )))
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype commit\ntag v1\ntagger bad\n"
        ),
        Err(TagError::InvalidTagger(IdentError::MissingEmailStart))
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype commit\ntag v1\ntag v2\n"
        ),
        Err(TagError::DuplicateHeader { header: "tag" })
    );
    assert_eq!(
        Tag::parse(
            ObjectFormat::Sha1,
            b"object e162fc081c03f6f18a3b0fd9915006b89ff6c9e4\ntype commit\n cont\ntag v1\n"
        ),
        Err(TagError::UnexpectedContinuation { header: "type" })
    );
}
