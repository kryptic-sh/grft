use std::fs;
use std::io;
use std::path::Path;

use grft_hash::ObjectFormat::{
    self,
    Sha1,
    Sha256,
};
use grft_hash::ObjectId;
use grft_object::ObjectType;

use super::{
    SharedRepository,
    SharedRepositoryError,
    WriteError,
    WriteOptions,
};
use crate::Odb;

/// `printf 'hello\n' | git hash-object --stdin`, in each format.
fn hello(format: ObjectFormat) -> ObjectId {
    let hex: &[u8] = match format {
        Sha1 => b"ce013625030ba8dba906f756967f9e9ca394464a",
        Sha256 => b"2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4",
    };
    ObjectId::from_hex(format, hex).unwrap()
}

/// Every file below `dir`, as paths from it.
fn files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.file_type().unwrap().is_dir() {
            found.extend(files(&entry.path()).iter().map(|f| format!("{name}/{f}")));
        } else {
            found.push(name);
        }
    }
    found.sort();
    found
}

#[test]
fn a_written_object_reads_back() {
    for format in [Sha1, Sha256] {
        for level in [0, 1, 9] {
            let dir = tempfile::tempdir().unwrap();
            let odb = Odb::open(dir.path(), format);
            let options = WriteOptions {
                compression_level: level,
                ..WriteOptions::default()
            };
            let oid = odb
                .write_object(ObjectType::Blob, b"hello\n", &options)
                .unwrap();
            assert_eq!(oid, hello(format));
            assert_eq!(odb.read_object(&oid).unwrap().data, b"hello\n");
            let hex = oid.to_string();
            assert_eq!(files(dir.path()), [format!("{}/{}", &hex[..2], &hex[2..])]);
        }
    }
}

#[test]
fn a_reader_is_written_as_its_bytes_are() {
    let content = vec![b'a'; 200_000];
    let dir = tempfile::tempdir().unwrap();
    let odb = Odb::open(dir.path(), Sha1);
    let options = WriteOptions::default();
    let oid = odb
        .write_object_from(
            ObjectType::Blob,
            content.len() as u64,
            &mut content.as_slice(),
            &options,
        )
        .unwrap();
    assert_eq!(
        Ok(oid),
        grft_object::hash_object(Sha1, ObjectType::Blob, &content)
    );
    assert_eq!(odb.read_object(&oid).unwrap().data, content);
    assert_eq!(files(dir.path()).len(), 1);
}

#[test]
fn a_size_the_reader_does_not_match_leaves_nothing() {
    for size in [0, 5, 7, u64::MAX] {
        let dir = tempfile::tempdir().unwrap();
        let odb = Odb::open(dir.path(), Sha1);
        let err = odb
            .write_object_from(
                ObjectType::Blob,
                size,
                &mut &b"hello\n"[..],
                &WriteOptions::default(),
            )
            .unwrap_err();
        assert!(
            matches!(err, WriteError::SizeMismatch { expected } if expected == size),
            "{err:?}"
        );
        assert_eq!(files(dir.path()), Vec::<String>::new());
    }
}

#[test]
fn a_reader_that_fails_leaves_nothing() {
    struct Broken;
    impl io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("broken"))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let odb = Odb::open(dir.path(), Sha1);
    let err = odb
        .write_object_from(ObjectType::Blob, 6, &mut Broken, &WriteOptions::default())
        .unwrap_err();
    assert!(matches!(err, WriteError::Read(_)), "{err:?}");
    assert_eq!(files(dir.path()), Vec::<String>::new());
}

#[test]
fn an_object_that_is_there_is_freshened_and_not_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let odb = Odb::open(dir.path(), Sha1);
    let path = odb.loose_path(&hello(Sha1));
    fs::create_dir(path.parent().unwrap()).unwrap();
    // Not an object at all, so that a rewrite would show.
    fs::write(&path, b"kept").unwrap();
    let long_ago = std::time::SystemTime::UNIX_EPOCH;
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    for _ in 0..2 {
        let options = WriteOptions::default();
        odb.write_object(ObjectType::Blob, b"hello\n", &options)
            .unwrap();
        odb.write_object_from(ObjectType::Blob, 6, &mut &b"hello\n"[..], &options)
            .unwrap();
    }
    assert_eq!(fs::read(&path).unwrap(), b"kept");
    assert!(fs::metadata(&path).unwrap().modified().unwrap() > long_ago);
    assert_eq!(files(dir.path()).len(), 1);
}

#[test]
fn an_object_in_an_alternate_is_not_written_here() {
    let there = tempfile::tempdir().unwrap();
    let here = tempfile::tempdir().unwrap();
    let options = WriteOptions::default();
    Odb::open(there.path(), Sha1)
        .write_object(ObjectType::Blob, b"hello\n", &options)
        .unwrap();
    let odb = Odb::open(here.path(), Sha1).with_alternate_dirs(vec![there.path().to_owned()]);
    odb.write_object(ObjectType::Blob, b"hello\n", &options)
        .unwrap();
    assert_eq!(files(here.path()), Vec::<String>::new());
}

