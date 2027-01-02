# grft

A git implementation in Rust: a library with git's whole feature set, and a
command line that is 100% compatible with git's.

[![CI](https://github.com/kryptic-sh/grft/actions/workflows/ci.yml/badge.svg)](https://github.com/kryptic-sh/grft/actions/workflows/ci.yml)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Part of the [kryptic.sh](https://kryptic.sh) suite.

## Status

**Early development: not a replacement for git yet.** grft can read a
repository, with `cat-file`, `config`, `count-objects`, `describe`,
`for-each-ref`, `log`, `ls-tree`, `merge-base`, `name-rev`, `rev-list`,
`rev-parse`, `show`, `show-ref`, `symbolic-ref` and `verify-pack`, and name and
store objects with `hash-object`, each with only part of git's options; it also
answers `version` and `--exec-path`. `hash-object -w` is all that writes to a
repository, there are no diffs, and other git commands are refused. The library
crates cover hashing, objects, the object database, refs, revisions, config
files and repositories. The build order is in [the plans](docs/plan/README.md),
and open work is in [the backlog](docs/backlog/README.md).

## What it is for

- **A library** (`grft-*` crates) for other programs to use to work with git
  repositories directly from Rust: objects, packs, refs, the index, merges,
  config, hooks and the network protocols.
- **A CLI** (`grft`) that is only an interface over the library. It hands git's
  command line to the library (`grft-command` parses it); it holds no git logic
  of its own. Started under the name `git` (a symlink or a copy), it is meant to
  be a drop-in replacement, with the same output, exit codes and on-disk
  formats.

## Building

```sh
cargo build --release
./target/release/grft --version
```

`grft --completions <SHELL>` prints a completion script (bash, zsh, fish,
powershell or elvish), `grft --man` the man page, and `grft --man-dir <DIR>`
writes a page for grft and each command into an existing directory. git has none
of these, so each is taken only as the whole command line. The AUR, Homebrew and
Alpine packages install the bash, zsh and fish completions and the pages; with
Scoop, enable PowerShell completions by adding
`grft --completions powershell | Out-String | Invoke-Expression` to your
`$PROFILE`.

MSRV is Rust 1.95.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Security reports go by email, as
[SECURITY.md](SECURITY.md) describes.

## License

MIT; see [LICENSE](LICENSE).
