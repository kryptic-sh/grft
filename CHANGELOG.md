# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `grft --exec-path` prints git's exec path, as git does: `GIT_EXEC_PATH` when
  it is set and not empty, else the exec path of the git named by the absolute
  path in `GRFT_GIT`, since grft has no helper programs of its own yet. grft
  never looks for that git on `PATH`. As in git, `--exec-path` followed by
  anything but `=` (`--exec-pathfoo`) is the same query, and a line stdout
  cannot take still exits 0. A missing or relative `GRFT_GIT`, one naming grft
  itself, or a git that fails is `fatal:` with exit code 128.
- The `grft-hash` crate, re-exported as `grft_core::hash`: object IDs and the
  hashes that make them. `ObjectFormat` (`Sha1`, `Sha256`) with git's names
  (`from_name`, `name`, exact as in `extensions.objectFormat`), `raw_len`,
  `hex_len` and `null_id`. `ObjectId` carries its format; it is built with
  `null`, `from_bytes` or `from_hex` (exactly the format's length, hex digits in
  either case, as git takes a full ID), `sha1` and `sha256`, and gives `format`,
  `as_bytes`, `is_null` and lowercase hex through `Display`; a bad length or
  digit is an `ObjectIdError`. `Hasher` (`new`, `format`, `update`, `finalize`)
  and `hash_object`, which names an object as git does
  (`<type> <size>\0<content>`). SHA-1 runs with collision detection, as git's
  does, and a detected collision is `HashError::Sha1Collision`, whose message is
  git's: `SHA-1 appears to be part of a collision attack: <id>`.
- `grft_core::exec_path`: `exec_path()` and its `ExecPathError`, with the
  variable names `GIT_EXEC_PATH`, `GRFT_GIT` and `GRFT_FINDING_EXEC_PATH`. grft
  sets the last on the git it runs and fails when it finds it set, so a
  `GRFT_GIT` naming a copy of grft fails instead of recursing.

## [0.1.0] - 2026-11-28

### Added

- The `grft` workspace: the `grft-core` library crate and the `grft` binary,
  which exits 1 for anything but `--version`, `-v` and `version`.
- `grft --version` prints git's version line with grft's after it, as
  `git version 2.56.1 (grft 0.1.0)`, so tools that read git's version get the
  release grft is compatible with. `grft_core::GIT_VERSION` names that release
  and `grft_core::version_line()` builds the line.

[Unreleased]: https://github.com/kryptic-sh/grft/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/kryptic-sh/grft/releases/tag/v0.1.0
