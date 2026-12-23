# Two dependency upgrades are waiting

2026-11-28

- **`sha1-checked` 0.11** is a release candidate only. 0.10.0 uses `digest`
  0.10, so `sha2` stays on 0.10 to share one `digest`. Move both when 0.11 is
  stable.
- **`windows-sys` 0.101:** `grft-repo` uses 0.61, and the jump is a new 0.x
  minor, so `cargo update` does not take it. Moving needs the Windows ownership
  code in `user/windows.rs` checked against the new API, which only Windows CI
  compiles.
