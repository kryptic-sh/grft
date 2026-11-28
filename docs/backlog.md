# Backlog

Work raised and not finished, decisions still open, and gaps in what has been
verified. Delete an entry when it ships; `git log` keeps the history.

## Decisions for the owner

- **An exact execute-permission check needs `libc` (or `rustix`).** git checks a
  repository's `objects` and `refs` with `access(X_OK)`. std exposes no uid or
  gids, so grft's `enterable` is exact for directories (it looks up `dir/.`) and
  for root, but treats a non-directory executable only by group or other as
  enterable where git, for a user outside that class, does not. Exact behaviour
  means adding `libc` as a direct dependency of `grft-repo` (it is already in
  `Cargo.lock` through `tempfile`). The case is contrived: `refs` or `objects`
  replaced by an executable file.

- **An org-wide error crate.** grft uses `thiserror` for now, as tmxr, krypt and
  hjkl do; hjkl and hrdr also use `anyhow`. The owner wants every kryptic-sh
  project reviewed for how it builds, renders and matches errors, to decide
  whether a shared crate should replace that. Not started; the review spans
  every repo, not only grft.

## Owed

- **`grft --exec-path` leans on an installed git** until grft has an exec dir of
  its own; see "Decisions" in `docs/plan/01-overview.md`.

## Found, not fixed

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

- **git aborts on a compat object format equal to the object format.**
  `extensions.compatObjectFormat` naming the repository's own format makes git
  2.56.1 die with `BUG: ... hash_algo and compat_hash_algo match` (exit 134).
  grft does not imitate the abort and the corpus has no case for it; decide what
  grft should do when git fixes it.
- **Discovery reads only the repository's own config.** A `core.bare` in
  `~/.gitconfig` changes git's `--is-bare-repository`; `safe.directory` and
  `safe.bareRepository` would refuse repositories git refuses. Slice 5 brings
  the protected scopes in.
- **Discovery details not matched yet:** git's `'$GIT_DIR' too big` check,
  case-insensitive path comparison under `core.ignorecase`, Unicode
  precomposition of the prefix on macOS (`core.precomposeUnicode`), a warning
  about an unreadable config lost when setup then fails, and `-C` into a
  directory without execute permission succeeding.
- **`grft-repo` holds a second copy of grft-config's integer rules.**
  `settings::parse_unsigned` reads unsigned sizes (`core.packedgitlimit` and the
  like, which git reads as unsigned long) by repeating grft-config's signed
  reader for the unsigned range, because grft-config has no unsigned reading.
  Move it into grft-config beside `int64`, so a fix lands once.
- **Environment booleans parse through a one-line config.**
  `GIT_DISCOVERY_ACROSS_FILESYSTEM` and `GIT_IMPLICIT_WORK_TREE` are read by
  wrapping the value in a config entry, because `grft-config` exports no bare
  boolean parser; export one and use it.

- **Config values checked after setup, not yet pinned:** `pack.packsizelimit`
  and `index.maxpathlen` values between `i64::MAX` and `u64::MAX` are refused as
  out of range; git reads them as unsigned long and may accept them (not
  probed). Undocumented `advice.*` names beyond those probing found may be
  missing. Only the repository's own config is checked so far.
- **A config that is a directory, on Windows,** probably fails with a fatal
  access error where Linux warns and then fails with "unknown error occurred
  while reading the configuration files". Unverified.

- **grft reads at most 64 MiB of a config file** (`settings::CONFIG_READ_MAX`),
  a deliberate cap against hostile files; git reads up to 2^31-1 characters, so
  a valid config larger than 64 MiB reads as cut off in grft.
- **Repository settings checked by `rev-parse <args>`** (`REPOSITORY_KEYS`) and
  the `advice.*` names are what probing found; git may check keys nobody tried.
- **Error messages are built as UTF-8**, so a byte at or above 0x80 in a config
  value prints as U+FFFD where git prints the byte. Everything else in git's
  sanitising (control characters as `?`) is matched.
- **`rev-parse --local-env-vars`, `--sq-quote` and `--parseopt`** are not
  implemented; they fall through to "not implemented" before setup.

## Coverage gaps

- **Discovery on Windows is unrun:** the execute-permission check and the stat
  of the working directory have Windows sides that no test exercises, and the
  `enterable` unit test skips its assertion when run as root.

- **Discovery's corpus leaves out** the filesystem-boundary message (checked by
  a probe only; the oracle's sandbox is one filesystem) and the empty-entry rule
  for `GIT_CEILING_DIRECTORIES`. An empty `commondir`'s message ends with an
  errno text pinned from Linux.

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
