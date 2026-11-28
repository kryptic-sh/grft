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
  `exec_path_in(&env, stderr)` does the same in a caller's `Environment`: the
  git it runs gets exactly that environment's variables (on Windows the caller
  must include what a process needs, such as `SystemRoot`) and runs in its
  working directory, or in git's own directory when that cannot be read; what it
  writes to stderr goes to the caller's writer.
- `grft_repo::Environment` (also `grft_core::environment::Environment` and
  `grft_command::Environment`): the variables and working directory a command
  runs in, as a value. `new(vars, cwd)`, `from_process()`, `var` (matching names
  without regard to ASCII case on Windows, exactly elsewhere), `vars`, `cwd`,
  `set_var` and `set_cwd`. The working directory must be absolute: a relative
  one reads as an error, so nothing is resolved against the process's own.
- The `grft-command` crate: git's command line as a library.
  `grft_command::run(args, &env, stdout, stderr)` takes the whole argv as
  `OsString`s, an `Environment` and the two output writers, and returns the exit
  code. The `grft` binary is only that call over the process's argv, environment
  and streams; as git's stdio does, its stdout is written a line at a time to a
  terminal and in blocks otherwise.
- git's global options that choose the repository, as git 2.56.1 takes them:
  `-C <path>` (repeatable, each relative to the last; an empty path stays put),
  `--git-dir=<path>` and `--git-dir <path>`, `--work-tree=<path>` and
  `--work-tree <path>`, and `--bare`. A missing value is git's
  `no directory given for '<option>' option` with its usage and exit code 129;
  `-C` to a directory that is not there is
  `fatal: cannot change to '<path>': <reason>` with exit code 128. An option git
  does not know is git's `unknown option: <option>` with its usage and exit code
  129; git's other global options are not implemented yet.
- `grft rev-parse` answers git's questions about the repository, several in one
  call and in order, as git prints them: `--git-dir`, `--absolute-git-dir`,
  `--git-common-dir`, `--show-toplevel`, `--show-prefix`, `--show-cdup`,
  `--is-inside-git-dir`, `--is-inside-work-tree`, `--is-bare-repository`,
  `--is-shallow-repository`, `--show-object-format` (and
  `=storage|input|output|compat`) and `--show-ref-format`, with git's errors:
  `not a git repository ...` outside a repository (exit code 128),
  `this operation must be run in a work tree` for `--show-toplevel` without one,
  `unknown mode for --show-object-format`, and an unknown flag passed through to
  stdout as git does. With no arguments it checks there is a repository.
  Revisions and the other options exit 1 as not implemented, after failing as
  git does when there is no repository.
