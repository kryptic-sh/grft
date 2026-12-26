# Refactor: files, seams, names and Rust idiom

**Status:** planned (2026-12-23), at the owner's request. Nothing is done, and
nothing starts until the owner says so.

The rules are [AGENTS.md](../../AGENTS.md)'s organisation rules and its "This
project" section, which wins where they differ. git's own names, messages and
formats are fixed from outside and do not change anywhere in this plan.

## Survey

Measured at `a4a94dd`. Production / inline-test lines; a sibling `tests.rs` is
noted apart. No Rust file is past 1,500 production or 3,000 test lines.

| File                                   | Prod / tests   | Verdict                                                                                                                |
| -------------------------------------- | -------------- | ---------------------------------------------------------------------------------------------------------------------- |
| `.github/workflows/ci.yml`             | 1,311 / none   | two responsibilities, checks and release: long scripts to `scripts/`, release jobs to `release.yml` (owner's decision) |
| `crates/grft-repo/src/discover.rs`     | 1,173 / 499    | `discover/{options,error,repository,work_tree,head}.rs`; the setup steps stay                                          |
| `crates/grft-repo/src/settings.rs`     | 787 / 411      | reading one file joins `config.rs`; `settings/{error,check}.rs`; `Reader` stays                                        |
| `crates/grft-repo/src/include.rs`      | 584 / 0 (+831) | `include/condition.rs`; the walk stays                                                                                 |
| `crates/grft-repo/src/path.rs`         | 558 / 392      | `path/realpath.rs`, and `os_error.rs` (C's error wording is not about paths)                                           |
| `crates/grft-compat-oracle/src/lib.rs` | 552 / 204      | `corpus.rs` (the case file format), `programs.rs` (finding git and grft); running and comparing stay                   |
| `crates/grft-command/src/lib.rs`       | 422 / 148      | `global_options.rs`, `early_config.rs`; dispatch stays                                                                 |
| `crates/grft-repo/src/safe.rs`         | 313 / 0 (+554) | `interpolation.rs`: `~` and `%(prefix)/` also serve include paths and conditions                                       |
| `crates/grft-core/src/exec_path.rs`    | 203 / 220      | asking the installed git moves to `install.rs`; `--exec-path` stays                                                    |
| `fuzz/src/lib.rs`                      | 445 / 0        | leave: one body per target. Look again when the object and pack targets land                                           |
| `crates/grft-config/src/parse.rs`      | 418 / 0 (+449) | leave: one parser with its cursor                                                                                      |
| `crates/grft-repo/src/user.rs`         | 286 / 212      | leave: one question per OS, and the Unix side is short                                                                 |
| `apps/grft/src/docs.rs`                | 233 / 102      | leave: completions and man pages from one model                                                                        |

Every other production `.rs` file, the three workflows and
`scripts/ci-changes.sh` were read and need no split. Test-only files were
measured, not read through. The packaging templates under `pkg/` and the corpus
TOML files were not read; all are under the limits.

## Long functions

Lines from the signature to the closing brace.

| Function (file)                        | Lines | Cut at                                                                        | Slice |
| -------------------------------------- | ----- | ----------------------------------------------------------------------------- | ----- |
| `check` (`settings.rs`)                | 157   | one function per long `Kind` arm; the `match` stays                           | 2     |
| `run` (`grft-command`)                 | 116   | reading the global options, apart from dispatching the command                | 6     |
| `set_up` (`discover.rs`)               | 101   | resolving the work tree, the `GIT_REFERENCE_BACKEND` override, naming git dir | 1     |
| `realpath` (`path.rs`)                 | 98    | following one symbolic link                                                   | 3     |
| `owns` (`user/windows.rs`)             | 93    | describing who owns the path, for the refusal                                 | 22    |
| `Format::extension` (`format.rs`)      | 74    | the `refstorage` arm                                                          | 11    |
| `tokens` (`user/windows.rs`)           | 70    | the linked elevated token                                                     | 22    |
| `inventory::build`                     | 68    | listing git's commands, apart from counting the corpus                        | 11    |
| `Parser::header` (`parse.rs`)          | 66    | reading the quoted subsection                                                 | 11    |
| t-suite summary, two ownership scripts | 64–75 | out of the workflow into `scripts/`                                           | 9     |

Left: `answer` (`rev_parse.rs`, 72) and `Walk::condition` (`include.rs`, 63) are
one arm per case. The fuzz bodies `config_file` and `safe_directory` are lists
of assertions. The long test functions are tables.

## Names

Before 1.0, so no aliases. Every user-visible rename below is a compile error
for a library user unless the last column says otherwise, and takes a `Breaking`
changelog entry.

| Old                                                         | New                                                                                      | Kind          | Who sees it; an old name left behind                                                           |
| ----------------------------------------------------------- | ---------------------------------------------------------------------------------------- | ------------- | ---------------------------------------------------------------------------------------------- |
| `GIT_BIN`                                                   | `GRFT_TEST_GIT`                                                                          | env var       | contributors and CI. A plain rename would skip git and still pass, so it is refused (slice 13) |
| `ORACLE_REQUIRE_GIT`                                        | `GRFT_TEST_REQUIRE_GIT`                                                                  | env var       | the same: a missing git would stop being a failure. Refused (slice 13)                         |
| `ONLY_RUN`, `BOTH` (oracle unit tests)                      | `GRFT_TEST_ONLY_RUN`, `GRFT_TEST_BOTH`                                                   | test variable | nobody                                                                                         |
| `GIT_VERSION`, `GIT_SHA256`, `MINGIT_SHA256`, `GIT_SRC`     | the same with `GRFT_CI_` in front                                                        | CI variable   | CI only; an unset one expands to nothing                                                       |
| `SCRIPT_TIMEOUT`, `SCRIPT_KILL_AFTER`                       | `GRFT_CI_SCRIPT_{TIMEOUT,KILL_AFTER}_SECS`                                               | CI variable   | CI only                                                                                        |
| `TAG`, `CRATES`, `REPOSITORY` (step `env`)                  | `GRFT_CI_{TAG,CRATES,REPOSITORY}`                                                        | CI variable   | CI only, and only a tag runs some of these steps                                               |
| `TARGET`, `SECONDS_TO_RUN`, `SMOKE_SECONDS`, `LONG_SECONDS` | `GRFT_FUZZ_{TARGET,SECS,SMOKE_SECS,LONG_SECS}`                                           | CI variable   | CI only                                                                                        |
| `GIT_DIR_MAX`, `CONFIG_READ_MAX`, `GITFILE_MAX`             | `..._MAX_BYTES`                                                                          | public const  | library                                                                                        |
| `COMMONDIR_MAX`, `SHALLOW_PIECE_MAX`, `REPORT_LINE_MAX`     | `..._MAX_BYTES`                                                                          | public const  | library                                                                                        |
| `HEAD_READ_MAX`, `HEAD_READ`                                | `HEAD_READ_MAX_BYTES`, `HEAD_CHECK_MAX_BYTES`                                            | const         | nobody                                                                                         |
| `PASSWD_BUFFER_MAX`, `PASSWD_BUFFER_START`                  | `..._BYTES`                                                                              | const         | nobody                                                                                         |
| `READ_LIMIT` (`parse.rs`, counts characters)                | `READ_MAX_CHARS`                                                                         | const         | nobody                                                                                         |
| `ExecPathError`                                             | `InstalledGitError` (it covers every query of git)                                       | public type   | library                                                                                        |
| `grft_repo`'s private `settings::ConfigFile`                | `FileContents` (`grft_config` has a `ConfigFile`)                                        | type          | nobody                                                                                         |
| `include::From`                                             | `Site` (it hides the `From` trait)                                                       | type          | nobody                                                                                         |
| `CommonDir::rep`                                            | `path`                                                                                   | field         | nobody                                                                                         |
| `discover::os`, `grft_command::os`                          | `to_os_path`, `os_string`                                                                | function      | nobody                                                                                         |
| `lengths`                                                   | `each_format_has_its_id_lengths`                                                         | test          | nobody                                                                                         |
| `unix_roots`, `windows_roots`                               | `a_unix_root_is_the_leading_slash`, `windows_roots_are_measured_as_git_for_windows_does` | test          | nobody                                                                                         |
| `absolute_paths`                                            | `a_path_is_absolute_when_it_starts_at_a_root`                                            | test          | nobody                                                                                         |
| `the_empty_blob`, `a_small_blob`, `a_blob_with_a_nul_byte`  | `..._hashes_as_git_hashes_it`                                                            | test          | nobody                                                                                         |
| `the_empty_tree`, `a_commit`                                | `..._hashes_as_git_hashes_it`                                                            | test          | nobody                                                                                         |
| `values_of_the_wrong_type` (`format.rs`)                    | `a_format_value_of_the_wrong_type_is_refused`                                            | test          | nobody                                                                                         |
| `the_work_tree_precedence`                                  | `the_work_tree_follows_git_s_precedence`                                                 | test          | nobody                                                                                         |

Stay: `GIT_*`, `HOME`, `SUDO_UID`, `XDG_CONFIG_HOME`, every git flag and
message; `GRFT_GIT`, `GRFT_BIN`, `GRFT_FINDING_EXEC_PATH` and
`GRFT_TEST_ONLY_IN_ENV` already carry the prefix; `--completions`, `--man`,
`--man-dir`. grft defines no config key of its own.

## Rust idiom

The shared clippy lints are on for every workspace member. What is left:

**Duplicated knowledge**

- C's `isspace` set is written four times (`grep -n '0x0b' crates/*/src/*.rs`):
  `is_space` (`command_line.rs`), `skip_blanks` (`value.rs`), `Class::has`
  (`wildmatch.rs`), `parse_sudo_uid` (`user.rs`). One function.
- C's `strtoul` with sign and whitespace is written in `parse_count` and in
  `parse_sudo_uid`. One function; each caller keeps its own overflow rule.
- Splitting a ref storage at `://` is in `discover::split_payload` and again in
  `Format::extension`.
- `copy_error` is in both `discover.rs` and `include.rs`.
- Lossy display of bytes is `path::display`, `format::lossy` and a closure in
  `SettingProblem::lines`.
- `~user/rest` is split in `Interpolation::expand` and in `Walk::home_prefix`.
- `install.rs` and `NO_CONFIG_FILES` spell `GIT_CONFIG_SYSTEM`,
  `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_NOSYSTEM` and `GIT_DIR` as literals where
  constants exist. `discover::vars` and `config::vars` each define `HOME`.
- `discover::config_bool` builds a fake config file to read one boolean.
  `grft-config` has `parse_bool` and does not export it.

**Types**

- `layout::common_dir` returns `(Vec<u8>, bool)`; `discover.rs` turns it back
  into its own `CommonDir` struct. The struct moves to `layout.rs` and is
  returned.
- `include::read` returns `(Vec<Loaded>, bool)`. A struct.
- `check_config` and `config::read_early` return
  `(Vec<Warning>, Result<(), DiscoverError>)`, which is `Discovery` without the
  repository. One generic outcome type.
- `check_config`'s and `Reader::finish`'s `repository_settings: bool` becomes an
  enum.
- `Options::bad_booleans` is a list looked up by variable name, beside
  `command_line`, which is already a `Result`. The three booleans become
  `Result<bool, BadBoolean>`, and `BadBoolean` implements `Error`.
- The message level is a `&str` (`Warning::level`, `report_line`). An enum of
  warning, error and fatal.

**Errors**

- The source is dropped from the chain in
  `DiscoverError::{Cwd, CommandLine, IncludeLine, CommandLineInclude}`,
  `GitfileError::{StatFailed, OpenFailed, Syntax}` and `FormatError::Entry`.
  Mark them `#[source]`; no message changes.
- The I/O error is thrown away in `DiscoverError::{ErrorReading, GitfileRead}`
  and `GitfileError::ReadFailed`. Keep it as the source.
- `rev_parse`'s `setup` and `answer` return `Result<_, String>`. A typed
  `thiserror` enum for `grft-command`.

**Unsafe** (`user/windows.rs`)

- `sid_bytes` is a safe function that reads through a raw pointer. It becomes an
  `unsafe fn` with `# Safety`.
- `account`, `sid_string` and `as_psid` are safe and take any `&[u32]`, which
  Windows then reads as a SID. A `Sid` newtype that only `sid_bytes` builds.

**Clones**

- `safe::check_with` clones the whole protected config on every use; return a
  slice of what it keeps.
- `Source::CommandLine` owns a clone of the command line's entries at both of
  its build sites, and `IncludeContext` clones `cwd` and `interpolation`. Both
  borrow.

**Smaller**

- `fuzz/Cargo.toml` is its own workspace and has no `[lints.clippy]`.
- `parse_sudo_uid` allows `clippy::cast_possible_truncation`, which no build
  turns on. Delete the attribute.
- No public function returning a `Result` has an `# Errors` section
  (`git grep '# Errors' -- '*.rs'` finds none).
- `grft-core`'s crate doc says the commands will be built in it; they are in
  `grft-command`.
- Public, and used inside `grft-repo` only: `include::RepoContext` (no public
  function takes it), `safe::matches_entry`, `layout::common_dir_from_file`,
  `ceilings`, `longest_ceiling`, `uid_owns` and `parse_sudo_uid`.

## Slices, in build order

Moves first, then cuts, renames and idiom. A file with one long function has its
cut in the same slice as its move. One move, one cut or one rename per commit; a
slice is one coder and one review. Where a slice has two parts, each is a commit
of its own. A move re-exports the old path and changes nothing else. A test
moves with its item only when it uses nothing else of the parent's test module.

### Moves, with their files' cuts

A move is proven by the line comparison and the test list (see Checks). A cut
comes after its file's moves and is proven by putting the pieces back and
comparing with the old function, plus the unit tests and the oracle.

1. `discover.rs`: `options.rs` (about 240 lines: `Options`, `BadBoolean`,
   `vars`, `env_bool`), `error.rs` (230: `Warning`, `DiscoverError`, `report`,
   `report_line`), `repository.rs` (190: `Repository`, `ShallowError`),
   `work_tree.rs` (100: `Tree`, `Choice`, `choose_work_tree`, `enter_setting`,
   `where_git_runs`), `head.rs` (60: `head_branch`; the refs crate takes it
   later). Must keep every `grft_repo::` path. About 353 lines stay. Then cut
   `set_up` into three steps; warnings must keep their order.
2. `settings.rs`: `ConfigFile` and `CONFIG_READ_MAX` to `config.rs` (70), then
   `settings/error.rs` (140) and `settings/check.rs` (450: `Kind`, the key
   tables, `check`, `fsync_warnings`, `size`). Must keep
   `grft_repo::settings::{check_config, CONFIG_READ_MAX, SettingError}`, which
   the fuzz crate and users name. Then cut `check`. Updates the docs that name
   what moved (`settings::CONFIG_READ_MAX` in [the overview](../overview.md)).
3. `path.rs`: `path/realpath.rs` (220) and `os_error.rs` (40). Must keep
   `path::{realpath, Missing, RealpathError, MAX_SYMLINKS, os_error_message}`.
   `os_error_message` has a `cfg(windows)` block only CI compiles. Then cut
   `realpath`'s link step.
4. `include.rs`: `include/condition.rs` (170: `condition`, `path_pattern`,
   `home_prefix` in an `impl Walk`, `Kind`, `Prepared`, the pattern helpers).
5. `safe.rs`: `interpolation.rs`. Must keep `safe::Interpolation`.
6. `grft-command/src/lib.rs`: `global_options.rs` (170) and `early_config.rs`.
   Must keep `global_option_names` and `command_names`, which the man page tests
   compare with. Then cut the global option loop out of `run`.
7. `grft-compat-oracle/src/lib.rs`: `corpus.rs` (200) and `programs.rs`. Must
   keep `CARGO_MANIFEST_DIR` paths and the public names the tests use.
8. `exec_path.rs`: `installed_git`, `run_git`, `GRFT_GIT`, the guard and the
   error move to `install.rs`, re-exported. Then, apart, `grft-core`'s crate doc
   says where the commands are.
9. The CI scripts. First `ci-changes.sh`: any `scripts/*` change selects every
   group. Today a new script would select `rust` alone, so a pull request
   touching only the ownership script would skip the step that runs it. Proven
   by piping the path into the script. Then the two ownership blocks and the
   t-suite summary become `scripts/ci-ownership.sh`, `scripts/ci-ownership.ps1`
   and `scripts/ci-t-suite-summary.sh`. A step's `shell: bash` adds
   `-eo pipefail`, so the shell scripts set it themselves; the ownership script
   keeps `-x` (`set -euxo pipefail`). Proven by CI printing the same comparisons
   and counts as the run before, and by a planted mismatch that fails each
   script once.
10. Only if the owner says so (see the end). `ci.yml`'s release jobs (`build`,
    `smoke-cross`, `github-release`, `publish-crates`, `alpine`, `aur-bin`,
    `brew-tap`, `scoop-bucket`, `rehearse-release`, about 500 lines) move to
    `.github/workflows/release.yml`, called with `workflow_call`. `preflight`,
    `package`, `tag-release-status` and `ci-result` stay. Not a pure move.
    - The calling job needs `preflight`, `linux`, `windows`, `macos`,
      `fuzz-replay`, `miri` and `package`, and keeps `build`'s condition (not on
      pull requests). It grants `contents: write` and passes `secrets: inherit`.
      `rehearse-release` then waits for all of them.
    - `release.yml` has its own strict verdict for tags: `ci-verdict` over every
      release job but `rehearse-release`, with no `allow-skipped`. That job
      needs `if: always() && startsWith(github.ref, 'refs/tags/v')`. Without it
      a skipped publish job no longer shows.
    - `tag-release-status` and `ci-result` list the calling job in place of the
      jobs that moved. `tag-release-status` keeps no `allow-skipped`.
    - `release.yml` gets no copy of the `concurrency` block: there
      `github.workflow` is the caller's name.
    - `release.yml` sets `RUSTFLAGS`, `CARGO_TERM_COLOR` and
      `FORCE_JAVASCRIPT_ACTIONS_TO_NODE24` itself.
    - The "They live in this file" comment is rewritten.

