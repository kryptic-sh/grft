# 03 — Compatibility oracle and corpus

`crates/grft-compat-oracle` runs every case in a corpus twice, once with grft
and once with real git, and compares the results. It follows
`tmxr-compat-oracle`: TOML cases, one test per corpus file, a known-divergences
file, and CI running it against a git built from the pinned release
([01](01-overview.md)). It comes before the first command, so every command is
compared from the day it lands.

## A case

```toml
[[cases]]
name = "cat_file_pretty_prints_a_commit"
formats = ["sha1", "sha256"]       # run once per object format (default: both)
# Built by real git, then copied once for each side, so both start from the
# same bytes on disk.
setup = [
  "init -q",
  "commit -q --allow-empty -m first",
]
run = ["cat-file", "-p", "HEAD"]   # the command under test, argv after `git`
stdin = ""                         # optional
checks = ["stdout", "stderr", "status", "repo"]  # default: all four
# Optional pinned values, checked on both sides:
expect_status = 0
```

A case may run several commands (`run = [[...], [...]]`) when the state between
them matters, comparing after each one.

## What is compared

- **stdout and stderr**, byte for byte.
- **The exit status.**
- **The repository afterwards**, by its logical content rather than its bytes,
  since zlib output and pack delta choices legitimately differ:
  - refs, symrefs and reflogs (`for-each-ref`, the reflog of each ref),
  - the set of reachable and unreachable objects with their types and contents,
  - the index entries and extensions, and the work tree's files and modes,
  - the config files,
  - and real git's `fsck --strict` passing on the repository grft left behind,
    so whatever grft writes is valid to git.

Each of these is read with real git on both sides, so the comparison does not
trust grft to describe its own output.

## A deterministic environment

Both sides run with the same environment and nothing from the machine: `HOME`
and `XDG_CONFIG_HOME` in the case's temporary directory,
`GIT_CONFIG_NOSYSTEM=1`, fixed `GIT_AUTHOR_*` and `GIT_COMMITTER_*` names,
emails and dates (so object IDs match), `TZ=UTC`, `LC_ALL=C`, `GIT_PAGER=cat`,
`GIT_TERMINAL_PROMPT=0`, and no terminal unless a case asks for one. A case can
set its own variables on top.

## Running

`GIT_BIN` names the git to compare against and `GRFT_BIN` the grft under test
(default: the workspace's debug build). Without `GIT_BIN` the oracle checks grft
against the cases' pinned values only and skips the rest. With
`ORACLE_REQUIRE_GIT` set, as CI sets it, a missing git fails instead of
skipping. CI builds git 2.56.1 from its tag and checks `git --version` before
running.

## Known divergences

`corpus/known_divergences.toml` holds cases grft does not match yet. They run
and are reported but never fail; a case moves to its corpus file once it
matches. A divergence kept on purpose is not expected to exist: the goal is 100%
compatibility.

## Where cases come from

- Written with each command, covering its options and its error paths, not only
  the happy path.
- Fixture repositories built by `setup` steps, in both object formats, including
  hostile ones (truncated objects, bad packs, a ref pointing at nothing) to
  check error messages match.
- The examples in git's command documentation.
- Bugs: every reported difference becomes a case first.

## Also in this phase

- **Command inventory.** A list of every git command and option from git
  2.56.1's documentation, with grft's state for each, generated from the corpus
  and the source, so how far the CLI has come is a number, not a guess.
- **git's `t/` suite runner.** A CI job that builds git's test suite at the
  pinned tag and runs it with `GIT_TEST_INSTALLED` pointing at grft installed as
  `git`, reporting pass counts per test script. Expected to be almost all red
  until [05](05-write-path.md); it is set up here so the number moves from the
  first commit that helps.

## Done when

The oracle runs in CI against git 2.56.1 on Linux, with a corpus covering
`grft --version` and the error git prints for an unknown command, and the `t/`
runner reports its numbers.
