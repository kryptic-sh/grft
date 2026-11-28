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

## Compatibility target

**git 2.56.1**, the latest release when the project started. The comparison
corpus ([03](03-compat-oracle.md)) and git's own test suite are run against that
exact version, built from its release tag in CI, so a difference is grft's and
not a difference between gits. Moving to a newer git is its own change: bump the
pinned version, re-run the corpus, and fix or record what moved.

## Proposed decisions

These are the starting assumptions the phases are written against. Each is open
to the owner's call; [docs/backlog.md](../backlog.md) tracks the ones not yet
confirmed.

- **Compatibility is proven two ways.** A differential oracle over a corpus of
  cases runs every case in grft and in real git and compares the results
  ([03](03-compat-oracle.md)); it gives feedback from the first command. git's
  own `t/` suite, run with grft installed as `git`, is the end measure, useful
  once enough of the write path exists to set up its fixtures.
- **SHA-1 and SHA-256 from the design up.** The object ID type carries its hash
  algorithm, and every format reader takes it from the repository, so SHA-256
  repositories work without a second code path. SHA-1 is implemented and tested
  first; SHA-256 follows in the same phase as each format.
- **Built in-house.** No gitoxide crates: a library meant to be the full git
  implementation cannot have another one at its core. General-purpose crates
  (zlib, SHA-1/SHA-256, a TOML parser for the corpus) are fine, each one a
  decision recorded when it is added. gitoxide is read as prior art.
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
  [03](03-compat-oracle.md) follows.
