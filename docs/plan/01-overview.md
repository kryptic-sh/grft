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

## Layout

A Cargo workspace laid out like tmxr's:

- `crates/grft-core`: the library, to be split into more `grft-*` crates along
  the seams that appear (object store, refs, index, protocols, ...).
- `apps/grft`: the `grft` binary, depending only on the library crates.

## Prior art

- **gitoxide** (`gix`): the established pure-Rust git library and CLI, years of
  work and still not feature-complete. It shows the size of the job and is a
  source of tested answers to hard parts.
- **git's own test suite** (`t/` in git.git): the natural conformance oracle for
  the compatibility goal.

Nothing here is decided beyond the name and the layout; the open questions are
in `docs/backlog.md`.
