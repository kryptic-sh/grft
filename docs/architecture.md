# Architecture

## The library owns everything

Every piece of git behaviour lives in a library crate: deciding an exit code
today, parsing a revision and formatting `log` output when the
[read path](plan/04-read-path.md) builds them. `grft-command` takes argv, the
environment and two writers and returns the exit code; `apps/grft` collects
those from the process, and answers only the flags git lacks (`--completions`,
`--man`, `--man-dir`). The test of the split: another program could reproduce
any git command grft runs with the library alone, output included.

That puts git's output formats in the library as well. `grft_command::run`
writes to the caller's writers, so a program embedding grft will be able to ask
for `git log --format=...` output, once built, without spawning anything.

## Crates

The library splits as the seams show, as hjkl splits into `hjkl-*`. The crates
there are now are in [CONTRIBUTING.md](../CONTRIBUTING.md) "Repo layout". The
seams still expected from git's own structure, in the order the
[plans](plan/README.md) reach them:

| Crate (expected) | Owns                                                           |
| ---------------- | -------------------------------------------------------------- |
| `grft-object`    | Object parsing and writing: blob, tree, commit, tag            |
| `grft-odb`       | The object database: loose objects, packs, indexes, alternates |
| `grft-refs`      | Loose refs, packed-refs, reftable, reflogs, symrefs            |
| `grft-revision`  | Revision syntax (`gitrevisions`) and history walking           |
| `grft-index`     | The index file and its extensions                              |
| `grft-diff`      | Tree and blob diffs, diff output formats                       |
| `grft-protocol`  | Pack protocol v0/v1/v2 and its transports                      |

A crate is split out when its code exists and has a name, never ahead of it.
`grft-core` remains the facade that re-exports the split library crates, so a
library user depends on one crate; `grft-command` sits on top of it.

## Platform parity

Linux, macOS and Windows from the start, as every kryptic-sh project: grft is
tested and compared with git on all three. File modes, symlinks,
case-insensitive filesystems and `core.autocrlf` are to be handled the way git
handles them on each. Today grft only checks the value of `core.autocrlf`, and
discovery compares paths case-sensitively
([item](backlog/discovery-and-safe-directory-differences.md)); work-tree files
come with the [write path](plan/05-write-path.md).

## Command dispatch

Run as `grft` or as `git`, grft behaves the same. It reads `-C`, `-c`,
`--git-dir`, `--work-tree`, `--bare` and `--exec-path` before the subcommand and
refuses git's other global options ([item](backlog/unimplemented-options.md)).

Planned in [later phases](plan/06-later-phases.md): `git-<command>` names
(`git-upload-pack`, as the transports invoke them) dispatch to that command, and
external `git-<name>` programs and aliases run as git runs them.
