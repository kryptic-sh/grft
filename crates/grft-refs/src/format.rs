//! Reference name validation and per-worktree classification.

/// Validates a reference name against git's ref format rules (allowing
/// single-level names such as `HEAD` and `FETCH_HEAD`).
///
/// Rejects empty names, bare `@`, ASCII control characters (`< 0x20` or
/// `0x7f`), spaces, `~`, `^`, `:`, `?`, `*`, `[`, `\`, `..`, `@{`, leading or
/// trailing `/`, `//`, trailing `.`, and any `/`-separated component starting
/// with `.` or ending with `.lock`.
pub fn is_valid_refname(name: &[u8]) -> bool {
    check_ref_format(name, true)
}

/// Validates a reference name against git's `git check-ref-format` rules.
///
/// When `allow_onelevel` is `false`, `name` must contain at least one `/`.
pub fn check_ref_format(name: &[u8], allow_onelevel: bool) -> bool {
    if name.is_empty() || name == b"@" {
        return false;
    }
    if name.starts_with(b"/") || name.ends_with(b"/") || name.ends_with(b".") {
        return false;
    }
    if !allow_onelevel && !name.contains(&b'/') {
        return false;
    }

    for &b in name {
        if b < 0x20
            || b == 0x7f
            || matches!(b, b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        {
            return false;
        }
    }

    if name.windows(2).any(|w| w == b".." || w == b"@{") {
        return false;
    }

    for component in name.split(|&b| b == b'/') {
        if component.is_empty() || component.starts_with(b".") || component.ends_with(b".lock") {
            return false;
        }
    }

    true
}

/// Returns whether `name` is stored per worktree (`git_dir`) rather than in
/// the shared common directory (`common_dir`).
///
/// Refs without `/` (`HEAD`, `FETCH_HEAD`, `ORIG_HEAD`, `MERGE_HEAD`,
/// `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `AUTO_MERGE`, etc.) and refs under
/// `refs/bisect/`, `refs/worktree/`, or `refs/rewritten/` are per-worktree.
/// All other `refs/*` entries live in `common_dir`.
pub fn is_per_worktree_ref(name: &[u8]) -> bool {
    if name.is_empty() {
        return false;
    }
    !name.contains(&b'/')
        || name.starts_with(b"refs/bisect/")
        || name.starts_with(b"refs/worktree/")
        || name.starts_with(b"refs/rewritten/")
}

#[cfg(test)]
mod tests {
    use super::{
        check_ref_format,
        is_per_worktree_ref,
        is_valid_refname,
    };

    #[test]
    fn valid_refnames_are_accepted() {
        for name in [
            &b"refs/heads/main"[..],
            b"refs/heads/feature/sub-topic_1.0",
            b"refs/tags/v1.2.3",
            b"refs/remotes/origin/HEAD",
            b"refs/heads/@",
            b"refs/@/foo",
            b"refs/a./foo",
            b"refs/heads/caf\xc3\xa9",
            b"HEAD",
            b"FETCH_HEAD",
            b"ORIG_HEAD",
            b"MERGE_HEAD",
            b"CHERRY_PICK_HEAD",
            b"REVERT_HEAD",
            b"AUTO_MERGE",
        ] {
            assert!(is_valid_refname(name), "expected valid: {name:?}");
        }
    }

    #[test]
    fn invalid_refnames_are_rejected() {
        for name in [
            &b""[..],
            b"@",
            b"/refs/heads/main",
            b"refs/heads/main/",
            b"refs/heads//main",
            b"refs/heads/.hidden",
            b"refs/.hidden/main",
            b"refs/heads/main.lock",
            b"refs/heads/dir.lock/main",
            b"refs/heads/main.",
            b"refs/heads/a..b",
            b"refs/heads/a@{b",
            b"refs/heads/a b",
            b"refs/heads/a~b",
            b"refs/heads/a^b",
            b"refs/heads/a:b",
            b"refs/heads/a?b",
            b"refs/heads/a*b",
            b"refs/heads/a[b",
            b"refs/heads/a\\b",
            b"refs/heads/a\x00b",
            b"refs/heads/a\x1fb",
            b"refs/heads/a\x7fb",
            b"refs/heads/a\nb",
        ] {
            assert!(!is_valid_refname(name), "expected invalid: {name:?}");
        }
    }

    #[test]
    fn check_ref_format_enforces_onelevel_flag() {
        assert!(!check_ref_format(b"HEAD", false));
        assert!(check_ref_format(b"HEAD", true));
        assert!(!check_ref_format(b"@", true));
        assert!(check_ref_format(b"refs/heads/main", false));
    }

    #[test]
    fn per_worktree_refs_are_classified_correctly() {
        for wt in [
            &b"HEAD"[..],
            b"FETCH_HEAD",
            b"ORIG_HEAD",
            b"MERGE_HEAD",
            b"CHERRY_PICK_HEAD",
            b"REVERT_HEAD",
            b"AUTO_MERGE",
            b"refs/bisect/bad",
            b"refs/worktree/tmp",
            b"refs/rewritten/abc",
        ] {
            assert!(is_per_worktree_ref(wt), "expected per-worktree: {wt:?}");
        }
        for common in [
            &b""[..],
            b"refs/heads/main",
            b"refs/tags/v1.0",
            b"refs/remotes/origin/main",
            b"refs/notes/commits",
            b"refs/stash",
            b"refs/bisect",
        ] {
            assert!(!is_per_worktree_ref(common), "expected common: {common:?}");
        }
    }
}
