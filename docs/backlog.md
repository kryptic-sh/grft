# Backlog

Work raised and not finished, decisions still open, and gaps in what has been
verified. Delete an entry when it ships; `git log` keeps the history.

## Decisions for the owner

The plan is written against proposed answers, listed under "Proposed decisions"
in `docs/plan/01-overview.md`. None is confirmed yet:

- **Compatibility target:** git 2.56.1, built from its tag in CI.
- **Proof of compatibility:** the differential oracle and corpus first, git's
  `t/` suite once the write path can build its fixtures.
- **Object formats:** SHA-1 and SHA-256 designed in together, SHA-1 tested
  first.
- **gitoxide:** not reused; general-purpose crates (zlib, hashing) allowed, each
  recorded when added.
- **First slice:** the read path, after the oracle.

## Coverage gaps

- **The oracle on macOS and Windows.** Phase 03 runs it on Linux only, as tmxr's
  does; building git 2.56.1 from source on the other two runners is not planned
  yet.

## Not set up yet

- **No release pipeline.** CI checks, but nothing builds release binaries or
  publishes to crates.io and the package channels (AUR, Homebrew tap, Scoop
  bucket, Alpine) the way tmxr and hrdr do. It waits for a release worth
  shipping.
