# Discovery and `safe.directory` differ from git in corners

2026-11-28

- `core.ignorecase`: grft compares paths case-sensitively in discovery.
- `core.precomposeUnicode`: grft does not precompose the prefix on macOS.
- `-C` into a directory without execute permission succeeds in grft
  (`change_dir` only checks that it is a directory); git, which changes into it,
  needs the permission.
- Windows: grft does not derive `HOME` when it is unset, as Git for Windows
  does, and compares `safe.directory` entries case-sensitively.
