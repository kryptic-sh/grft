# Backlog

Work raised and not finished, decisions still open, and gaps in what has been
verified. Delete an entry when it ships; `git log` keeps the history.

## Decisions for the owner

- **What `git --exec-path` reports** (phase 04, first step). git's `t/` suite
  needs it to succeed, and it names where git's helper programs live. Options:
  real git's directory (works at once, but leans on an installed git), or a grft
  exec dir whose `git-*` entries grft answers itself (self-contained, and what
  fixes krypt's `file://` clones needing `git-upload-pack` on `PATH`). Proposed:
  real git's first for the `t/` runner, grft's own later.
- **Crates for the read path:** zlib (`flate2`, or `zlib-rs` behind it), SHA-1
  with collision detection as git uses (`sha1-checked`), SHA-256 (`sha2`). Each
  is a new dependency. The network phase adds an HTTP and TLS stack (krypt uses
  rustls).
- **Other consumers.** Only krypt (`gix`) and hjkl (`git2`) were found under
  `~/Projects`. Projects elsewhere, or features they lack besides stash, would
  change what the later phases put first.
- **Reserving `grft` and `grft-core` on crates.io** (free on 2026-11-27): a
  manual 0.1.0 publish, or the release pipeline brought forward.
- **The oracle on macOS and Windows:** build git 2.56.1 there too (slow on
  Windows), or use the runners' preinstalled git, a different release, for
  checks that do not depend on the version.

## Coverage gaps

- **What the oracle's snapshot leaves out.** It compares refs, reflogs, objects
  by content, `ls-files --stage`, the repository's `config` file, `fsck` and the
  files outside `.git`. Not compared: index extensions and stat data, how refs
  are stored (loose or packed), the contents of nested repositories' `.git`
  (submodules, a repository `init`ed in a subdirectory), worktrees' private
  directories, and hooks. Each needs a section in `grft-compat-oracle`'s
  `snapshot` when a command that writes it lands.
- **A command whose child outlives it can hang the oracle.** `process::run`
  kills the command at `COMMAND_TIMEOUT`, but still waits for its stdout and
  stderr to close; a grandchild holding them open (a daemon a command starts)
  would block it. Nothing in the corpus does this yet.

## Not set up yet

- **No release pipeline.** CI checks, but nothing builds release binaries or
  publishes to crates.io and the package channels (AUR, Homebrew tap, Scoop
  bucket, Alpine) the way tmxr and hrdr do. It waits for a release worth
  shipping.