### Other cuts

11. `Format::extension`, `Parser::header`, `inventory::build`, one commit each.

### Visibility

12. The public items used inside `grft-repo` only become crate-private, before
    any public rename. `Breaking`. `uid_owns` is called only from `mod unix` in
    `user.rs`, and `parse_sudo_uid` only from `uid_owns`, so on Windows both
    would be dead code and fail the build: put `#[cfg(any(unix, test))]` on
    both. Windows CI is the proof.

### Renames

13. The oracle's variables become `GRFT_TEST_GIT` and `GRFT_TEST_REQUIRE_GIT`,
    and the same slice refuses the old names: `GIT_BIN` or `ORACLE_REQUIRE_GIT`
    set without its new name fails, naming the new one. Each rename and its
    refusal land in the same commit. All three readers refuse what they used to
    read:
    - `git_program()`, and so `inventory`;
    - `tests/oracle.rs`, in `git()` and before
      `the_required_git_is_the_targeted_release` returns early;
    - `the_installed_git_answers` in `grft-core/src/install.rs`, which reads the
      variable and returns early by itself.

    Also `ci.yml`, `AGENTS.md`, the oracle's README,
    [the test harness item](../backlog/test-harness-gaps.md) (it names
    `GIT_BIN`) and a new backlog item to remove the refusal after the next
    release. Proven by each old name alone failing, at every reader of it, and
    by the oracle log on all three OSes saying 0 skipped, with the same pass
    count as before.

