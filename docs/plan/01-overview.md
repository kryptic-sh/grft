# 01 — Overview

## Goals

- **A library with git's whole feature set.** Repositories, objects, packs,
  refs, the index, merges, the network protocols, config, hooks, everything a
  `git` command can do, usable directly from Rust.
- **A CLI that is only an interface.** `grft` parses git's command line and
  calls the library; no git behaviour lives in the CLI crate.
- **100% git CLI compatibility.** Same commands, options, output, exit codes and
  on-disk formats, so scripts, editors and tools that run `git` work unchanged.
  The binary is `grft`; started under the name `git` (a symlink or a copy), it
  must be a drop-in replacement.

## Why

grft replaces gitoxide (and libgit2) in the kryptic-sh projects, which need git
features those libraries lack. The library is the product, and the grft CLI is
its first user: everything the CLI does goes through the library, which is also
how the library's compatibility with git is proven.

## Consumers

The library has three, and the phases put what they need first:

- **The grft CLI** (`apps/grft`): all of git, through the library alone. It
  holds no git logic, so every command it gains is library API that krypt and
  hjkl can call too.

- **krypt** (`krypt-core`, on `gix` 0.84): open and init; clone and fetch over
  HTTPS (rustls) and `file://`; fast-forward pull; checkout of the main work
  tree; dirty-status checks; merge-base; reading trees and building them.
  **Stash** is the feature it lost: it came from a `gix` fork whose upstream PR
  was declined, and returns once a library ships it. Its `file://` clones also
  fail where `git-upload-pack` is not on `PATH`, because gix spawns it; grft
  serves local transports in-process.
- **hjkl** (`hjkl-app`, on `git2`/libgit2): repository discovery, status with
  index and work-tree flags, tree-to-tree and index-to-work-tree diffs, blame,
  stash apply, branches and remotes, checkout.

A feature krypt or hjkl needs is not done until that project can drop its old
dependency for it.

## Compatibility target

**git 2.56.1**, the latest release when the project started. The comparison
corpus ([the oracle](../../crates/grft-compat-oracle/README.md)) and git's own
test suite are run against that exact version in CI (built from its release
tarball, and Git for Windows' build of it on Windows), so a difference is grft's
and not a difference between gits. Moving to a newer git is its own change: bump
the pinned version, re-run the corpus, and fix or record what moved.

## Decisions

Confirmed by the owner on 2026-11-28; the phases are written against them. The
library's consumers are the grft CLI, krypt and hjkl.

- **Compatibility is proven two ways.** A differential oracle over a corpus of
  cases runs every case in grft and in real git and compares the results
  ([the oracle](../../crates/grft-compat-oracle/README.md)); it gives feedback
  from the first command. git's own `t/` suite, run with grft installed as
  `git`, is the end measure, useful once enough of the write path exists to set
  up its fixtures.
- **SHA-1 and SHA-256 from the design up.** The object ID type carries its hash
  algorithm, and every format reader takes it from the repository, so SHA-256
  repositories work without a second code path. SHA-1 is implemented and tested
  first; SHA-256 follows in the same phase as each format.
- **Built in-house.** No gitoxide crates: grft exists to replace gitoxide, so it
  cannot have gitoxide at its core. General-purpose crates (zlib, SHA-1/SHA-256,
  a TOML parser for the corpus) are fine, each one a decision recorded when it
  is added. gitoxide is read as prior art.
- **The version line is git's, with grft's after it:**
  `git version 2.56.1 (grft <version>)`. Tools that read git's version number
  get the release grft matches, and the binary still says what it is. It is the
  one output that differs from git by design; the oracle compares the rest of
  `--version` with git, and `apps/grft`'s tests pin the line.
- **`--exec-path` reports real git's exec path at first** (the git named by
  `GRFT_GIT`, an absolute path; nothing is looked up on `PATH`), so git's `t/`
  suite can run its scripts against grft while grft lacks the helpers they use
  (`git-sh-setup`, the merge strategies, `git-upload-pack`). grft takes over
  with an exec dir of its own as it implements them; until then it leans on an
  installed git for those helpers.
- **Compression and hashing crates:** `flate2` on its pure-Rust `zlib-rs`
  backend, `sha1-checked` (SHA-1 with collision detection, as git uses) and
  `sha2`. No C toolchain is needed on any platform.
- **The oracle runs on Linux, macOS and Windows**, each against git 2.56.1.
- **OS access goes through `libc` (Unix) and `windows-sys` (Windows)** where std
  has no API: the current user for git's ownership check (`safe.directory`) and
  an exact execute-permission check.
- **Errors are `thiserror` enums per crate**, as tmxr, krypt and hjkl do, until
  an org-wide error crate is decided (see `docs/backlog.md`).
- **git's source is a reference, never a source of code.** A checkout at
  `ref/git` (gitignored) is read for behaviour and formats; git is GPL-2.0 and
  grft is MIT, so nothing is translated or copied from it (`AGENTS.md`).
- **Read path first.** Every command stands on reading a repository, so the
  first command slice is read-only ([04](04-read-path.md)).

## Layout

A Cargo workspace laid out like tmxr's:

- `crates/grft-*`: the library, starting as `grft-core` and split into more
  crates along the seams that appear ([02](02-architecture.md)).
- `crates/grft-compat-oracle`: the differential test harness and its corpus
  (`publish = false`).
- `apps/grft`: the `grft` binary, depending only on the library crates.

## Prior art

- **gitoxide** (`gix`): the established pure-Rust git library and CLI, years of
  work and still not feature-complete. It shows the size of the job and is a
  source of tested answers to hard parts.
- **git's own test suite** (`t/` in git.git): the natural conformance oracle for
  the compatibility goal. `GIT_TEST_INSTALLED` points it at an installed git
  instead of the one it built.
- **git's documentation** (`Documentation/` in git.git, notably `gitformat-*`,
  `gitprotocol-*` and the command pages): the specification for every format and
  command, read alongside git's source where it is silent.
- **tmxr-compat-oracle and hjkl-compat-oracle**: the kryptic-sh pattern for a
  differential oracle with a TOML corpus and a known-divergences file, which
  [`grft-compat-oracle`](../../crates/grft-compat-oracle/README.md) follows.
