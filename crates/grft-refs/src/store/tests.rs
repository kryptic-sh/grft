use std::fs;
use std::path::Path;

use grft_hash::{
    ObjectFormat,
    ObjectId,
};

use super::{
    MAX_LOOSE_REF_BYTES,
    RefStore,
};
use crate::{
    MAX_SYMREF_DEPTH,
    RefError,
    RefTarget,
};

const SHA1_A: &str = "e1f5b055e00c45e03bb5cbec13038a05a205f4d6";
const SHA1_B: &str = "7c95de563c063f9fd864aa6869600eb69666cd03";
const SHA1_TAG: &str = "0a8678053c0b631c830e520216eb184aeddfb282";

const SHA256_A: &str = "41db4112790a5078349326922a45a8b62169dad05a7c5d6c9f19746ae46f9363";
const SHA256_B: &str = "41a219d75df268997a928feebf5831a32ef5edac83268e19b6fe8bafc8b3d7e2";
const SHA256_TAG: &str = "513ebf41221f2cd719785fe6926c71ad9bd8293eb32a730ce6b549e59947102c";

fn write_file(base: &Path, rel: &str, content: &str) {
    let p = base.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

#[test]
fn resolves_direct_and_symbolic_refs_in_both_formats() {
    for (format, hex_a, hex_b) in [
        (ObjectFormat::Sha1, SHA1_A, SHA1_B),
        (ObjectFormat::Sha256, SHA256_A, SHA256_B),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        write_file(&git_dir, "HEAD", "ref: refs/heads/main\n");
        write_file(&git_dir, "refs/heads/main", &format!("{hex_a}\n"));
        write_file(&git_dir, "ORIG_HEAD", &format!("{hex_b}\n"));

        let store = RefStore::open(&git_dir, &git_dir, format);
        let oid_a = ObjectId::from_hex(format, hex_a.as_bytes()).unwrap();
        let oid_b = ObjectId::from_hex(format, hex_b.as_bytes()).unwrap();

        let head_raw = store.read_raw(b"HEAD").unwrap().unwrap();
        assert_eq!(
            head_raw.target,
            RefTarget::Symbolic(b"refs/heads/main".to_vec())
        );

        let head = store.resolve(b"HEAD").unwrap().unwrap();
        assert_eq!(head.name, b"refs/heads/main");
        assert_eq!(head.oid, oid_a);
        assert_eq!(head.symref_chain, vec![b"HEAD".to_vec()]);

        let orig = store.resolve(b"ORIG_HEAD").unwrap().unwrap();
        assert_eq!(orig.name, b"ORIG_HEAD");
        assert_eq!(orig.oid, oid_b);
        assert!(orig.symref_chain.is_empty());
    }
}

#[test]
fn dangling_symrefs_and_depth_limit_behave_like_git() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    write_file(&git_dir, "HEAD", "ref: refs/heads/unborn\n");
    write_file(&git_dir, "refs/heads/main", &format!("{SHA1_A}\n"));

    // Depth 4 symref hops (5 reads total, matching git 2.56.1 SYMREF_MAXDEPTH=5)
    write_file(&git_dir, "refs/s5", "ref: refs/heads/main\n");
    write_file(&git_dir, "refs/s4", "ref: refs/s5\n");
    write_file(&git_dir, "refs/s3", "ref: refs/s4\n");
    write_file(&git_dir, "refs/s2", "ref: refs/s3\n");
    // Depth 5 symref hops (6 reads total) -> exceeds MAX_SYMREF_DEPTH
    write_file(&git_dir, "refs/s1", "ref: refs/s2\n");
    // Direct cycle
    write_file(&git_dir, "refs/loop_a", "ref: refs/loop_b\n");
    write_file(&git_dir, "refs/loop_b", "ref: refs/loop_a\n");

    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);
    assert_eq!(store.resolve(b"HEAD").unwrap(), None);
    assert_eq!(store.resolve(b"refs/missing").unwrap(), None);

    let s2 = store.resolve(b"refs/s2").unwrap().unwrap();
    assert_eq!(s2.name, b"refs/heads/main");
    assert_eq!(s2.symref_chain.len(), MAX_SYMREF_DEPTH - 1);

    assert!(matches!(
        store.resolve(b"refs/s1"),
        Err(RefError::SymrefLoop {
            depth: MAX_SYMREF_DEPTH,
            ..
        })
    ));
    assert!(matches!(
        store.resolve(b"refs/loop_a"),
        Err(RefError::SymrefLoop {
            depth: MAX_SYMREF_DEPTH,
            ..
        })
    ));
}

