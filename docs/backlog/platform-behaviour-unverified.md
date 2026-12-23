# Behaviour not checked against git outside Linux

2026-11-28

Each needs a probe or a corpus case run against git on that platform.

Windows, against Git for Windows:

- The two ownership exceptions in `user/windows.rs` are not shown to work: no CI
  step opens a repository at `HOME` itself (the ownership step only points
  `HOME` at an empty directory), and for files owned by the Administrators group
  the step has git and grft both accept the runner's own repository without
  printing its owner, so it does not show that the exception is what let it
  through.
- The `GetVolumeInformationW` root (`C:\`) in `user/windows.rs` has no test.
- `search::device` gives every directory one device, so the search never stops
  at a filesystem boundary, and `user::may_execute` is always true. Neither was
  probed; the oracle's sandbox is one filesystem and has no case where either
  would differ.
- `includeIf` `gitdir` matching: `conditional_includes_in_a_repository` runs
  there and compares relative patterns, `gitdir/i` and the `{work}` ones as the
  sandbox spells them. Those hold the native temp path, `\` and all. No case
  writes an absolute pattern with `/` (`C:/…`), or a drive letter in the other
  case.
- `%(prefix)/` in a `gitdir:` or `worktree:` condition and in an include path:
  `the_runtime_prefix_in_includes_and_conditions` runs on Linux and macOS only,
  reaching the work directory by `..` from git's prefix, which holds on Unix.
- `~user` in a path value: grft refuses every one, as git refuses an unknown
  user (`user::home_of`).

musl:

- Whether git reads `0b` config integers.
