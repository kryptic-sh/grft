//! A refusal comes before any output, through `log` and `show` themselves.

use std::ffi::OsString;
use std::fs;
use std::path::{
    Path,
    PathBuf,
};
use std::sync::atomic::{
    AtomicU64,
    Ordering,
};

use grft_core::hash::ObjectFormat;
use grft_core::object::{
    ObjectType,
    hash_object,
};
use grft_core::repo::Environment;

/// A repository with no commits, removed when dropped.
struct TestRepo(PathBuf);

impl TestRepo {
    fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("grft-pretty-test-{}-{id}", std::process::id()));
        let git_dir = path.join(".git");
        fs::create_dir_all(git_dir.join("objects")).unwrap();
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::write(git_dir.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
        fs::write(
            git_dir.join("config"),
            b"[core]\n\trepositoryformatversion = 0\n",
        )
        .unwrap();
        Self(path)
    }

    /// Writes a loose object, its zlib stream holding one stored block.
    fn write(&self, kind: ObjectType, data: &[u8]) -> String {
        let oid = hash_object(ObjectFormat::Sha1, kind, data).unwrap();
        let mut raw = format!("{kind} {}\0", data.len()).into_bytes();
        raw.extend_from_slice(data);
        let len = u16::try_from(raw.len()).unwrap();
        let mut stream = vec![0x78, 0x01, 0x01];
        stream.extend_from_slice(&len.to_le_bytes());
        stream.extend_from_slice(&(!len).to_le_bytes());
        stream.extend_from_slice(&raw);
        let (mut low, mut high) = (1u32, 0u32);
        for &byte in &raw {
            low = (low + u32::from(byte)) % 65_521;
            high = (high + low) % 65_521;
        }
        stream.extend_from_slice(&((high << 16) | low).to_be_bytes());
        let hex = oid.to_string();
        let dir = self.0.join(".git/objects").join(&hex[..2]);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(&hex[2..]), stream).unwrap();
        hex
    }

    fn run(&self, vars: &[(&str, &str)], args: &[&str]) -> (u8, String, String) {
        let parent: &Path = self.0.parent().unwrap();
        let env = Environment::new(
            [
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_GLOBAL", ""),
                ("GIT_CEILING_DIRECTORIES", parent.to_str().unwrap()),
            ]
            .iter()
            .chain(vars)
            .map(|(k, v)| (k.into(), v.into())),
            Ok(self.0.clone()),
        );
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv = std::iter::once("grft")
            .chain(args.iter().copied())
            .map(OsString::from);
        let code = crate::run(argv, &env, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }
}

impl Drop for TestRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn refusal(what: &str) -> (u8, String, String) {
    (
        1,
        String::new(),
        format!("grft: '{what}' is not implemented yet\n"),
    )
}

#[test]
fn a_refused_placeholder_prints_nothing() {
    let repo = TestRepo::new();
    let blob = repo.write(ObjectType::Blob, b"hi\n");
    let tree = repo.write(ObjectType::Tree, b"");
    let commit = repo.write(
        ObjectType::Commit,
        format!("tree {tree}\nauthor A <a@b> 0 +0000\ncommitter A <a@b> 0 +0000\n\nm\n").as_bytes(),
    );
    // The blob would be printed before the commit is formatted.
    assert_eq!(
        repo.run(&[], &["show", &blob, &commit, "--format=%h %aN"]),
        refusal("show --format=%aN")
    );
    assert_eq!(
        repo.run(&[], &["log", &commit, "--pretty=format:%s%(trailers)"]),
        refusal("log --format=%(trailers)")
    );
}

#[test]
fn a_refused_placeholder_is_refused_when_nothing_would_be_listed() {
    let repo = TestRepo::new();
    for args in [
        &["log", "--format=%N"][..],
        &["log", "-0", "--format=%N"],
        &["show", "--format=%N"],
    ] {
        let refused = refusal(&format!("{} --format=%N", args[0]));
        assert_eq!(repo.run(&[], args), refused, "{args:?}");
    }
    // The last format given is the one used.
    let (code, _, err) = repo.run(&[], &["log", "--format=%N", "--format=%h"]);
    assert_eq!(code, 128, "{err}");
}

#[test]
fn a_human_date_needs_a_utc_local_zone() {
    let repo = TestRepo::new();
    let blob = repo.write(ObjectType::Blob, b"hi\n");
    for vars in [&[][..], &[("TZ", "Asia/Manila")]] {
        assert_eq!(
            repo.run(vars, &["show", &blob, "--date=human"]),
            refusal("show --date=human")
        );
        assert_eq!(
            repo.run(vars, &["show", &blob, "--format=%ah"]),
            refusal("show --format=%ah")
        );
    }
    let shown = (0, "hi\n".to_owned(), String::new());
    assert_eq!(
        repo.run(&[("TZ", "UTC")], &["show", &blob, "--date=human"]),
        shown
    );
}
