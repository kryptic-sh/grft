# 03 — Compatibility oracle and corpus

`crates/grft-compat-oracle` runs every case in a corpus twice, once with grft
and once with real git, and compares the results. It follows
`tmxr-compat-oracle`: TOML cases, one test per corpus file, a known-divergences
file, and CI running it against a git built from the pinned release
([01](01-overview.md)). It comes before the first command, so every command is
compared from the day it lands.

## A case

A case builds a fixture with real git (`setup`: git command lines and files to
write), runs its commands in each object format, and may pin the exit status,
stdout or stderr its last command must give. The format is documented in
`crates/grft-compat-oracle/README.md`.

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

`GIT_BIN` names the git to compare against and `GRFT_BIN` the grft under test;
`ORACLE_REQUIRE_GIT` makes a missing git fail. CI runs the oracle on Linux,
macOS and Windows: the first two build git 2.56.1 from its release tarball,
Windows takes Git for Windows' 2.56.1 build (MinGit), each checked against its
published SHA-256. A self-check runs every case with git on both sides and must
pass, so a difference the oracle reports is grft's.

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

## Progress

- **Done:** the oracle crate, its corpus format, the git-against-itself
  self-check, the CI job, and the command inventory (in the job's summary).
  Every case diverges for now, since grft implements no command; they sit in
  `known_divergences.toml`.
- **Left:** the `t/` suite runner. git's `test-lib.sh` stops every script before
  its first test unless `git version` and `git --exec-path` succeed, so the
  runner waits for grft to answer both (the first step of
  [04](04-read-path.md)).

## Done when

The oracle runs in CI against git 2.56.1 on all three platforms, with a corpus
covering `grft --version` and the error git prints for an unknown command, and
the `t/` runner reports its numbers.
