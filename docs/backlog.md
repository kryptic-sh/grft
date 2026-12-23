# Backlog

Work raised and not finished, decisions still open, and gaps in what has been
verified. Delete an entry when it ships; `git log` keeps the history.

## Write a refactor plan: file sizes, seams and names (asked by the owner, 2026-12-23)

`AGENTS.md` now carries the org-wide rules on file size, seams, splitting and
naming. Write the plan that brings this repo in line with them, as
`docs/plan/NN-file-splits.md`, listed in `docs/plan/00-index.md`. No split
starts before the plan is reviewed.

No file is past the limits (1,500 production or 3,000 test lines) at `de62775`,
so the plan may turn out to be a short list, or to find nothing to do.

Between 1,000 and 1,500 production lines, to check for a second responsibility:
`crates/grft-repo/src/discover.rs` (1,173).

The plan needs:

- **Seams.** Read each file whole and list its responsibilities; name each new
  module for what it owns. The line counts say where to look, not where to cut.
- **Long functions** that need cutting at their steps, whatever their file's
  size (not measured yet).
- **Names** that break the naming rules, listed from a read of the config keys,
  environment variables, CLI flags, constants, tests and modules. Seen so far:
  the oracle's `GIT_BIN` and `ORACLE_REQUIRE_GIT` lack the `GRFT_` prefix; the
  rest is not checked. Existing names that break the rules are renamed too, each
  in a commit of its own.
- **Order:** one slice per file, set against the other open plans and branches
  that touch the same files.

## Decisions for the owner

