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

## Tests

- **Every command change adds corpus cases** to `crates/grft-compat-oracle`,
  covering options and error paths, not only the happy path. A case that starts
  matching moves out of `known_divergences.toml`.
- A difference from git that is found or reported becomes a corpus case first.
- A fix comes with a test that fails without it; say that you saw it fail.
- Library code has unit tests for what the oracle cannot reach (a malformed
  pack, an API edge), checked against values git produces, not values the code
  under test produced.

## This project

- **git's names win** over the naming rules below: CLI flags, config keys,
  `GIT_*` variables, messages and file formats are spelled as git spells them. A
  flag git lacks (`--completions`, `--man`, `--man-dir`) is taken only as the
  whole command line.
- grft's own variables start `GRFT_`. The oracle's `GIT_BIN` and
  `ORACLE_REQUIRE_GIT` do not, and keep their names until changed anyway.
- Layout: `apps/grft` (the binary); `crates/grft-command` (git's commands),
  `grft-core` (the facade), `grft-config`, `grft-hash`, `grft-repo` and
  `grft-compat-oracle`; `fuzz/`. See "Repo layout" in `CONTRIBUTING.md`.
- CI also runs these, with `RUSTFLAGS='-D warnings'`, and the smoke and
  ownership steps in `ci.yml`:
  - `cargo build --workspace --locked --all-features`
  - `cargo test --doc --workspace --all-features --locked`
  - `cargo machete`, `cargo deny --all-features check` and `cargo audit`
  - `cargo +nightly miri test -p grft-repo`; a test there that needs the real
    filesystem or a foreign call is ignored under Miri and says why
  - `cargo package --workspace --exclude grft-compat-oracle --locked`
- Before the oracle, `cargo build --locked -p grft`: it runs the debug binary in
  `target/`, which testing the oracle alone does not rebuild. Cases:
  `crates/grft-compat-oracle/README.md`.
- `grft-core`'s `the_installed_git_answers` passes without asking any git unless
  `GIT_BIN` is set. CI never sets it for that test.
- New library code takes variables and the working directory from the caller's
  `Environment`; only `Environment::from_process` reads them from `std::env`.
  The oracle is exempt.
- `fuzz/seeds`, `fuzz/regressions` and `crates/*/testdata` are bytes kept as
  written (`.gitattributes`): no editor or formatter may normalise them.
- A version bump also changes the `grft-*` pins in the root `Cargo.toml` and
  `fuzz/Cargo.toml`, and both `Cargo.lock` files.
- A newer push to `main` cancels the older commit's CI run: push nothing between
  a release's bump commit and its tag.
- A push to `main` also starts `fuzz.yml`. `ci.yml`'s `t-suite` job does not
  fail on failing tests: read the counts in its summary.
- Commit scopes are the crate without `grft-` (`core`, `config`), or the git
  command for CLI work (`cat-file`), or the area (`oracle`, `cli`, `fuzz`,
  `backlog`).
- A changelog entry names the API, command or option that changed.

<!-- org-rules:start -->
<!-- This block comes from kryptic-sh/template: edit it there, not here. -->

## Organisation rules

These rules are for everyone who changes a kryptic-sh repository, people and
agents alike. Text outside the two `org-rules` markers adds to them; where it
says otherwise, it wins for that repository. Where a rule names a Rust
construct, other languages use their equivalent.

### File size

- Keep one responsibility per file. Size is the signal to look for a second one;
  the seam, not the line count, decides the split.
- Count production and test lines apart: inline tests can double a file.
- Production code: comfortable under about 500 lines, fine up to about 1,000
  with one responsibility. From there, look for a second one; past about 1,500,
  split it. At any size, split once you can name a second responsibility.
- Tests: split a test file past about 3,000 lines by feature area into a
  directory of modules, with the shared harness in its own module.
- A split-out test file defaults to `<module>/tests.rs`
  (`#[cfg(test)] mod tests;`). A repository already using `<module>_tests.rs`
  keeps that. One style per repository.
- Split a long function at its steps, whatever the size of its file.
- Exempt: lookup tables, an enum that must stay whole, purely declarative lists.
- Put new code in the module it belongs to. A change that would push production
  code past about 1,500 lines or a test file past about 3,000, or give a file a
  second responsibility, puts the new code in its own module; the reviewer sends
  it back like any other nit.

### Finding a seam

- Read the whole file and list its responsibilities first.
- Good seams: one format, protocol, backend, OS, screen or command; a type with
  its `impl`; a piece of state with its methods; the phases of a function.
- Name a module for what it owns, in one or two words, and give it a short `//!`
  doc. A name like "part 2", "misc" or "utils", or a doc that needs "and also",
  means it is not a seam.
- Keep a big struct in the parent module and give each child module its own
  `impl` block for it.
- Cut at a step with few inputs and one result. Keep together only code that has
  no such cut.

### Splitting is a move

- One move or one cut per commit. A move changes no behaviour, renames nothing,
  reorders nothing and fixes no wording beyond the references it makes wrong.
- Move by script or by line range; never retype code.
- Re-export from the old path, and widen visibility no further than the crate:
  `pub(super)`, `pub(crate)`, or `pub` in a private module, as
  `redundant_pub_crate` asks.
- A refactor that a move needs lands before it, on its own. A long function
  moves whole and is cut afterwards, in a commit of its own.
- A refactor already planned in `docs/plan/` goes before new work in its area,
  so nothing is tested twice.
- Plan a split of several files in `docs/plan/` first, with one source file per
  slice. A single split needs no plan file.
- Agree with whoever has open work in the file: they land it, or park it, or the
  split is a script that can be rerun after them, driven by item names and
  stopping at any item it does not know.

Prove that it is only a move:

- Compare old and new lines. Only these may differ: `mod` and `use` lines,
  module docs, `impl` headers and the attributes copied to a split `impl`,
  visibility, braces, formatter wraps, and the references that the move makes
  wrong (listed below).
- List the tests before and after: the same function names, duplicates counted,
  since a forgotten `mod x;` drops tests and the run stays green. Leave module
  paths out, as a move can change them, and update every exact-name filter.
- The reviewer repeats the line comparison with a script, shown first to catch a
  planted change.

A cut is not a move and has its own proof: the reviewer puts the pieces back in
place and compares them with the old function.

Check what a move breaks silently:

- `include_str!` and `#[path]`, which resolve relative to the file;
- `module_path!`, `file!`, log targets and profiler sites, which follow the
  code;
- `cfg` attributes and comments left on the wrong item;
- tests and CI filters that read source or test names by path;
- docs that name the old file, and comments that say "above" or "below".

Lint each step on every OS the moved code is gated for, where the machine can;
where it cannot, say it is unchecked and let CI decide before it lands. Run the
full build, lint and tests on the final tree before any of it reaches the
default branch, with splits that are in flight together combined on one branch
first. Tests that need special hardware may follow the landing when the owner
says so.

### Rust

Rust code is always idiomatic.

- Write code that rustfmt and clippy leave alone, and follow the Rust API
  Guidelines. Use the newest stable edition the MSRV allows.
- The shared clippy lints go in `[workspace.lints.clippy]`, with
  `lints.workspace = true` in each member (`[lints.clippy]` for a single crate),
  beside any the repository adds: `deny` for `or_fun_call` and
  `unused_peekable`; `warn` for `assigning_clones`, `format_push_string`,
  `manual_let_else`, `map_unwrap_or`, `use_self` and `redundant_pub_crate`. An
  existing repository turns them on in a refactor of its own that fixes what
  they find.
- Silence a lint only on the smallest item, with
  `#[expect(lint, reason = "…")]`. Use `#[allow]`, with a reason, only where the
  lint fires in some builds and not others (a platform, a feature, tests).
- A library meant for other projects returns a typed error that implements
  `Error` and keeps its `source`, with the derive the project already uses. A
  binary, and a crate that exists only for its own app, may use `anyhow`.
- Propagate with `?`, adding context. Discard a `Result` only where it cannot
  fail (`write!` into a `String`) or nothing can act on the failure (cleanup in
  `Drop`, a send to a receiver that is gone), and say why where it isn't
  obvious.
- No `unwrap`, `expect`, `panic!` or panicking index on anything that comes from
  input, files, the network or the OS. `expect("why this cannot fail")` is for
  invariants. Tests and build scripts may unwrap.
- Types carry the rules: an enum instead of several `bool`s or a magic value, a
  newtype for an ID or a unit, `Option` instead of a sentinel. Leave `_` out of
  a match on your own enum where a new variant needs a decision.
- Borrow in parameters (`&str`, `&[T]`, `&Path`) unless the function keeps the
  value, and don't clone to quiet the borrow checker.
- Paths, and environment values that hold one, are `Path` and `OsStr`, not
  `String`.
- Implement standard traits instead of home-made methods (`From`, `TryFrom`,
  `FromStr`, `Display`, `Default`, `Iterator`). Conversions are `as_`, `to_` or
  `into_`, and getters have no `get_`.
- Clean up in `Drop`, which neither fails nor panics; a close that can fail is
  also a method.
- Use `let … else`, `matches!` and iterator chains where they read more simply,
  and a plain loop where they don't.
- Where `std` is available, use `LazyLock` and `OnceLock` rather than a crate.
  No `static mut`.
- `unsafe` goes in the smallest block, with a `// SAFETY:` comment, behind a
  safe function that enforces its conditions. Where none can, an `unsafe fn`
  documents them under `# Safety`.
- Hold no blocking lock across `.await`, and make no blocking call in async
  code.
- Items in a library's public API have `///` docs, with `# Errors`, `# Panics`
  and `# Safety` where they apply.
- One module file style per repository: `x.rs` or `x/mod.rs`, except shared
  helpers under `tests/`, which need `mod.rs`.
- Existing code that breaks these rules is fixed where a change touches it, and
  otherwise by a refactor plan, never mixed into a move.

### Naming

Name new things the way the code and config around them already are. A name
fixed from outside, by another tool, a format or a protocol, keeps its spelling
(`HOME`, `CARGO_*`, the flags of a tool being matched). Where the surrounding
names and these rules differ, these rules win, unless the repository's own
section says otherwise. These rules, and the shader names below, bind existing
names too: before 1.0, one that breaks them is renamed, by a refactor plan or
when its area is worked on. From 1.0 on, an existing public name changes only in
a breaking release.

- Rust: `snake_case` functions and modules, `CamelCase` types,
  `SCREAMING_SNAKE_CASE` constants.
- A test is a sentence stating the property, so a failure reads as the broken
  claim (`a_short_table_is_refused`), never `test_…`. A runner that needs the
  prefix (Python's `unittest`) gets it, and vendored or forked code keeps its
  upstream names.
- A bare number that holds a duration or size names its unit (`_secs`,
  `_bytes`); a typed value such as `Duration` needs none.
- Constants: `DEFAULT_<KEY>` for a key's default, `*_MAX_BYTES`,
  `*_RETRY_DELAY`, `*_CAPACITY`. No bare `CAP` or `LIMIT` for something with a
  unit.
- Config keys: flat `snake_case`, grouped by a family prefix (`retention_*`),
  with a table for a structured or repeatable value. A repository with dotted
  keys keeps them. A ceiling is `max_*`, but a family prefix wins
  (`retention_keep_recent` is a count without it). A boolean states the
  positive; the negation lives in the CLI (`--no-…`).
- Environment variables: every variable the project defines carries its prefix,
  without exception, test knobs, probes and scripts included.
- CLI flags: a flag for a config key is that key in kebab-case. A repeatable
  flag is singular, even where its key is plural.
- Docs: `docs/<kebab-topic>.md`. A plan is `docs/plan/NN-kebab-name.md`,
  numbered in build order.
- A branch handed between machines is `<machine>/<slice>`.
- A rename gets its own commit and, where users can see it, a `Breaking` entry
  with the old and the new name. Before 1.0 it keeps no alias.

### Shaders

For repositories that have them.

- Name a shader for its operation or purpose first, then its variant suffixes,
  with one spelling for each variant across a family.
- An experimental variant puts `exp_` in front of that name and is off by
  default.
- Name an include for its topic.
- Where the language has no namespaces, a helper function carries its domain as
  a prefix (`rope_sincos`).
- Variants share one body, built with defines or the language's own mechanism,
  not copied files. Where the build needs each artifact to be one self-contained
  source, a copy is allowed only with a test that fails when it drifts from its
  original.
- A change aimed at one variant shows that the others compile to the same
  output, or pass their own checks.
- The line limits under "File size" do not apply to a shader body. Split one
  only when one build can no longer be followed through its conditionals.

### Docs

- `docs/backlog.md` holds open work, open decisions, and what was settled or
  declined with the reason. Delete an entry when it ships, name symbols rather
  than line numbers, and state the evidence.
- Plans live in `docs/plan/`, listed in `docs/plan/00-index.md`. Delete a plan
  when it ships: leftovers go to the backlog, what it established to the doc
  that owns the topic, and its index line is marked done.
- Update every doc that describes what a change touched, in the same commit.
- A move changes no wording beyond the references it makes wrong, and lands
  apart from content edits.
- Never cite a file that is not in the repository, such as a log, script or
  capture on one machine: put what it showed in the doc. A path the software
  itself uses and a public upstream source are fine.
- Run markdown through prettier.

### Changes

- One person or agent writes a change and another reviews it, until there are no
  blockers and no nits. One independent review is the minimum; a repository may
  ask for two.
- History stays linear: land by rebase, squash or fast-forward, with no merge
  commits, and delete the branch once it is in. A fork may merge its upstream.
- A fix comes with a test that has been seen to fail without it.
- Fix every site with the same defect: search for the pattern before committing.
- Comments say why. Measurements and history go in commit messages and the
  changelog.
- Conventional Commits: `type(scope): subject`, aiming for 50 characters and
  never over 72, then a blank line and a body wrapped at 72 columns saying what
  changed and why.
- In a repository that keeps a changelog, a change users would notice adds its
  `CHANGELOG.md` entry under `[Unreleased]` in the same change, naming what
  changed. A changed public API goes under `Breaking`.
- A new dependency is the owner's decision. Check first what the project already
  provides.

<!-- org-rules:end -->