14. The CI and fuzz workflow variables. Proven by the job logs; search for each
    old name afterwards.
15. The `_BYTES` and `_CHARS` constants and `ExecPathError`, with the fuzz
    crate. Updates the docs that name them (`settings::CONFIG_READ_MAX` in
    [the overview](../overview.md), `READ_LIMIT` in
    [the unprobed behaviour](../backlog/unprobed-git-behaviour.md)). `Breaking`.
16. The private names and the test names. Test count must not change.

### Idiom

Behaviour does not change in any of these: unit tests and the oracle are the
proof, plus what is said here.

17. `grft-config`: a small public module with one `isspace` and one `strtoul`;
    export `parse_bool` and delete `config_bool`. Delete the unused `allow` on
    `parse_sudo_uid` here.
18. `grft-repo` and `grft-core`: the other duplicates and the variable literals.
19. `Options`' booleans, the `CommonDir` return, `include::read`'s struct. The
    public changes are `Breaking`.
20. The message level, the settings enum and the outcome type. The fuzz targets
    change with them. `Breaking`.
21. Error sources, then `grft-command`'s error type. A test that `source()` is
    there, seen to fail first. New variant fields are `Breaking`.
22. In `user/windows.rs`: cut `owns` and `tokens`, then `Sid` and `sid_bytes`.
    Compiled by CI only; the Windows ownership step is the proof.
