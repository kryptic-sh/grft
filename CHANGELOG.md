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
- The `grft-config` crate, re-exported as `grft_core::config`: git's config file
  syntax, read as git 2.56.1 reads it. `Parser::file(data, path)` yields a
  file's entries one at a time in file order, then at most one
  `ParseError::BadLine` (`bad config line <N> in file <path>`, with the line git
  names), so a caller can stop at a bad value before a later bad line as git
  does; `ConfigFile::parse` reads a whole file with it. Errors and entries carry
  an `Origin` (`File`, `Blob`, `Stdin`, `SubmoduleBlob`, `CommandLine`, `Other`)
  whose wording in messages is git's, including the form with no origin that
  `-c` values get. An `Entry` has its `name()` as git lists it (section and
  variable name lowercased, a quoted subsection as written,
  `[section.subsection]` lowercased), its `section()`, `subsection()`, `key()`,
  `origin()`, the `line()` git names for it, and its `value()`, which is `None`
  for a bare `name` (git's implicit true) and empty for `name =`. Values follow
  git's quoting, escapes (`\n`, `\t`, `\b`, `\\`, `\"`), comments, continuation
  lines, CRLF line endings and leading BOM, and end at a NUL as in git; as in
  git, every character past a source's 2147483647th reads as a NUL, which cuts a
  value short and makes any other line bad. `ConfigFile::get` gives a key's last
  entry and `get_all` every one, matching the section and variable name in any
  case and the subsection exactly. Typed values: `Entry::bool`
  (`true`/`yes`/`on`, `false`/`no`/`off`, empty, bare, or an integer),
  `Entry::int` (`i32`) and `Entry::int64` (with `k`/`m`/`g` units, hex and octal
  as git reads them), and `ConfigFile::get_bool`/`get_int`/ `get_int64`, which
  read a key's last value only, as git's lookups do. A bad value is a
  `ValueError` (`Bool`, or `Number` with a `NumberReason` of `OutOfRange` or
  `InvalidUnit`) whose message is git's.
- `grft_core::exec_path`: `exec_path()` and its `ExecPathError`, with the
  variable names `GIT_EXEC_PATH`, `GRFT_GIT` and `GRFT_FINDING_EXEC_PATH`. grft
  sets the last on the git it runs and fails when it finds it set, so a
  `GRFT_GIT` naming a copy of grft fails instead of recursing.
  `exec_path_in(var)` does the same over a caller's variables instead of the
  process environment.
- The `grft-command` crate: git's command line as a library.
  `grft_command::run(args, &env, stdout, stderr)` takes the whole argv as
  `OsString`s, an `Environment` (`new(vars, cwd)`, `from_process()`, `var`,
  `cwd`) and the two output writers, and returns the exit code. The `grft`
  binary is only that call over the process's argv, environment and streams.

### Fixed

- `grft` no longer panics on an argument that is not valid Unicode; git takes
  argv as bytes.
- `grft --version` no longer panics when stdout cannot take the line (a full
  disk, a closed pipe); as git does, it exits 0 without a word.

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
