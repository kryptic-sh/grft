use std::fs;
use std::path::Path;

use grft_hash::{
    ObjectFormat,
    ObjectId,
    ShallowError,
};

use crate::{
    Odb,
    OdbError,
};

fn id(format: ObjectFormat, digit: char) -> ObjectId {
    let hex = digit.to_string().repeat(format.hex_len());
    ObjectId::from_hex(format, hex.as_bytes()).unwrap()
}

fn merge(format: ObjectFormat) -> Vec<u8> {
    let [tree, a, b] = ['1', 'a', 'b'].map(|digit| id(format, digit));
    format!(
        "tree {tree}\nparent {a}\nparent {b}\n\
         author A <a@x> 1 +0000\ncommitter A <a@x> 2 +0000\n\nm\n"
    )
    .into_bytes()
}

fn odb(dir: &Path, format: ObjectFormat) -> Odb {
    Odb::open(dir.join("objects"), format).with_shallow_file(Some(dir.join("shallow")))
}

#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_listed_commit_has_no_parents_and_keeps_what_it_names() {
    for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
        let dir = tempfile::tempdir().unwrap();
        let [listed, other] = ['c', 'd'].map(|digit| id(format, digit));
        let named = [id(format, 'a'), id(format, 'b')];
        let data = merge(format);
        fs::write(dir.path().join("shallow"), format!("{listed}\n")).unwrap();
        let odb = odb(dir.path(), format);

        let (commit, written) = odb.parse_commit_with_written(&listed, &data).unwrap();
        assert!(commit.parents.is_empty());
        assert_eq!(written.as_deref(), Some(&named[..]));
        assert!(odb.parse_commit(&listed, &data).unwrap().parents.is_empty());
        assert!(
            odb.history_parents(&listed, named.to_vec())
                .unwrap()
                .is_empty()
        );

        let (commit, written) = odb.parse_commit_with_written(&other, &data).unwrap();
        assert_eq!(commit.parents, named);
        assert_eq!(written, None);
        assert_eq!(odb.history_parents(&other, named.to_vec()).unwrap(), named);
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_malformed_shallow_file_fails_every_commit() {
    let format = ObjectFormat::Sha1;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("shallow"), "nonsense\n").unwrap();
    let odb = odb(dir.path(), format);
    let bad = ShallowError::BadLine(b"nonsense\n".to_vec());
    for err in [
        odb.check_history().unwrap_err(),
        odb.parse_commit(&id(format, 'c'), &merge(format))
            .unwrap_err(),
    ] {
        assert!(
            matches!(err, OdbError::Shallow(ref got) if *got == bad),
            "{err:?}"
        );
        assert_eq!(err.to_string(), "bad shallow line: nonsense\n");
    }
    assert!(odb.commit_graph_entry(&id(format, 'c')).is_none());
}

#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn without_a_shallow_file_parents_are_those_named() {
    let format = ObjectFormat::Sha1;
    let dir = tempfile::tempdir().unwrap();
    let odb = odb(dir.path(), format);
    odb.check_history().unwrap();
    let data = merge(format);
    let commit = odb.parse_commit(&id(format, 'c'), &data).unwrap();
    assert_eq!(commit.parents.len(), 2);
}
