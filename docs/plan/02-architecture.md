# 02 — Architecture

## The library owns everything

Every piece of git behaviour lives in a library crate: parsing a revision,
formatting `log` output, deciding an exit code. The CLI crate (`apps/grft`) only
turns argv into a library call and the call's result into output. The test of
the split: another program could reproduce any `grft` command with the library
alone, output included.

That puts git's output formats in the library as well, behind an API that writes
to a caller's writer, so a program embedding grft can ask for
`git log --format=...` output without spawning anything.

## Crates

The library starts as `grft-core` and splits as the seams show, as hjkl splits
into `hjkl-*`. The seams expected from git's own structure, in the order the
phases reach them:

| Crate (expected) | Owns                                                           |
| ---------------- | -------------------------------------------------------------- |
| `grft-hash`      | Object IDs, SHA-1 and SHA-256, hex parsing and abbreviation    |
| `grft-object`    | Object parsing and writing: blob, tree, commit, tag            |
| `grft-odb`       | The object database: loose objects, packs, indexes, alternates |
| `grft-config`    | Config files, includes, the precedence of scopes               |
| `grft-refs`      | Loose refs, packed-refs, reftable, reflogs, symrefs            |
| `grft-revision`  | Revision syntax (`gitrevisions`) and history walking           |
| `grft-index`     | The index file and its extensions                              |
| `grft-diff`      | Tree and blob diffs, diff output formats                       |
| `grft-protocol`  | Pack protocol v0/v1/v2 and its transports                      |

A crate is split out when its code exists and has a name, never ahead of it.
`grft-core` remains the facade that re-exports the split crates, so a library
user depends on one crate.

## Cross-cutting rules

- **Hash agnostic.** An object ID carries its algorithm; nothing assumes 20
  bytes. Every format that stores IDs reads the width from the repository's
  `extensions.objectFormat`.
- **Untrusted input.** Every on-disk and on-wire format is parsed with bounds
  checked and sizes capped, returning an error and never panicking. Parsers of
  external input get fuzz targets as they land, as tmxr does.
- **Bytes, not strings.** Paths, ref names and commit messages are bytes in git.
  The library keeps them as bytes and converts only at the OS boundary.
- **Errors carry git's message.** Where git prints `fatal: ...` or `error: ...`,
  the library's error renders to the same text, and the CLI maps it to git's
  exit code.
- **Platform parity.** Linux, macOS and Windows from the start, as every
  kryptic-sh project: file modes, symlinks, case-insensitive filesystems and
  `core.autocrlf` handled the way git handles them on each.

## Command dispatch

`apps/grft` dispatches on `argv[0]`: run as `grft` or as `git`, it behaves the
same, and git's global options (`-C`, `-c`, `--git-dir`, `--work-tree`,
`--bare`, `--no-pager`, ...) are parsed before the subcommand. `git-<command>`
names (`git-upload-pack`, as the transports invoke them) dispatch to that
command. External `git-<name>` programs on `PATH` and aliases run as git runs
them.
