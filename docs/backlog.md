# Backlog

Work raised and not finished, decisions still open, and gaps in what has been
verified. Delete an entry when it ships; `git log` keeps the history.

## Decisions for the owner

- **An org-wide error crate.** grft uses `thiserror` for now, as tmxr, krypt and
  hjkl do; hjkl and hrdr also use `anyhow`. The owner wants every kryptic-sh
  project reviewed for how it builds, renders and matches errors, to decide
  whether a shared crate should replace that. Not started; the review spans
  every repo, not only grft.

## Owed

- **`grft --exec-path` leans on an installed git** until grft has an exec dir of
  its own; see "Decisions" in `docs/plan/01-overview.md`.

## Found, not fixed

- **`apps/grft` panics on a non-UTF-8 argument.** `main` reads
  `std::env::args()`, which panics when argv is not valid Unicode; git takes any
  bytes. Goes away with real argument parsing over `args_os`.
- **`grft --version` panics when stdout cannot be written** (`println!`, e.g. to
  `/dev/full`); git ignores the failed write and exits 0, as `--exec-path` now
  does.
- **`--exec-path=<dir>`**, git's global option that sets the exec path for the
  command that follows, is not implemented; it falls through to "not
  implemented".
- **git's `t/` suite barely starts yet.** test-lib runs `git init` before a
  script's first test unless the script sets `TEST_NO_CREATE_REPO` (only a
  handful do), so nearly every script stops before its tests until grft has
  `init`. It also reads the default hash from `git version --build-options`,
  which grft does not answer, so the CI job sets `GIT_TEST_DEFAULT_HASH=sha1`;
  drop that once `--build-options` matches git.

- **git accepts some over-long object IDs.** git 2.56.1 resolves a 41- or
  42-digit SHA-1 ID whose extra digits are zeros (`ce01…464a0` names the same
  blob), and refuses other extra digits. Seen with `cat-file -t`; likely the
  short-ID lookup comparing against a zero-padded ID. `ObjectId::from_hex` stays
  strict, as git's full-ID parser is; the revision slice (04, slice 9) must
  match the lookup's behaviour.
- **`grft-hash` waits on `sha1-checked` 0.11.** Its 0.11 is a release candidate
  only; 0.10.0 uses `digest` 0.10, so `sha2` stays on 0.10.x to share one
  `digest`. Move both when `sha1-checked` 0.11 is stable.
- **`grft-hash` API left for the slices that need it:** `io::Write` for `Hasher`
  (streaming a file or a loose object), a short-ID form for abbreviation, and an
  object type for `hash_object`, which takes the type as bytes for now. The
  crate is unpublished, so changing these costs nothing yet.

- **`git config --get` needs lookup-key validation made public.** grft-config
  turns a key git refuses into "no match"; `config --get` must print git's
  `key does not contain a section: ...` or `invalid key: ...` (exit 1). Due with
  the `config` command (04, slice 11).
- **Config error messages are not byte-exact yet.** They render non-UTF-8 bytes
  in a path, name or value as replacement characters, where git prints the raw
  bytes; the CLI needs a byte-exact writer for errors.
- **Config origins never seen from git:** the `submodule-blob`, named command
  line and "other" wordings in `grft_config::Origin` come from reading git's
  source only; no command run reached them.

## Coverage gaps

- **The config size cap is checked against git's source, not git.** Past
  `INT_MAX` characters git reads NULs; grft's `READ_LIMIT` behaviour is tested
  with a lowered limit, and its expected results come from reading `config.c`,
  not from running git on a 2 GiB file.

- **A successful `--exec-path` run is unit-tested on Unix only.** The tests that
  run a stand-in git are shell scripts (`#[cfg(unix)]`); on Windows only the
  oracle covers it.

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