#[test]
fn loose_overrides_packed_and_iter_refs_sorts_by_name() {
    for (format, hex_a, hex_b, hex_tag) in [
        (ObjectFormat::Sha1, SHA1_A, SHA1_B, SHA1_TAG),
        (ObjectFormat::Sha256, SHA256_A, SHA256_B, SHA256_TAG),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        let oid_a = ObjectId::from_hex(format, hex_a.as_bytes()).unwrap();
        let oid_b = ObjectId::from_hex(format, hex_b.as_bytes()).unwrap();
        let oid_tag = ObjectId::from_hex(format, hex_tag.as_bytes()).unwrap();

        write_file(
            &git_dir,
            "packed-refs",
            &format!(
                "# pack-refs with: peeled fully-peeled sorted \n\
                 {hex_a} refs/heads/main\n\
                 {hex_a} refs/heads/packed-only\n\
                 {hex_tag} refs/tags/v1.0\n\
                 ^{hex_a}\n"
            ),
        );
        // Loose ref overrides packed refs/heads/main and packed refs/tags/v1.0
        write_file(&git_dir, "refs/heads/main", &format!("{hex_b}\n"));
        write_file(&git_dir, "refs/tags/v1.0", &format!("{hex_b}\n"));
        // Lock files must be skipped by iter_refs
        write_file(&git_dir, "refs/heads/main.lock", &format!("{hex_a}\n"));

        let store = RefStore::open(&git_dir, &git_dir, format);
        let main_ref = store.read_raw(b"refs/heads/main").unwrap().unwrap();
        assert_eq!(main_ref.target, RefTarget::Direct(oid_b));
        assert_eq!(main_ref.peeled, None);

        let tag_ref = store.read_raw(b"refs/tags/v1.0").unwrap().unwrap();
        assert_eq!(tag_ref.target, RefTarget::Direct(oid_b));
        assert_eq!(tag_ref.peeled, None);

        let packed_only = store.read_raw(b"refs/heads/packed-only").unwrap().unwrap();
        assert_eq!(packed_only.target, RefTarget::Direct(oid_a));

        // Unoverridden packed tag keeps its peeled OID
        write_file(
            &git_dir,
            "packed-refs",
            &format!(
                "# pack-refs with: peeled fully-peeled sorted \n\
                 {hex_a} refs/heads/main\n\
                 {hex_a} refs/heads/packed-only\n\
                 {hex_tag} refs/tags/packed-tag\n\
                 ^{hex_a}\n\
                 {hex_tag} refs/tags/v1.0\n\
                 ^{hex_a}\n"
            ),
        );

        let listed = store.iter_refs().unwrap();
        let names: Vec<_> = listed.iter().map(|r| r.name.as_slice()).collect();
        assert_eq!(
            names,
            vec![
                &b"refs/heads/main"[..],
                b"refs/heads/packed-only",
                b"refs/tags/packed-tag",
                b"refs/tags/v1.0",
            ]
        );
        assert_eq!(listed[0].target, RefTarget::Direct(oid_b));
        assert_eq!(listed[2].target, RefTarget::Direct(oid_tag));
        assert_eq!(listed[2].peeled, Some(oid_a));
        // Overridden tag does NOT retain packed peeled OID
        assert_eq!(listed[3].target, RefTarget::Direct(oid_b));
        assert_eq!(listed[3].peeled, None);
    }
}