23. The clones.
24. Fuzz lints and `# Errors` sections. `cargo doc` with `-D warnings`.

## What breaks silently here

- **The CI selector** (`scripts/ci-changes.sh`) knows one script by name; see
  slice 9.
- **A called workflow does not inherit the caller's `env`.** Without its own
  `RUSTFLAGS`, release builds stop failing on warnings (slice 10). Publish jobs
  are proven only by the next tag.
- **The verdict jobs** (`ci-result`, `tag-release-status`) list jobs by name. A
  called workflow is one job to them, so a job skipped inside it does not show
  without a verdict of its own.
- **YAML anchors** (`&smoke`, `&ownership` and the rest) work within one file.
- **Intra-doc links on private items** are not checked by the gate's
  `cargo doc`. Run it with `--document-private-items` before and after a move.
- **The fuzz crate** is outside the workspace and imports public paths. Every
  slice that touches `grft-config`, `grft-hash` or `grft-repo` runs its gate.
- **Docs that name files:** the backlog names `exec_path.rs`, `install.rs`,
  `value.rs`, `settings.rs` and `user/windows.rs`; `AGENTS.md` speaks of "the
  smoke and ownership steps in `ci.yml`"; `CONTRIBUTING.md` draws the repository
  layout. The templates under `pkg/` say `ci.yml` republishes, which slice 10
  makes wrong.