- **Make `CI result` a required check?** `main` has no branch protection, and
  every slice is pushed to it directly (AGENTS.md). A required status check on
  `main` would refuse those pushes until a run passes on the commit, which a
  direct push cannot have. Options: keep `main` unprotected and watch CI after
  each push (today's practice), or protect `main`, move delivery to pull
  requests, and require `CI result`.
- **An org-wide error crate.** grft uses `thiserror` for now, as tmxr, krypt and
  hjkl do; hjkl and hrdr also use `anyhow`. The owner wants every kryptic-sh
  project reviewed for how it builds, renders and matches errors, to decide
  whether a shared crate should replace that. Not started; the review spans
  every repo, not only grft.

## Owed

- **Next: phase 04 slice 6, objects and loose storage** (wrap-up 2026-12-12).
  Nothing was started. Clone git's reference first
  (`git clone --depth 1 --branch v2.56.1 https://github.com/git/git.git ref/git`,
  under `gatr job`; a queued clone was stopped at wrap-up before it wrote
  anything), then brief a coder from `docs/plan/04-read-path.md` slice 6.
- **Reviews owed under the coder-reviewer rule (2026-11-28).** For slices 1 to
  3, the last fix round of each went to `main` without a review that came back
  clean. Each needs a reviewer pass over the code as it is now, looped until it
  finds no blockers and no nits.

- **`grft --exec-path` leans on an installed git** until grft has an exec dir of
  its own; see "Decisions" in `docs/plan/01-overview.md`.

- **A crate-only pull request has not run yet.** The `changes` selector was seen
  on pushes to `main`, on a tag and on a docs-only pull request (#6); a pull
  request touching only a crate should skip cargo-deny and cargo-audit in the
  `linux` job.
- **The CI selector's crate groups are coarse:** a change under any `crates/*`
  or `apps/*` selects `rust`, `fuzz` and `oracle` alike; they are not narrowed
  to the crates they depend on. Per-crate reverse-dependency selection would
  need `cargo metadata`; not done, since every crate feeds `apps/grft`.

## Found, not fixed

- **git's cached config lookups add a name cut at a NUL to a lowercased key
  already set.** git 2.56.1, `\0` a real NUL: after `[core] editor = vim` (in
  the same file or an earlier one), `[core "Editor\0"]y = nano` makes
  `git var GIT_EDITOR` print `nano`; alone it leaves the default, and before
  `editor = vim` it prints `vim`. With no value (`y`) after it, `git var`,
  `rev-parse --git-dir` and `status` fail with
  `missing value for 'core.editor'`. `git config --get-all core.editor` prints
  only `vim`, and `--list` shows `core.Editor`. `ConfigFile::get` agrees with
  `config --get`, but the repository settings check (`Reader::finish` in
  `grft-repo/src/settings.rs`) matches names exactly, so by reading the code
  grft accepts the repository git refuses (not run). Presumably git's configset
  normalises a name to find an existing key but stores a new one as written
  (git's source not checked).
- **`0b` integers are now confirmed on every platform, but the comments still
  say unverified.** CI run 48988849970 passed the corpus case
  `binary_integers_as_the_c_library_reads_them` on Windows and macOS, so Git for
  Windows and macOS git refuse `0b` as grft does there. The `READS_BINARY` doc
  in `grft-config/src/value.rs` and the corpus comment still call those
  platforms unverified; musl remains unverified.
- **`0b` integers follow the build, not the platform.** grft reads a `0b` prefix
  in config integers on linux-gnu (`READS_BINARY` in
  `grft-config/src/value.rs`), but git reads it only when it was compiled
  against glibc 2.38 or later. A Linux git built against an older glibc (Debian
  12, Ubuntu 22.04, RHEL 9) refuses it, and grft then differs. Reading git's
  build is not possible from a library; decide whether to expose a switch.
  Unverified: what Git for Windows, macOS and musl do (the CI oracle shows it).
- **`--exec-path=<dir>`**, git's global option that sets the exec path for the
  command that follows, is not implemented; it falls through to "not
  implemented".
- **git's `t/` suite barely starts yet.** test-lib runs `git init` before a
  script's first test unless the script sets `TEST_NO_CREATE_REPO` (only a
  handful do), so nearly every script stops before its tests until grft has
  `init`. It also reads the default hash from `git version --build-options`,
  which grft does not answer, so the CI job sets `GIT_TEST_DEFAULT_HASH=sha1`;
  drop that once `--build-options` matches git.

- **git accepts some over-long object IDs.** git 2.56.1 resolves a SHA-1 ID of
  41 up to 64 digits whose extra digits are zeros (`ce01…464a0` names the same
  blob; 65 digits is "Not a valid object name"), and refuses other extra digits.
  A SHA-256 ID takes no padding: 65 digits already fails. Seen with
  `cat-file -t`; likely the short-ID lookup comparing against a zero-padded ID.
  `ObjectId::from_hex` stays strict, as git's full-ID parser is; the revision
  slice (04, slice 9) must match the lookup's behaviour.
- **`grft-hash` waits on `sha1-checked` 0.11.** Its 0.11 is a release candidate
  only; 0.10.0 uses `digest` 0.10, so `sha2` stays on 0.10.x to share one
  `digest`. Move both when `sha1-checked` 0.11 is stable.
- **`windows-sys` 0.101 is waiting** (seen at the v0.1.1 cut): grft-repo uses
  0.61, and the jump is a new 0.x minor, so `cargo update` does not take it.
  Moving needs the Windows ownership code in `user/windows.rs` checked against
  the new API, which only Windows CI compiles.
- **`grft-hash` API left for the slices that need it:** `io::Write` for `Hasher`
  (streaming a file or a loose object), a short-ID form for abbreviation, and an
  object type for `hash_object`, which takes the type as bytes for now. It is on
  crates.io since 0.1.1: additions are compatible, but changing the type
  `hash_object` takes is breaking and needs a minor bump.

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
- **Discovery details not matched yet:** case-insensitive path comparison under
  `core.ignorecase`, Unicode precomposition of the prefix on macOS
  (`core.precomposeUnicode`), and `-C` into a directory without execute
  permission succeeding.
- **Environment booleans parse through a one-line config.**
  `GIT_DISCOVERY_ACROSS_FILESYSTEM` and `GIT_IMPLICIT_WORK_TREE` are read by
  wrapping the value in a config entry, because `grft-config` exports no bare
  boolean parser; export one and use it.

- **Config values checked after setup, not yet pinned:** undocumented `advice.*`
  names beyond those probing found may be missing.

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

- **Every command spawns `git var` when `GRFT_GIT` is set** and no variable
  decides the system config file: grft has no install prefix of its own, so it
  asks the real git for `GIT_CONFIG_SYSTEM` (and `%(prefix)`). A bad `GRFT_GIT`
  therefore fails every command, `--version` included. Goes away when grft has a
  prefix.
- **Protected config gaps on Windows:** grft does not derive `HOME` when it is
  unset as Git for Windows does, refuses every `~user`, and compares
  `safe.directory` entries case-sensitively. Two ownership exceptions in
  `user/windows.rs` are not shown to work: no step opens a repository at `HOME`
  itself (the `windows` CI job's ownership step only points `HOME` at an empty
  directory), and for files owned by the Administrators group that step has git
  and grft both accept the runner's own repository without printing its owner,
  so it does not show that the exception is what let it through.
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

- **`the_installed_git_answers` never asks a git in CI.** The test in
  `grft-core/src/install.rs` returns early without `GIT_BIN`, which `ci.yml`
  exports only after the step that runs it.

- **The "not implemented" message is stale.** `not_implemented` in
  `grft-command` prints "no git commands are implemented yet", though `version`
  and parts of `rev-parse` are. Name the command that isn't, and update the
  tests that pin the text in `apps/grft/tests/cli.rs` and `grft-command`.
- **The Homebrew formula's completion and man page steps have never run**, as
  nothing installs it: `brew style` only reads the formula. The AUR template's
  `package()` runs in the `linux` job.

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

- **Two Windows sides of discovery are not pinned against Git for Windows:**
  `search::device` gives every directory one device, so the search never stops
  at a filesystem boundary, and `user::may_execute` is always true, as Windows
  has no execute permission. Neither was probed; the oracle's sandbox is one
  filesystem and has no case where either would differ. The `enterable` unit
  test (`a_directory_only_others_can_enter_is_not_enterable`) skips its
  assertion when run as root.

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

## CI and release pipeline

- **The verdict jobs cannot check what `changes` selected.** `changes` picks
  four job groups (`rust`, `deps`, `fuzz`, `oracle`) in `scripts/ci-changes.sh`,
  so there is no per-job list for `ci-result` to be checked against; a job added
  with the wrong group name would read as skipped. Inside the `linux`, `windows`
  and `macos` jobs the `deps` and `oracle` groups select steps, which
  `ci-result` and `tag-release-status` cannot see at all, so those steps are
  skipped only when the group is exactly `false`. Left as it is until the groups
  need splitting.
- **The `build` job keeps its own `setup-rust-toolchain` steps:** it was left
  alone when the check jobs moved to `rust-checks`.
- **The Alpine package still builds from `pkg/alpine/APKBUILD.in`.** The
  template installs `grft.post-install`, the message that grft is never
  installed as `git`, which the generated APKBUILD of `alpine-apk` cannot
  (compared by reading `render_generated` at `v0.9.0`: it installs the binary,
  `LICENSE`, `README.md`, the completions and the man pages, which the template
  does too, and nothing else). So the job passes `template:`; its
  `# Maintainer:`, description, homepage and license are the action's
  placeholders, filled from `apps/grft/Cargo.toml`. Moving to the generated form
  needs the action to take a post-install script.
- **The release environment and its secrets.** The `release` environment exists,
  with a `v*` tag policy and no secrets. Until the owner moves them, the jobs
  that use it (`publish-crates`, `aur-bin`, `brew-tap`, `scoop-bucket`) read the
  repository's or organisation's. The owner runs, for each of
  `CARGO_REGISTRY_TOKEN`, `AUR_SSH_KEY`, `BREW_SSH_KEY` and `SCOOP_SSH_KEY`:
  `gh secret set <NAME> --env release -R kryptic-sh/grft`, then deletes any
  repository-level copies.
- **The AUR and Homebrew channels render from templates, not generated.**
  `aur-bin` and `brew-tap` can generate a file, but not what grft's carry: the
  PKGBUILD's `install=` script (`pkg/aur/grft-bin.install`, which `aur-bin` only
  takes as an extra file; its generated PKGBUILD has no `install=`) and the
  formula's `caveats` block, both the note that grft never shadows `git`. Only
  Scoop is generated, and renders the manifest `pkg/scoop/grft.json.in` did,
  byte for byte (rendered offline from the action's `render_generated`, not by a
  run) but for the description, which is now the crate's. Moving AUR or Homebrew
  to generated mode needs the action to take an install script or caveats text.
  The real jobs succeeded on tag `v0.1.1` (run 48995727407) with their steps
  inline, and on tag `v0.2.0` (run 51178289625) through the shared actions.
  `rehearse-release` dry-runs them on pushes to `main` while the current version
  has a release, and all three dry runs passed in CI run 50888058849.
- **The bump commit's run skips the channel dry runs.** They read the `.sha256`
  files of the current version's release, which does not exist until its tag is
  pushed, so the run of the bump commit (before the tag) skips them and the
  first run that exercises them is the next push to `main` after the release. A
  change to the packages made in a release cut is therefore first rehearsed
  after it ships.
- **`publish-crates` against the old publish script.** The old script ran
  `cargo publish` for six crates in a hand-kept `ORDER` (failing on a drift from
  the workspace's publishable members), paused 25 s after each, and refused any
  crate already on crates.io whose `.crate` checksum differed from this tree's.
  `crates-publish` (unchanged since `v0.6.0`, so as at the `v0.8.0` pin) works
  the order out from the workspace's path dependencies, so a new member needs no
  list; makes up to six attempts on a `429`, as before (the timestamp crates.io
  gives, else eleven minutes); and treats a published crate with another
  checksum as unchanged when only `.cargo_vcs_info.json` and `Cargo.lock`
  differ, which the old script failed. It waits for the sparse index to list
  each crate it published (the `index-wait` input, default 3600 s, which
  `ci.yml` leaves as it is), retries an upload that crates.io answered with a
  server error, and retries when cargo cannot see a dependency uploaded moments
  ago. `grft` reaches its other crates through a chain of dependencies, so a
  slow index would show here before it does in a single-crate repository.
- **A dispatched run on a tag ref still publishes.** The publish jobs gate on
  `startsWith(github.ref, 'refs/tags/v')`, not on the event, so a
  `workflow_dispatch` on a tag ref publishes (a dispatch from a branch publishes
  nothing). `github-release` refuses to overwrite assets, so a dispatch on an
  already released tag fails there before anything else publishes.
  `tag-release-status` is not limited to pushes, so it judges that run too.

## Not set up yet

- **Release pipeline gaps, deliberate for now.** No `.deb` or `.rpm` (no channel
  consumes them) and no Windows arm64 build (hrdr has none; gatr does).