#[test]
fn dwim_follows_git_six_step_precedence() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    let oid_a = ObjectId::from_hex(ObjectFormat::Sha1, SHA1_A.as_bytes()).unwrap();
    let oid_b = ObjectId::from_hex(ObjectFormat::Sha1, SHA1_B.as_bytes()).unwrap();

    write_file(&git_dir, "HEAD", "ref: refs/heads/topic\n");
    write_file(&git_dir, "refs/heads/topic", &format!("{SHA1_A}\n"));
    write_file(&git_dir, "refs/tags/topic", &format!("{SHA1_B}\n"));
    write_file(&git_dir, "refs/heads/branch-only", &format!("{SHA1_A}\n"));
    write_file(&git_dir, "refs/remotes/upstream", &format!("{SHA1_B}\n"));
    write_file(
        &git_dir,
        "refs/remotes/origin/HEAD",
        "ref: refs/remotes/origin/main\n",
    );
    write_file(&git_dir, "refs/remotes/origin/main", &format!("{SHA1_A}\n"));
    write_file(&git_dir, "refs/custom", &format!("{SHA1_B}\n"));

    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);

    // Step 1: exact <name>
    assert_eq!(store.resolve_dwim(b"HEAD").unwrap().unwrap().oid, oid_a);
    // Step 2: refs/<name>
    assert_eq!(
        store.resolve_dwim(b"custom").unwrap().unwrap().name,
        b"refs/custom"
    );
    // Step 3: refs/tags/<name> wins over refs/heads/<name>
    let tag_wins = store.resolve_dwim(b"topic").unwrap().unwrap();
    assert_eq!(tag_wins.name, b"refs/tags/topic");
    assert_eq!(tag_wins.oid, oid_b);
    // Step 4: refs/heads/<name>
    assert_eq!(
        store.resolve_dwim(b"branch-only").unwrap().unwrap().name,
        b"refs/heads/branch-only"
    );
    // Step 5: refs/remotes/<name>
    assert_eq!(
        store.resolve_dwim(b"upstream").unwrap().unwrap().name,
        b"refs/remotes/upstream"
    );
    // Step 6: refs/remotes/<name>/HEAD
    let origin = store.resolve_dwim(b"origin").unwrap().unwrap();
    assert_eq!(origin.name, b"refs/remotes/origin/main");
    assert_eq!(origin.oid, oid_a);
    assert_eq!(
        origin.symref_chain,
        vec![b"refs/remotes/origin/HEAD".to_vec()]
    );

    assert_eq!(store.resolve_dwim(b"nonexistent").unwrap(), None);
}

#[test]
fn linked_worktree_separates_per_worktree_and_common_refs_and_reflogs() {
    let dir = tempfile::tempdir().unwrap();
    let common_dir = dir.path().join(".git");
    let git_dir = common_dir.join("worktrees/wt1");

    write_file(&common_dir, "HEAD", "ref: refs/heads/main\n");
    write_file(&common_dir, "refs/heads/main", &format!("{SHA1_A}\n"));
    write_file(&common_dir, "refs/bisect/bad", &format!("{SHA1_A}\n"));
    write_file(
        &common_dir,
        "logs/refs/heads/main",
        &format!("0000000000000000000000000000000000000000 {SHA1_A} U <u@e> 10 +0000\tinit\n"),
    );

    write_file(&git_dir, "HEAD", "ref: refs/heads/wt-branch\n");
    write_file(&common_dir, "refs/heads/wt-branch", &format!("{SHA1_B}\n"));
    write_file(&git_dir, "refs/worktree/local", &format!("{SHA1_B}\n"));
    write_file(
        &git_dir,
        "logs/HEAD",
        &format!("0000000000000000000000000000000000000000 {SHA1_B} U <u@e> 20 +0000\twt\n"),
    );

    let store = RefStore::open(&git_dir, &common_dir, ObjectFormat::Sha1);
    let head = store.resolve(b"HEAD").unwrap().unwrap();
    assert_eq!(head.name, b"refs/heads/wt-branch");

    let listed = store.iter_refs().unwrap();
    let names: Vec<_> = listed.iter().map(|r| r.name.as_slice()).collect();
    assert_eq!(
        names,
        vec![
            &b"refs/heads/main"[..],
            b"refs/heads/wt-branch",
            b"refs/worktree/local",
        ]
    );

    let head_log = store.read_reflog(b"HEAD").unwrap();
    assert_eq!(head_log.len(), 1);
    assert_eq!(head_log[0].message, b"wt");

    let main_log = store.read_reflog(b"refs/heads/main").unwrap();
    assert_eq!(main_log.len(), 1);
    assert_eq!(main_log[0].message, b"init");

    assert!(store.read_reflog(b"refs/heads/missing").unwrap().is_empty());
}

#[test]
fn path_traversal_and_invalid_refnames_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);

    for bad in [
        &b"../config"[..],
        b"refs/heads/..",
        b"refs/heads/a..b",
        b"@",
    ] {
        assert!(matches!(
            store.read_raw(bad),
            Err(RefError::InvalidRefname { .. })
        ));
        assert!(matches!(
            store.resolve(bad),
            Err(RefError::InvalidRefname { .. })
        ));
        assert!(matches!(
            store.resolve_dwim(bad),
            Err(RefError::InvalidRefname { .. })
        ));
        assert!(matches!(
            store.read_reflog(bad),
            Err(RefError::InvalidRefname { .. })
        ));
    }
}

#[cfg(unix)]
#[test]
fn legacy_symlink_symref_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    write_file(&git_dir, "refs/heads/main", &format!("{SHA1_A}\n"));
    std::os::unix::fs::symlink("refs/heads/main", git_dir.join("HEAD")).unwrap();

    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);
    let head = store.resolve(b"HEAD").unwrap().unwrap();
    assert_eq!(head.name, b"refs/heads/main");
    assert_eq!(head.symref_chain, vec![b"HEAD".to_vec()]);
}