- **Test filters:** no CI step or `.config/nextest.toml` selects a test by name.
  `include_bytes!` is used once (`hasher.rs`), and no slice moves it.

## Checks

Per slice, the gate in `AGENTS.md`: fmt, clippy, nextest, doc, the fuzz crate's
three commands and the oracle. After a `grft-repo` slice, also
`cargo +nightly miri test -p grft-repo`.

A move also needs: old and new lines compared, showing only `mod`, `use`, module
docs, `impl` headers, visibility and formatter wraps; and the test names listed
before and after (236 `#[test]` attributes today).

Only CI can prove: the `cfg(windows)` and macOS code, the ownership scripts, the
workflow YAML itself, and, at a tag, the publish jobs.

## Order against other work

- **Open branches:** only three Dependabot pull requests. All touch `ci.yml`,
  two also `fuzz.yml`. Land them before slices 9, 10 and 14.
- **The [read path](read-path.md) goes on after the moves in its way.** Its
  slice 6 (`cat-file`) adds to `grft-command`'s dispatch: plan slice 6 first.
  Its slice 8 (refs) takes `head.rs`: plan slice 1 first. Its slice 9 grows
  `rev_parse` and its slice 11 grows config: plan slices 2 and 17 first.
- **[Reviews owed on read path slices 1 to 3](../backlog/read-path-reviews-owed.md)**
  cover `exec_path.rs`, `grft-hash` and `grft-config`. Do them before plan
  slices 8 and 17.
