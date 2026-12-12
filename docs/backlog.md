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

- **Reviews owed under the coder-reviewer rule (2026-11-28).** These went to
  `main` without a review that came back clean: the fixes after slice 4's final
  review (in `c751a8a`), the macOS fix `548ed39` and the Windows fix `4b2d53b`,
  and, for slices 1 to 3, the last fix round of each. Each needs a reviewer pass
  over the code as it is now, looped until it finds no blockers and no nits.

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

## Scope PR CI runs to the jobs a change needs (asked by the owner, 2026-11-28)

A pull request runs every CI job, whatever files it touches. Run only the jobs
whose inputs changed, judged from the PR's changed files. Not started.

- **What exists:** three workflows, none filtering by path. `ci.yml` runs on
  pull requests, pushes to `main`, `v*` tags and by hand: `fmt`, `clippy`,
  `test` and `smoke` on Linux, macOS and Windows, `docs`, `machete`, `deny`,
  `audit`, `fuzz-replay`, the `oracle` on all three platforms, and `t-suite`
  (git's own test suite; already limited by `if:` to pushes to `main` and manual
  runs). `fuzz.yml` runs on pushes to `main`, nightly and by hand; `cron.yml`
  weekly and by hand.
- **How, without a new dependency:** a first job lists the PR's changed files
  against its base (`git diff --name-only`) and maps them to the jobs that need
  them, and the other jobs read its outputs in their `if:`. Changes to
  `.github/`, the lockfile or the toolchain pin select everything; in a Cargo
  workspace a changed crate selects its reverse dependencies too (here every
  `crates/*` feeds `apps/grft`, the oracle and `fuzz/`, whose own lockfile and
  workspace count as an input). A path-filter action such as
  `dorny/paths-filter` would be a new dependency, which is the owner's call.
- **Keep:** pushes to the default branch, tags and scheduled runs still run
  everything. A skipped job says why in the run summary rather than passing
  silently, and since a job skipped by `if:` reports as skipped, required checks
  and any release job's `needs` must tolerate it; one summary job to require is
  the usual answer.

- **Every command spawns `git var` when `GRFT_GIT` is set** and no variable
  decides the system config file: grft has no install prefix of its own, so it
  asks the real git for `GIT_CONFIG_SYSTEM` (and `%(prefix)`). A bad `GRFT_GIT`
  therefore fails every command, `--version` included. Goes away when grft has a
  prefix.
- **Protected config gaps on Windows:** grft does not derive `HOME` when it is
  unset as Git for Windows does, refuses every `~user`, and compares
  `safe.directory` entries case-sensitively; the administrator and `HOME`
  ownership exceptions are unverified until the `ownership` CI job runs.
- **`-c` and unknown commands, `--config-env`:** git reads `-c` for an unknown
  command too (to look up aliases); grft does not yet, and `--config-env` is not
  implemented.
- **`safe.bareRepository` with no value** makes git 2.56.1 segfault; grft
  refuses it with git's parse error instead.

- **`includeIf` details not pinned:** how Git for Windows matches `gitdir` paths
  (separators, case), and `hasconfig` with a URL key that has no value (git
  segfaults; grft ignores the entry). `%(prefix)/` in include paths is expanded
  through `safe::Interpolation` as in `safe.directory`, with the installed git's
  prefix asked for on demand, and read only against git 2.56.1 on Linux.
- **`onbranch` in a reftable repository never matches in grft.** git resolves
  `HEAD` through the reftable, where the `HEAD` file only says `.invalid`, so
  `onbranch:main` is true in git for a repository on `main` and false in grft.
  It waits for the reftable reader (`docs/plan/04-read-path.md`, slice 8); the
  corpus has the case in `known_divergences.toml`. grft follows a chain of loose
  symbolic refs up to git's limit but not one through `packed-refs` or a
  reftable.
- **A leftover `GRFT_FINDING_EXEC_PATH` skips the system config** for every
  command but `--exec-path` (grft then does not ask git for the system file).
  Anyone who can set it can set `GIT_CONFIG_NOSYSTEM` too; decide whether it
  should fail instead.
- **grft needs git 2.42 or later as `GRFT_GIT`** for
  `git var GIT_CONFIG_SYSTEM`; an older git fails every command with a message
  saying so. Checked only against a script standing in for an old git.

- **Include fan-out is exponential, in git as in grft.** A config file that
  includes the next one k times, ten deep, makes k^10 reads; a hostile
  repository's config can make both very slow. Matching git's limits keeps grft
  no worse; a total-read cap would make it better but differ from git.

## Coverage gaps

- **Slice 5's Windows and macOS sides are compiled only by CI:** the
  `GetVolumeInformationW` root (`C:\`) in `user/windows.rs` has no test, and the
  `%(prefix)/` include case in the corpus reaches the work directory by `..`
  from git's prefix, which holds on Unix only: the case runs there alone, so
  `%(prefix)/` in a `gitdir:` or `worktree:` condition and in an include path is
  unverified on Windows. `./` in a condition whose including file's directory
  has no real path is fatal in grft and in git 2.56.1 (seen with
  `GIT_CONFIG_GLOBAL=/proc/self/fd/3` on a file whose directory was deleted:
  `Invalid path '<dir>': No such file or directory`); the corpus cannot open
  such a descriptor, so only a unit test covers it.

- **Miri cannot run the real foreign calls** in `grft-repo` (`geteuid`,
  `access`, `getpwnam_r`, the Windows token and SID calls): its job runs the
  logic around them with the call replaced, and the tests that touch the real
  filesystem or make the real call are skipped under it.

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
