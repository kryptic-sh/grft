# Overview

The goals and decisions say what grft is to be. What is built today is under
"Status" in [the README](../README.md); what comes next is in
[the plans](plan/README.md).

## Goals

- **A library with git's whole feature set.** Repositories, objects, packs,
  refs, the index, merges, the network protocols, config, hooks, everything a
  `git` command can do, usable directly from Rust.
- **A CLI that is only an interface.** `grft` hands git's command line to the
  library; no git behaviour lives in the CLI crate.
- **100% git CLI compatibility.** Same commands, options, output, exit codes and
  on-disk formats, so scripts, editors and tools that run `git` work unchanged.
  The binary is `grft`; started under the name `git` (a symlink or a copy), it
  must be a drop-in replacement.

## Why

grft is meant to replace gitoxide and libgit2 in the kryptic-sh projects, which
need git features those libraries lack. The library is the product, and the grft
CLI is its first user: all of its git behaviour goes through the library, which
is also how the library's compatibility with git is proven.

## Consumers

The library is for three, and the [plans](plan/README.md) put what they need
first. krypt and hjkl do not use it yet.

- **The grft CLI** (`apps/grft`): to be all of git, through the library alone.
  It holds no git logic, so every command it gains is library API that krypt and
  hjkl will be able to call too.
- **krypt** (`krypt-core`, on `gix` 0.84): open and init; clone and fetch over
  HTTPS (rustls) and `file://`; fast-forward pull; checkout of the main work
  tree; dirty-status checks; merge-base; reading trees and building them.
  **Stash** is the feature it lost: it came from a `gix` fork whose upstream PR
  was declined, and returns once a library ships it. Its `file://` clones also
  fail where `git-upload-pack` is not on `PATH`, because gix spawns it; grft is
  to serve local transports in-process.
- **hjkl** (`hjkl-app`, on `git2`/libgit2): repository discovery, status with
  index and work-tree flags, tree-to-tree and index-to-work-tree diffs, blame,
  stash list, apply, pop and drop, branches and remotes, checkout.

A feature krypt or hjkl needs is not done until that project can drop its old
dependency for it.

## Compatibility target

**git 2.56.1**, the latest release when the project started. The comparison
corpus ([the oracle](../crates/grft-compat-oracle/README.md)) and git's own test
suite are run against that exact version in CI (built from its release tarball,
and Git for Windows' build of it on Windows), so a difference is grft's and not
a difference between gits. Moving to a newer git is its own change: bump the
pinned version, re-run the corpus, and fix or record what moved.

## Decisions

Confirmed by the owner on 2026-11-28; the plans are written against them.

- **Compatibility is proven two ways.** A differential oracle over a corpus of
  cases runs every case in grft and in real git and compares the results
  ([the oracle](../crates/grft-compat-oracle/README.md)); it gives feedback from
  the first command. git's own `t/` suite, run with grft installed as `git`, is
  to be the end measure; CI runs it already, and it says little until the
  [write path](plan/05-write-path.md) can set up its fixtures.
- **SHA-1 and SHA-256 from the design up.** The object ID type carries its hash
  algorithm, and each format reader is to take it from the repository, so that
  SHA-256 needs no second code path, landing in the same phase as each format.
  Today `extensions.objectFormat` is read and object IDs are hashed; the object,
  pack, ref and index readers are not built ([read path](plan/04-read-path.md),
  [write path](plan/05-write-path.md)).
- **Built in-house.** No gitoxide crates: grft exists to replace gitoxide, so it
  cannot have gitoxide at its core. General-purpose crates (zlib, SHA-1/SHA-256,
  a TOML parser for the corpus) are fine, each one a decision recorded when it
  is added. gitoxide is read as prior art.
- **Compression and hashing crates:** `flate2` on its pure-Rust `zlib-rs`
  backend (to be added when object reading lands), `sha1-checked` (SHA-1 with
  collision detection, as git uses) and `sha2`. No C toolchain is needed on any
  platform.
- **OS access goes through `libc` (Unix) and `windows-sys` (Windows)** where std
  has no API, such as the current user for git's ownership check
  (`safe.directory`) and, on Unix, an exact execute-permission check.
- **Errors are `thiserror` enums per crate**, as tmxr, krypt and hjkl do, for
  now: a shared org crate is not decided. `grft-command` still passes `String`s
  inside ([refactor plan](plan/08-refactor.md)).
- **The version line is git's, with grft's after it:**
  `git version 2.56.1 (grft <version>)`. Tools that read git's version number
  get the release grft matches, and the binary still says what it is.
  `apps/grft`'s tests pin the line; the oracle compares only the exit status and
  stderr of `version`.
- **`--exec-path` reports real git's exec path at first** (the git named by
  `GRFT_GIT`, an absolute path; nothing is looked up on `PATH`), so git's `t/`
  suite can run its scripts against grft while grft lacks the helpers they use
  (`git-sh-setup`, the merge strategies, `git-upload-pack`). grft is to take
  over [with an exec dir of its own](backlog/install-prefix.md) as it implements
  them.

## Where grft differs from git

Besides what is not built yet:

- **The version line**, as above.
- **`--completions`, `--man` and `--man-dir`** print completion scripts and man
  pages. git has none of them, so each is taken only as the whole command line.
- **A config file is read up to 64 MiB** (`settings::CONFIG_READ_MAX`), a cap
  against hostile files. git reads up to 2147483647 characters, so a valid
  config larger than the cap reads as cut off in grft.
- **`0b` config integers follow grft's build target:** grft on linux-gnu reads
  them, as git 2.56.1 built against glibc 2.38 or later does. A Linux git built
  against an older glibc (Debian 12, Ubuntu 22.04, RHEL 9) refuses them.
- **Where git 2.56.1 crashes, grft does not.** `safe.bareRepository` with no
  value is a segmentation fault in git and a refusal in grft. An
  `includeIf.hasconfig` URL key with no value is a segmentation fault in git;
  grft ignores the entry. `extensions.compatObjectFormat` naming the
  repository's own format makes git die with
  `BUG: ... hash_algo and compat_hash_algo match` (exit 134); grft accepts the
  repository, and the corpus has no case for it.

## Prior art

**gitoxide** (`gix`) is the established pure-Rust git library and CLI, years of
work and still not feature-complete. It shows the size of the job and is a
source of tested answers to hard parts.