#[test]
fn querying_under_existing_file_or_directory_returns_none_or_empty() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    write_file(&git_dir, "refs/heads/main", &format!("{SHA1_A}\n"));
    write_file(
        &git_dir,
        "logs/refs/heads/main",
        &format!("0000000000000000000000000000000000000000 {SHA1_A} U <u@e> 10 +0000\tinit\n"),
    );

    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);
    // Child path beneath an existing loose ref / reflog file triggers ENOTDIR.
    assert_eq!(store.read_raw(b"refs/heads/main/child").unwrap(), None);
    assert!(
        store
            .read_reflog(b"refs/heads/main/child")
            .unwrap()
            .is_empty()
    );
    // Directory path where a reflog file would live triggers EISDIR.
    assert!(store.read_reflog(b"refs/heads").unwrap().is_empty());
}

#[test]
fn iter_refs_skips_root_and_per_worktree_packed_entries() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    write_file(
        &git_dir,
        "packed-refs",
        &format!(
            "# pack-refs with: peeled fully-peeled sorted \n\
             {SHA1_B} HEAD\n\
             {SHA1_B} CUSTOM_PSEUDO\n\
             {SHA1_B} refs/bisect/bad\n\
             {SHA1_A} refs/heads/main\n\
             {SHA1_B} refs/rewritten/abc\n\
             {SHA1_B} refs/worktree/tmp\n"
        ),
    );

    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);
    assert_eq!(store.read_raw(b"HEAD").unwrap(), None);
    assert_eq!(store.read_raw(b"refs/bisect/bad").unwrap(), None);

    let listed = store.iter_refs().unwrap();
    let names: Vec<_> = listed.iter().map(|r| r.name.as_slice()).collect();
    assert_eq!(names, vec![b"refs/heads/main"]);
}

#[test]
fn oversized_loose_ref_returns_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    let oversized = "a".repeat(MAX_LOOSE_REF_BYTES + 1);
    write_file(&git_dir, "refs/heads/huge", &oversized);

    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);
    assert!(matches!(
        store.read_raw(b"refs/heads/huge"),
        Err(RefError::TooLarge { max }) if max == 64 * 1024
    ));
}

#[test]
fn dwim_detailed_and_shorten_ref_follow_git_priority_and_strictness() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    write_file(&git_dir, "HEAD", "ref: refs/heads/main\n");
    write_file(&git_dir, "refs/heads/main", &format!("{SHA1_A}\n"));
    write_file(&git_dir, "refs/tags/main", &format!("{SHA1_B}\n"));
    write_file(&git_dir, "refs/remotes/origin/main", &format!("{SHA1_A}\n"));
    write_file(
        &git_dir,
        "refs/remotes/origin/HEAD",
        "ref: refs/remotes/origin/main\n",
    );
    write_file(&git_dir, "refs/custom/x", &format!("{SHA1_A}\n"));
    write_file(&git_dir, "refs/heads/custom/x", &format!("{SHA1_B}\n"));

    let store = RefStore::open(&git_dir, &git_dir, ObjectFormat::Sha1);

    let main_match = store.resolve_dwim_detailed(b"main").unwrap().unwrap();
    assert_eq!(main_match.resolved.name, b"refs/tags/main");
    assert!(main_match.ambiguous);

    let origin_match = store.resolve_dwim_detailed(b"origin").unwrap().unwrap();
    assert_eq!(origin_match.resolved.name, b"refs/remotes/origin/main");
    assert!(!origin_match.ambiguous);

    assert_eq!(
        store.shorten_ref(b"refs/heads/main", true).unwrap(),
        b"heads/main"
    );
    assert_eq!(
        store.shorten_ref(b"refs/heads/main", false).unwrap(),
        b"heads/main"
    );
    assert_eq!(
        store.shorten_ref(b"refs/tags/main", true).unwrap(),
        b"tags/main"
    );
    assert_eq!(
        store.shorten_ref(b"refs/tags/main", false).unwrap(),
        b"main"
    );
    assert_eq!(
        store
            .shorten_ref(b"refs/remotes/origin/HEAD", true)
            .unwrap(),
        b"origin"
    );
    assert_eq!(
        store.shorten_ref(b"refs/custom/x", true).unwrap(),
        b"refs/custom/x"
    );
    assert_eq!(
        store.shorten_ref(b"refs/custom/x", false).unwrap(),
        b"custom/x"
    );
    assert_eq!(store.shorten_ref(b"HEAD", true).unwrap(), b"HEAD");
}