- **Behaviour fixes in the backlog** stay apart.
  [The config name cut at a NUL](../backlog/config-name-cut-at-nul.md) is in
  `Reader::finish`: after slice 2.
  [The stale "not implemented" message](../backlog/stale-wording.md): after
  slice 6. [Byte-exact error messages](../backlog/config-error-bytes.md) change
  the error types: after slice 21.
- The [write path](write-path.md) and the [later phases](later-phases.md) start
  later.

## Left alone

- **The oracle's `ObjectFormat`** repeats `grft_hash`'s. The oracle judges grft,
  so it does not borrow grft's names.
- **Paths as `Vec<u8>`**, not `Path`: the project rule keeps git's bytes.
- **The two `expect`s** in the oracle write into a `String` and cannot fail. The
  `panic!`s in `fuzz/src/lib.rs` are the targets' assertions.
- **The `Format` booleans** are separate extensions, not one state.
- **`is_fsync_blank` and `is_item_space`** are git's own sets, not C's.
- **`Cargo.toml` `exclude`:** the root is a virtual workspace and each crate
  packages its own directory, so `AGENTS.md` is in no package.
- **`ConfigFile::{get_bool,get_int,get_int64}`** are lookups by key, like
  `HashMap::get`, not getters.
- **The oracle's `String` errors.** It is a test harness that is not published.

## Decision for the owner

**Split the release jobs out of `ci.yml`** (slice 10)? Moving the scripts alone
leaves about 1,100 lines and two responsibilities. Options: a called
`release.yml`, whose publish jobs are unproven until the next tag, or one file,
left with the reason written down. Recommended: split, right after a release, so
`rehearse-release` runs on `main` many times before the next tag.