#[test]
fn a_refused_sharing_setting_stops_only_a_new_object() {
    let dir = tempfile::tempdir().unwrap();
    let odb = Odb::open(dir.path(), Sha1);
    let refused = WriteOptions {
        shared: SharedRepository::Refused(SharedRepositoryError::OwnerShutOut(3)),
        ..WriteOptions::default()
    };
    let err = odb
        .write_object(ObjectType::Blob, b"hello\n", &refused)
        .unwrap_err();
    // What git 2.56.1 says of `core.sharedRepository=3`.
    assert_eq!(
        err.to_string(),
        "problem with core.sharedRepository filemode value (0003).\n\
         The owner of files must always have read and write permissions."
    );
    assert_eq!(files(dir.path()), Vec::<String>::new());
    odb.write_object(ObjectType::Blob, b"hello\n", &WriteOptions::default())
        .unwrap();
    odb.write_object(ObjectType::Blob, b"hello\n", &refused)
        .unwrap();
}

/// The modes git 2.56.1 gave a new fan-out directory and object under each
/// umask and setting, on Linux.
#[cfg(target_os = "linux")]
#[test]
fn modes_are_git_s() {
    use std::os::unix::fs::PermissionsExt;

    let cases = [
        (SharedRepository::Umask, 0o755, 0o444),
        (SharedRepository::Group, 0o2775, 0o444),
        (SharedRepository::Everybody, 0o2775, 0o444),
        (SharedRepository::Mode(0o640), 0o2750, 0o440),
        (SharedRepository::Mode(0o600), 0o700, 0o400),
        (SharedRepository::Mode(0o666), 0o2777, 0o444),
    ];
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    // The umask is the process's, so what it is has to be read: a file
    // made as any program makes one shows it.
    let probe = tempfile::tempdir().unwrap();
    fs::write(probe.path().join("probe"), b"").unwrap();
    if mode(&probe.path().join("probe")) != 0o644 {
        eprintln!("the umask is not 022: modes not checked");
        return;
    }
    for (shared, dir_mode, file_mode) in cases {
        let dir = tempfile::tempdir().unwrap();
        let odb = Odb::open(dir.path(), Sha1);
        let options = WriteOptions {
            shared: shared.clone(),
            ..WriteOptions::default()
        };
        let oid = odb
            .write_object(ObjectType::Blob, b"hello\n", &options)
            .unwrap();
        let path = odb.loose_path(&oid);
        assert_eq!(mode(path.parent().unwrap()), dir_mode, "{shared:?}");
        assert_eq!(mode(&path), file_mode, "{shared:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_written_to_is_said_so() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let set = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    set(0o555);
    // A superuser writes anyway.
    if fs::write(dir.path().join("probe"), b"").is_ok() {
        set(0o755);
        return;
    }
    let odb = Odb::open(dir.path(), Sha1);
    let options = WriteOptions::default();
    let from_bytes = odb.write_object(ObjectType::Blob, b"hello\n", &options);
    let from_reader = odb.write_object_from(ObjectType::Blob, 6, &mut &b"hello\n"[..], &options);
    set(0o755);
    for got in [from_bytes, from_reader] {
        assert!(
            matches!(got, Err(WriteError::InsufficientPermission(_))),
            "{got:?}"
        );
    }
    assert_eq!(files(dir.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_fan_out_directory_that_is_a_file_is_said_so() {
    let dir = tempfile::tempdir().unwrap();
    let odb = Odb::open(dir.path(), Sha1);
    let fanout = odb.loose_path(&hello(Sha1));
    fs::write(fanout.parent().unwrap(), b"").unwrap();
    let options = WriteOptions::default();
    let from_bytes = odb.write_object(ObjectType::Blob, b"hello\n", &options);
    let from_reader = odb.write_object_from(ObjectType::Blob, 6, &mut &b"hello\n"[..], &options);
    for got in [from_bytes, from_reader] {
        assert!(
            matches!(&got, Err(WriteError::CreateTemp(e)) if e.kind() == io::ErrorKind::NotADirectory),
            "{got:?}"
        );
    }
    assert_eq!(files(dir.path()), ["ce"]);
}

#[cfg(unix)]
#[test]
fn a_fan_out_link_that_leads_nowhere_is_said_so() {
    let dir = tempfile::tempdir().unwrap();
    let odb = Odb::open(dir.path(), Sha1);
    let fanout = odb.loose_path(&hello(Sha1));
    std::os::unix::fs::symlink("nowhere", fanout.parent().unwrap()).unwrap();
    let options = WriteOptions::default();
    let from_bytes = odb.write_object(ObjectType::Blob, b"hello\n", &options);
    let from_reader = odb.write_object_from(ObjectType::Blob, 6, &mut &b"hello\n"[..], &options);
    for got in [from_bytes, from_reader] {
        assert!(
            matches!(&got, Err(WriteError::CreateTemp(e)) if e.kind() == io::ErrorKind::NotFound),
            "{got:?}"
        );
    }
}