- The `grft-repo` crate, re-exported as `grft_core::repo`: finding and opening a
  repository as git 2.56.1 does. `discover(&Options)` (`Options::new(cwd)`,
  `Options::from_env(&Environment)`; a relative `Options::cwd` is refused) walks
  up from the working directory for `.git` (a directory, or a gitfile
  `gitdir: <path>`) and for a bare repository, or takes `GIT_DIR`, with
  `GIT_WORK_TREE`, `core.worktree`, `core.bare`, `GIT_IMPLICIT_WORK_TREE`,
  `--bare`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`, `GIT_REFERENCE_BACKEND`
  and `GIT_SHALLOW_FILE` in git's precedence; it stops below
  `GIT_CEILING_DIRECTORIES` entries (absolute and resolved, as written after an
  empty entry) and, unless `GIT_DISCOVERY_ACROSS_FILESYSTEM` is set, at a
  filesystem boundary on Unix (Git for Windows, and grft there, never sees one).
  A linked worktree's `commondir` gives a common dir apart from its git dir. The
  `Repository` gives `git_dir`, `git_dir_var`, `common_dir`, `work_tree`,
  `prefix`, `cwd` (where git ends up), `is_bare`, `bare_config`,
  `object_format`, `compat_object_format`, `ref_storage` (`RefStorage::Files` or
  `Reftable`), `format`, `is_inside_git_dir`, `is_inside_work_tree`,
  `is_shallow`, and the git dir as rev-parse reports it (`reported_git_dir`,
  `absolute_git_dir`), paths as bytes in git's form (`grft_repo::path`, with
  `to_os` and `from_os` to and from the OS's paths, `root_len` with the pure
  `unix_root_len` and `windows_root_len` (drives, UNC shares, `\\?\` paths), and
  `realpath`, which resolves component by component as git does: through links,
  to a dangling link's target, a missing component allowed only last, and
  `RealpathError` naming the path up to the component that failed). The
  repository format (`Format::read`, `verify`) reads
  `core.repositoryformatversion` (0 or 1) and the extensions git 2.56.1 knows in
  file order, so the first refused entry wins: `FormatError` is git's message
  for a version that is too new, unknown extensions, version 1 extensions in a
  version 0 repository, a value of the wrong type, and an entry git refuses
  (`Entry`, whose `EntryProblem` is git's `error:` line before the bad config
  line). `DiscoverError` is git's message for each way setup fails, and
  `DiscoverError::errors` the `error:` lines git prints before it. A relative
  `core.worktree` is entered from the git dir (`cannot chdir to '<value>'` when
  it is not there, an empty one included); `core.bare` from the config is what
  `is_bare` reports, over `--bare`; a linked worktree takes `core.bare` and
  `core.worktree` from the main repository only with
  `extensions.worktreeConfig`. Once set up, the config is read again as git's
  default reader reads it (`grft_repo::settings`): a value of the wrong type for
  a key it checks (`core.filemode = maybe`, a `core.editor` with no value, a bad
  compression level, a known `advice.*` key, and the rest) is
  `DiscoverError::Setting` with git's message, a config that exists and cannot
  be opened is `unable to access`, after the warning git prints while reading
  the format, and `core.fsync`, `core.fsyncMethod` and `core.fsyncObjectFiles`
  are warned about as git warns. `Options::repository_settings` also checks, for
  a command that goes on to use the repository as `rev-parse` with any argument
  does, the last value of each setting git reads for that (`core.commitGraph`,
  `core.multiPackIndex`, `index.version`, `core.packedGitLimit`,
  `fetch.negotiationAlgorithm` and the rest), in git's order.
  `discover_with_warnings` gives the warnings (`Discovery::warnings`) whether or
  not setup then fails, and `Discovery::report` everything git prints for it:
  the `warning:` lines and, for a failure, the `error:` lines and the `fatal:`
  line, control characters written as `?` as git writes them (`report_line` for
  one line); `discover` gives the result alone.
  `GIT_DISCOVERY_ACROSS_FILESYSTEM` and `GIT_IMPLICIT_WORK_TREE` set to no
  boolean fail only where git reads them (the search, and a `GIT_DIR` with no
  work tree set): `Options::from_env` keeps them in `Options::bad_booleans`. A
  directory above the working directory that cannot be looked at is git's
  `failed to stat`. Files the repository controls are read within limits: a
  config past `settings::CONFIG_READ_MAX` reads as cut there (a link to
  `/dev/zero` is `bad config line 1`, as in git), a `commondir` past
  `layout::COMMONDIR_MAX` is refused, and the shallow file is read in pieces of
  `SHALLOW_PIECE_MAX` bytes as git reads it. A shallow file that is a directory
  is none, a `commondir` that is a link to nothing fails to be read, a `refs` or
  `objects` that is a file with an execute bit counts as git counts it, a
  `GIT_DIR` longer than `GIT_DIR_MAX` is `'$GIT_DIR' too big`, sizes such as
  `core.packedGitLimit` are read as unsigned 64-bit numbers, and `report_line`
  cuts a line at git's `REPORT_LINE_MAX` bytes. The error enums are
  `#[non_exhaustive]`. Only the repository's own config is read: `core.bare`
  from the global or system config, `include`, and the `safe.directory`
  ownership check are not applied yet.
- On Windows, grft's real paths are what Git for Windows prints: the names
  Windows has for the files (long ones, not `RUNNER~1`) with `/` between them,
  for `GIT_DIR`, `GIT_CEILING_DIRECTORIES`, `--bare` and the rest; a name
  Windows refuses, `-C` to a file and an empty `core.worktree` are
  `Invalid argument`; a config file that is a directory is warned about as
  `Permission denied` and fails as a directory does elsewhere; sizes such as
  `core.packedGitLimit` are refused past 32 bits, as Git for Windows' C
  `unsigned long` holds them; and `core.fsyncObjectFiles` is not warned about,
  as Git for Windows does not warn. `grft-compat-oracle` cases take `platforms`
  (`unix`, `windows`) for a setup only some platforms can make.
- Fuzz targets `gitfile` (`grft_repo::gitfile::parse_gitfile` and
  `parse_commondir`), `repository_format` (`Format::read`) and
  `repository_settings` (`grft_repo::settings::check_config`), with seeds.
- `grft-compat-oracle` cases take `cwd`, the directory their commands run in,
  relative to the work directory, and `{work}` in an `env` value names the work
  directory.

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
