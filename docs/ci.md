# CI and release

What `.github/workflows/ci.yml` does is in its comments. These are the limits
and decisions they do not say.

## Limits

- `changes` picks job groups (`rust`, `deps`, `fuzz`, `oracle`) in
  `scripts/ci-changes.sh`, so there is no per-job list for `ci-result` to check
  the selection against: a job added under a wrong group name would read as
  skipped. Left until the groups need splitting.
- A change to the AUR, Homebrew or Scoop package made in a release cut is first
  rehearsed after it ships, since the bump commit's run skips their dry runs.

## Not built

- No `.deb` or `.rpm`, since no channel consumes them, and no Windows arm64
  build.
- No Intel macOS build since 0.2.0: `cargo install grft --locked` builds it from
  source, and nothing in CI builds or runs grft there.
