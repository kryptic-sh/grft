# Repository instructions

grft is a git implementation in Rust: a library with git's whole feature set,
and a CLI that is only an interface over it and must match git byte for byte.
The plan is in `docs/plan/`, open work in `docs/backlog.md`.

## Branch and delivery

- Keep all work on `main`.
- Pull the latest changes before each slice of work, preserving local changes.
- Commit and push each completed slice to `main`.
- Run what CI runs before pushing:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
  - `cargo nextest run --workspace --all-features --locked`
  - `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`
  - the fuzz crate, its own workspace that `--all` and `--workspace` do not
    reach: `cargo fmt --manifest-path fuzz/Cargo.toml --all -- --check`,
    `cargo clippy --manifest-path fuzz/Cargo.toml --all-targets --locked -- -D warnings`,
    `cargo test --manifest-path fuzz/Cargo.toml --locked`
  - the oracle against git 2.56.1:
    `GIT_BIN=<absolute path to git 2.56.1> ORACLE_REQUIRE_GIT=1 cargo test -p grft-compat-oracle`.
    Check `$GIT_BIN --version` first; if the system git is another release,
    build one from `ref/git` (`make -C ref/git prefix=<dir> install`).
- Watch CI for the pushed commit, read each job, and resolve failures before
  calling the slice done. A push alone is not verification; macOS and Windows
  code is only compiled there.

## Full paths, never PATH

grft can be installed as `git`, so a bare `git` on `PATH` may be grft, and a
bare `grft` may be anything. Neither grft nor its tests ever find git or grft
through `PATH` or the working directory:

- grft reaches real git only through `GRFT_GIT`, an absolute path, and refuses a
  relative one.
- The oracle takes `GIT_BIN` and `GRFT_BIN` as absolute paths and refuses
  relative ones; CI passes absolute paths everywhere.
- In your own runs, call git and grft by absolute path, after checking which
  binary and which version it is.

## Deleting files

- **Delete by writing the path out:** `rm path/a path/b`, or
  `rm -rf path/to/dir` for a directory. Deleting a directory is fine; the path
  must be written literally in the command, never built from a variable, a glob
  or command output (`rm -rf "$DIR"`, `rm -rf "$DIR"/*`, `rm -rf $(...)`,
  `find ... -delete`, `... | xargs rm`): an unset variable or a glob that
  matches more than you checked deletes the wrong thing.
- **One command never both chooses what to delete and deletes it.** List the
  targets first (`ls`, `find` without `-delete`), read the list, then delete
  them by name in a separate command.
- This covers cleaning up after yourself too: the trash directories git's `t/`
  scripts leave in `ref/git/t`, build output, temporary files.
- A delete or other destructive command that is denied is not retried or worked
  around with an equivalent: report it and what you needed it for.

## How work is run

- The main agent orchestrates. Every code change (a feature, a fix, a test, a CI
  workflow) goes through a coder agent, then a separate reviewer agent that
  reads the diff without being told what to conclude. The coder fixes everything
  the review found, **blockers and nits alike**, runs the gate, and the reviewer
  reads the whole change again, checking each earlier finding and what the fixes
  broke.
- **A change is done only when a review finds no blockers and no nits.** Until
  then it is not pushed and not reported as done. Each finding is confirmed on
  the tree before it goes back; one that does not hold goes back to the reviewer
  with the evidence. A finding about code the change did not write, alter or
  depend on goes to the backlog instead.
- A loop that stops converging (the same finding returning, or each round
  turning up as much as the last) goes to the user.
- While sub-agents work, the orchestrator plans what comes next: the next
  slice's brief, the plan under `docs/plan/`, findings in `docs/backlog.md`.
- When the plan's slices and the backlog's actionable items run out, have a
  reviewer read a part of the codebase no earlier pass covered and record what
  it finds in the backlog.

## What to work on

- **Compatibility with git 2.56.1 comes first.** Output, exit codes, error
  messages and everything written to disk match git exactly. The oracle
  (`crates/grft-compat-oracle`) is the judge, not a reading of git's docs or a
  memory of what git prints.
- **The library is the product.** Every piece of git behaviour, output
  formatting included, lives in a library crate; `apps/grft` only turns argv
  into library calls. Its consumers are the grft CLI, krypt and hjkl, and the
  phases put what they need first (`docs/plan/01-overview.md`).
- **Correctness over speed**, then speed on the paths that matter: object
  lookup, pack decoding, history walks, status.
- Large refactors are fine when they buy correctness or a cleaner seam; say what
  they buy and keep the move separate from the behaviour change.

## git's source: read it, never copy it

- A reference checkout of git lives at `ref/git` (gitignored):
  `git clone --depth 1 --branch v2.56.1 https://github.com/git/git.git ref/git`.
- **git is GPL-2.0 and grft is MIT.** Read git's `Documentation/` (notably
  `gitformat-*`, `gitprotocol-*`, the command pages) as the specification, and
  its source only to understand a behaviour. Never translate, transcribe or
  paste git's code, tests or comments into grft: write the implementation from
  the documented format and the observed behaviour. Matching git's behaviour is
  required; mirroring how git's code is organised (its function split, its
  branch order, its state variables) is not, and counts as translating. When a
  part keeps turning out that way, a spec of the behaviour is written first and
  the code is written from the spec by someone who has not read git's version of
  it. The same goes for libgit2 (GPL-2.0 with a linking exception). gitoxide is
  MIT/Apache-2.0, and is prior art to learn from; grft still uses none of its
  crates.

## Code

- **Bytes, not strings.** Paths, ref names and messages are bytes in git; keep
  them as bytes and convert only at the OS boundary.
- **Hash agnostic.** An object ID carries its algorithm; never assume 20 bytes.
- **Untrusted input.** Every format read from disk or the wire is parsed with
  bounds checked and sizes capped; malformed input is an error, never a panic, a
  hang or unbounded memory. A new parser of external input gets a fuzz target.
- **Errors** are typed enums per crate, derived with `thiserror`. Where git
  prints a message of its own for the failure, `Display` is that message, so the
  CLI prints it unchanged; where git reports it only at the command level (a bad
  object ID becomes "Not a valid object name ..."), the error says what is wrong
  and the caller maps it to git's message. Callers match on variants either way.
- **Crates split along seams** as code lands (`docs/plan/02-architecture.md`),
  never ahead of it; `grft-core` re-exports them.
- Fix every site with the same defect: grep for the pattern before committing.
- Comments say why. Measurements and history go in commits and the changelog.

## Tests

- **Every command change adds corpus cases** to `crates/grft-compat-oracle`,
  covering options and error paths, not only the happy path. A case that starts
  matching moves out of `known_divergences.toml`.
- A difference from git that is found or reported becomes a corpus case first.
- A fix comes with a test that fails without it; say that you saw it fail.
- Library code has unit tests for what the oracle cannot reach (a malformed
  pack, an API edge), checked against values git produces, not values the code
  under test produced.

## Changelog, docs and commits

- A `CHANGELOG.md` entry under `[Unreleased]` names the API, command or option
  that changed; a changed public API is a `Breaking` entry.
- Markdown goes through `prettier --write`.
- Conventional Commits: `type(scope): subject`, at most 72 characters, then a
  body wrapped at 72 columns saying what changed and why.
