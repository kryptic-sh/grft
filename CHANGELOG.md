# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

The new commands read SHA-1 and SHA-256 repositories, with loose or packed
objects and `files` or `reftable` refs. Apart from `hash-object -w`, none of
them writes to a repository. What git has and grft lacks is refused, in most
cases as not implemented; some options and revisions get git's error for an
unknown one. A `log` or `show` format placeholder that git expands and grft does
not is refused before anything is printed, and one git does not know is printed
as written. No command reads the content of an object over 64 MiB: `cat-file -p`
and `show` refuse one, and `verify-pack` fails a pack that holds one, while its
type and size can still be read.

- `grft hash-object` with `-t`, `-w`, `--stdin`, `--stdin-paths`, `--path`,
  `--no-filters` and `--literally`, checking commits, trees and tags as git
  does, the blobs a tree's `.gitmodules` and `.gitattributes` entries name
  included. grft converts no content yet: a file that attributes or
  `core.autocrlf` may have git convert is refused unless `--no-filters` is
  given, as is `-w` of a file over `core.bigFileThreshold`.
- `grft cat-file` with `-t`, `-s`, `-e`, `-p` and `<type> <object>`. The batch
  modes are refused.
- `grft verify-pack` (`-v`, `-s`, `--object-format`) and `grft count-objects`
  (`-v`, `-H`).
- `grft show-ref`: listing and patterns, `--head`, `--branches`, `--tags`, `-d`,
  `-s`, `--abbrev`, `-q`, `--verify` and `--exists`.
- `grft for-each-ref` with `--format`, `--sort`, `--count` and patterns, for the
  ref's own fields (`refname` and `symref`, with `:short`, `:lstrip` and
  `:rstrip`, and `HEAD`), its object's (`objectname`, `objecttype`,
  `objectsize`, `tree`, `parent`, `numparent`, `object`, `type`, `tag`),
  `author`, `committer`, `tagger` and `creator` with their names, emails and
  dates, and the message (`subject`, `body`, `contents`), each also with `*` for
  a tag's target. The fields git has beside these are refused before anything is
  printed.
- `grft symbolic-ref <name>`, reading only, with `-q`, `--short` and
  `--no-recurse`.
- `grft ls-tree` with `-d`, `-r`, `-t`, `-l`, `-z`, `--name-only`,
  `--name-status`, `--object-only`, `--full-name`, `--full-tree`, `--abbrev`,
  `--format` and paths.
- `grft rev-list`: ranges, `--all`, `--branches`, `--tags`, `--remotes`,
  `--not`, limits, ordering, `--merges`, `--no-merges`, `--first-parent`,
  `--ancestry-path`, `--boundary`, `--parents`, abbreviation and `--count`.
  Paths, `--objects` and filtering by author, message or date are refused.
- `grft log`: the same commit selection, except `--count`, with `--oneline`,
  `--pretty`, `--format` and `--date` (`default`, `iso`, `iso-strict`, `short`,
  `unix`, `raw`, `rfc`, `relative`, `human`). Diffs, paths, `--graph` and
  `--decorate` are refused. The placeholders, here and in `show`, are the hashes
  (`%H %h %T %t %P %p`), the message (`%s %f %b %B %e`), author and committer
  name, email, local part and dates
  (`%an %ae %al %ad %aD %ar %at %ai %aI %as %ah`, and the same with `c`), `%d`,
  `%D` and `%(decorate:...)`, `%S`, `%m`, the color ones (which print nothing
  except with `always`), `%n %% %x<hex> %(count) %(total)`, and the `+`, `-` and
  space modifiers. The mailmap, notes, reflog, signature, trailer, describe,
  padding and wrapping placeholders are refused. `%ah`, `%ch` and `--date=human`
  need the local time zone, which grft knows only when `TZ` names UTC, and are
  refused otherwise.
- `grft show` for tags, trees and blobs, and for commits with `-s`, since it
  shows no diffs yet.
- `grft merge-base` (`-a`, `--octopus`, `--is-ancestor`, `--independent`),
  `grft name-rev` (`--all` or commits) and `grft describe`, each with its common
  options. `merge-base --fork-point`, `name-rev --annotate-stdin`, and
  `describe` with `--contains`, `--dirty`, `--broken` or a blob are refused.
- `grft config`, reading only: `--get`, `--get-all`, `--list`, the `get` and
  `list` forms, the file choices (`--system`, `--global`, `--local`,
  `--worktree`, `-f`, `--blob`), includes, `--type` (`bool`, `int`,
  `bool-or-int`, `path`, `color`), `--default`, `-z`, `--name-only`,
  `--show-origin` and `--show-scope`. Writing and value patterns are refused.
- The history commands stop at the edge of a shallow clone: a commit the shallow
  file (`GIT_SHALLOW_FILE`, else `<common dir>/shallow`) lists has no parents,
  whether or not they are there, and no commit-graph is read. A malformed file
  is refused with git's message. `%d`, `%D` and `%(decorate)` mark a listed
  commit `grafted`.
- `grft rev-parse` resolves revisions and ranges, such as `HEAD~2`, `v1^{tree}`,
  `HEAD:path`, `@{-1}`, `:/text`, abbreviated object IDs and `a...b`, and takes
  `--verify`, `-q`, `--short`, `--symbolic`, `--symbolic-full-name` and
  `--abbrev-ref`. `cat-file` and the history commands take revisions too. In
  none of them do `@{upstream}`, `@{push}`, `@{<date>}` or `:<path>` (an index
  entry) resolve yet.
- The `grft-object` crate (`grft_core::object`): parsers for blobs, trees,
  commits and tags, `check_object` (with `Checked` and `CheckError`), which
  refuses the malformed objects `git hash-object` refuses, `check_attributes`,
  `check_submodule`, `DotFile` and their messages for the blobs a tree names,
  `scan_attributes` (with `AttributesScan`), which says whether an attributes
  file may have git convert or warn, and `unquote_c_style`.
- The `grft-odb` crate (`grft_core::odb`): reads loose objects and packs, with
  multi-pack-index, alternates and commit-graph. Objects over 64 MiB are refused
  unless `Odb::with_max_object_bytes` raises the limit. It also writes loose
  objects: `Odb::write_object` and `Odb::write_object_from`, which takes a
  reader, with `WriteOptions`, `SharedRepository`, `SharedRepositoryError` and
  `WriteError`; `hash_object_from` names content from a reader.
- The `grft-refs` crate (`grft_core::refs`): reads loose refs, `packed-refs`,
  reftable and reflogs, and checks ref names.
- The `grft-revision` crate (`grft_core::revision`): parses and resolves
  `gitrevisions`, walks history (`walk_commits_marked` also says which tip
  reached each commit), finds merge bases, and names and describes commits. The
  revisions that do not resolve yet, above, are still parsed.
- `grft-config`: `parse_color` with `ColorError`, `parse_bool`, `parse_int`,
  `BoolOrInt` with `parse_bool_or_int`, `Entry::bool_or_int`,
  `ConfigFile::get_bool_or_int`, `Parser::blob`, `Parser::stdin`,
  `Origin::phrase` and `wildmatch::Flags::pathname`.
- `grft-repo`: `check_outside_repository`; `config::read_config` (with
  `ReadConfig`, `ConfigSource` and `Loaded`), which reads the config from a
  chosen source; `config::KeyResolver` and `config::Scope::as_str`; on
  `Repository`, `include_context` and accessors for `core.quotePath`,
  `core.abbrev`, `core.commitGraph` and `core.multiPackIndex`;
  `safe::Interpolation::from_env` and `safe::path_exists`.
- `grft-hash`: `ShortId`, an abbreviated object ID, `std::io::Write` for
  `Hasher`, and `parse_shallow` and `read_shallow_file` for the shallow file.
- `grft-odb`: `Odb::with_shallow_file`, and `Odb::parse_commit`,
  `parse_commit_with_written`, `history_parents`, `shallow_commits` and
  `check_history`, which give a commit the parents history sees.
  `Repository::shallow_file` in `grft-repo` names the file.

### Changed

- **Breaking:** `grft_config::wildmatch::Flags` has a new `pathname` field, so a
  `Flags { casefold }` literal no longer compiles. Add `..Flags::default()`,
  which matches paths as before.
- **Breaking:** `grft_repo::ShallowError` is an enum, with `BadLine` for the
  line it held and `TooLarge` for a file over `SHALLOW_FILE_MAX_BYTES`.
- The "not implemented" message names the command or option that was refused,
  instead of saying that no git commands are implemented.
- The shell completions and man pages cover the new commands, and `--man-dir`
  writes a page for each.

### Fixed

- An operation the system does not permit (`EPERM`) is reported as
  `Operation not permitted`, as git reports it, not as `Permission denied`.
- On Windows, `HOME` is used as it is set, as git uses it, for the name of
  `<HOME>/.config/git/config` in messages that name that file, and where the
  owner check compares a directory with it; only `~` expansion turns its
  backslashes into `/`.
- `includeIf.onbranch` now matches in a reftable repository.
- A variable whose quoted subsection holds a NUL byte (`[core "Editor\0"]`)
  counts as the variable it is cut to when that one was set earlier, as in git.
- A `GIT_CONFIG_SYSTEM` name such as `dir/../config` appears in messages as
  `config`, as git prints it.
- On 32-bit Unix, `GIT_CONFIG_COUNT` is read with a 32-bit range, as git reads
  it there.

## [0.2.0] - 2026-12-23

### Added

- `grft --completions <SHELL>` prints a completion script (bash, zsh, fish,
  powershell or elvish), `grft --man` prints `grft.1`, and
  `grft --man-dir <DIR>` writes `grft.1`, `grft-version.1` and
  `grft-rev-parse.1` into an existing directory. They list what grft implements
  so far. git has none of these flags, so each is taken only as the whole
  command line; anywhere else it is handled as before.
- The AUR, Homebrew and Alpine packages install the bash, zsh and fish
  completions and the man pages; the Scoop manifest's notes say how to enable
  the PowerShell completions.

### Changed

- A GitHub release's notes are now the changelog's section for its tag, not
  GitHub's generated notes (the merged pull requests and a link comparing the
  tags), and a tag whose changelog has no such section fails before anything is
  built. Apart from Intel macOS's archive (see Removed), a release carries the
  same files as before: an archive and a `.sha256` file for each remaining
  target, and the Alpine `.apk` with its `.sha256`.
- The package description is now "Git-compatible command-line tool built on the
  grft libraries" on crates.io (`grft`), Homebrew, Scoop and Alpine, and that
  text followed by " (binary release)" on the AUR, all read from `Cargo.toml`.
- The AUR package's maintainer changed from
  `kryptic.sh <hello at kryptic dot sh>` to `mxaddict <mxaddict@kryptic.sh>`,
  and the AUR repository's `LICENSE` is now the 0BSD license that Arch puts AUR
  package sources under, in place of a copy of grft's MIT license; grft itself
  is still MIT.
- Every crate published to crates.io now carries grft's MIT `LICENSE` file.

### Removed

- **Breaking:** Intel macOS (`x86_64-apple-darwin`): from this release there is
  no release archive or `.sha256` file for it, and the Homebrew formula installs
  on Apple Silicon only (`depends_on arch: :arm64`).
  `cargo install grft --locked` (Rust 1.95 or later) builds it from source on an
  Intel Mac, but nothing in CI builds or runs grft there any more.

## [0.1.1] - 2026-12-12

### Added

- Release binaries for seven targets (Linux gnu and musl on x86_64 and aarch64,
  Windows x86_64, macOS on Apple silicon and Intel), built when a `v*` tag is
  pushed and published on its GitHub Release as `.tar.gz` archives (`.zip` on
  Windows) with a `.sha256` file each, and packages for the AUR (`grft-bin`,
  x86_64 and aarch64), the kryptic-sh Homebrew tap (macOS), the Scoop bucket
  (Windows) and Alpine (x86_64, as an `.apk` on the release). Each installs the
  binary as `grft`, never as `git`, so none shadows the git on the system.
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
  as git reads them, and binary `0b` where git's C library does: on Linux with
  glibc, not on Windows or macOS), `parse_uint` for unsigned sizes, and
  `ConfigFile::get_bool`/`get_int`/`get_int64`, which read a key's last value
  only, as git's lookups do. A bad value is a `ValueError` (`Bool`, or `Number`
  with a `NumberReason` of `OutOfRange` or `InvalidUnit`) whose message is
  git's.
- `grft_core::exec_path`: `exec_path()` and its `ExecPathError`, with the
  variable names `GIT_EXEC_PATH`, `GRFT_GIT` and `GRFT_FINDING_EXEC_PATH`. grft
  sets the last on the git it runs and fails when it finds it set, so a
  `GRFT_GIT` naming a copy of grft fails instead of recursing.
  `exec_path_in(&env, stderr)` does the same in a caller's `Environment`: the
  git it runs gets exactly that environment's variables but for
  `GIT_CONFIG_NOSYSTEM` and `GIT_CONFIG_GLOBAL`, which keep it from reading the
  config files grft has read already (on Windows the caller must include what a
  process needs, such as `SystemRoot`), and runs in its working directory, or in
  git's own directory when that cannot be read; what it writes to stderr goes to
  the caller's writer.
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
  129; git's other global options (`-c` apart, below) are not implemented yet.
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
  filesystem boundary on Unix (grft on Windows treats every directory as one
  device; what Git for Windows does was not probed). A linked worktree's
  `commondir` gives a common dir apart from its git dir. The `Repository` gives
  `git_dir`, `git_dir_var`, `common_dir`, `work_tree`, `prefix`, `cwd` (where
  git ends up), `is_bare`, `bare_config`, `object_format`,
  `compat_object_format`, `ref_storage` (`RefStorage::Files` or `Reftable`),
  `format`, `is_inside_git_dir`, `is_inside_work_tree`, `is_shallow`, and the
  git dir as rev-parse reports it (`reported_git_dir`, `absolute_git_dir`),
  paths as bytes in git's form (`grft_repo::path`, with `to_os` and `from_os` to
  and from the OS's paths, `root_len` with the pure `unix_root_len` and
  `windows_root_len` (drives, UNC shares, `\\?\` paths), and `realpath`, which
  resolves component by component as git does: through links, to a dangling
  link's target, a missing component allowed only last, and `RealpathError`
  naming the path up to the component that failed). The repository format
  (`Format::read`, `verify`) reads `core.repositoryformatversion` (0 or 1) and
  the extensions git 2.56.1 knows in file order, so the first refused entry
  wins: `FormatError` is git's message for a version that is too new, unknown
  extensions, version 1 extensions in a version 0 repository, a value of the
  wrong type, and an entry git refuses (`Entry`, whose `EntryProblem` is git's
  `error:` line before the bad config line). `DiscoverError` is git's message
  for each way setup fails, and `DiscoverError::errors` the `error:` lines git
  prints before it. A relative `core.worktree` is entered from the git dir
  (`cannot chdir to '<value>'` when it is not there, an empty one included);
  `core.bare` from the config is what `is_bare` reports, over `--bare`; a linked
  worktree takes `core.bare` and `core.worktree` from the main repository only
  with `extensions.worktreeConfig`. Once set up, the config is read again as
  git's default reader reads it (`grft_repo::settings`): a value of the wrong
  type for a key it checks (`core.filemode = maybe`, a `core.editor` with no
  value, a bad compression level, a known `advice.*` key, and the rest) is
  `DiscoverError::Setting` with git's message, a config that exists and cannot
  be opened is `unable to access`, after the warning git prints while reading
  the format, and `core.fsync` and `core.fsyncMethod` are warned about as git
  warns, `core.fsyncObjectFiles` once however many entries name it (on Unix; on
  Windows it is not warned about, as Git for Windows was seen not to).
  `Options::repository_settings` also checks, for a command that goes on to use
  the repository as `rev-parse` with any argument does, the last value of each
  setting git reads for that (`core.commitGraph`, `core.multiPackIndex`,
  `index.version`, `core.packedGitLimit`, `fetch.negotiationAlgorithm` and the
  rest), in git's order. `discover_with_warnings` gives the warnings
  (`Discovery::warnings`) whether or not setup then fails, and
  `Discovery::report` everything git prints for it: the `warning:` lines and,
  for a failure, the `error:` lines and the `fatal:` line, control characters
  written as `?` as git writes them (`report_line` for one line); `discover`
  gives the result alone. `GIT_DISCOVERY_ACROSS_FILESYSTEM` and
  `GIT_IMPLICIT_WORK_TREE` set to no boolean fail only where git reads them (the
  search, and a `GIT_DIR` with no work tree set): `Options::from_env` keeps them
  in `Options::bad_booleans`. A directory above the working directory that
  cannot be looked at is git's `failed to stat`. Files the repository controls
  are read within limits: a config past `settings::CONFIG_READ_MAX` reads as cut
  there (a link to `/dev/zero` is `bad config line 1`, as in git), a `commondir`
  past `layout::COMMONDIR_MAX` is refused, and the shallow file is read in
  pieces of `SHALLOW_PIECE_MAX` bytes as git reads it. A shallow file that is a
  directory is none, a `commondir` that is a link to nothing fails to be read, a
  `refs` or `objects` must be executable by the user, as `access(X_OK)` decides
  (on Unix through `libc`; a file executable only by its group and others is
  not, for its owner), a `GIT_DIR` longer than `GIT_DIR_MAX` is
  `'$GIT_DIR' too big`, sizes such as `core.packedGitLimit` are read as C
  `unsigned long`s: 64 bits on Unix, 32 on Windows, where a larger value is
  refused as Git for Windows' C `unsigned long` refuses it, and `report_line`
  cuts a line at git's `REPORT_LINE_MAX` bytes. On Windows, grft's real paths
  are what Git for Windows prints: the names Windows has for the files (long
  ones, not `RUNNER~1`) with `/` between them, for `GIT_DIR`,
  `GIT_CEILING_DIRECTORIES`, `--bare` and the rest; a name Windows refuses, `-C`
  to a file, an empty `core.worktree` and a `core.worktree` naming a file are
  `Invalid argument`; and a config file that is a directory is warned about as
  `Permission denied` and fails as a directory does elsewhere. The error enums
  are `#[non_exhaustive]`.
- git's protected configuration, read as git 2.56.1 reads it
  (`grft_repo::config`): the system file (`GIT_CONFIG_SYSTEM`, none with
  `GIT_CONFIG_NOSYSTEM` true or an empty `GIT_CONFIG_SYSTEM`, else the installed
  git's own, or `config::PLATFORM_SYSTEM_CONFIG`, `/etc/gitconfig` on Unix, when
  no git is named), the global files (`GIT_CONFIG_GLOBAL`, none when empty, else
  `$XDG_CONFIG_HOME/git/config` or `$HOME/.config/git/config`, then
  `$HOME/.gitconfig`) and the command line.
  `Locations::from_env(&env, default_system)` names the files and
  `needs_default_system` says when the installed git's is used; `Scope` orders
  the sources. As in git, every command (`--version` and `--exec-path` included)
  first reads the system and global files from where it started (`read_early`),
  dying on a bad line, on a file it cannot open (a global one the user may not
  read is skipped, as git skips it) and on a `GIT_CONFIG_NOSYSTEM` that is no
  boolean, and warning about a directory; after setup every scope is read in
  git's order (system, global, the repository's `config` and `config.worktree`,
  the command line), all of it loaded before any value is checked, so a bad `-c`
  comes before a bad value in a file, and the settings checks of
  `grft_repo::settings` apply to values from any scope (and `core.bare`, with no
  work tree, is the last from any of them). A value refused from the command
  line is git's `unable to parse '<name>' from command-line config`;
  `SettingError::Variable` names where a value was set with `VariableSource`.
  `Options` gains `locations`, `command_line`, `assume_different_owner`, `owner`
  and `interpolation`, filled by `Options::from_env`, which reads the protected
  configuration where the environment puts it as git does (the system file
  `PLATFORM_SYSTEM_CONFIG` unless a variable names another);
  `Options::without_config_files` opts out of the system and global files, and
  `Options::new` reads none.
- `grft_config::command_line`: the command line's config as git reads it.
  `command_line(count, var, parameters)` reads the `GIT_CONFIG_COUNT` pairs
  (`GIT_CONFIG_KEY_<n>`, `GIT_CONFIG_VALUE_<n>`), then `GIT_CONFIG_PARAMETERS`,
  all of it before any is used, into entries with the `command line` origin;
  `push_parameter` adds a `-c` argument to `GIT_CONFIG_PARAMETERS` as git does
  for the programs it runs, quoted with `sq_quote`. `CommandLineError` is git's
  `error:` line for each malformed form
  (`bogus format in GIT_CONFIG_PARAMETERS`, `bogus config parameter`,
  `bogus count in GIT_CONFIG_COUNT`, `too many entries in GIT_CONFIG_COUNT`,
  `missing config key`/`value`, and the key errors, an item's key refused as
  soon as the item has ended, as git reads them; items are separated only by a
  space, tab, newline or carriage return, and a `GIT_CONFIG_COUNT` too big for
  C's `unsigned long`, negative or not, is too many), and
  `DiscoverError::CommandLine` its `unable to parse command-line config`.
  `grft_config::parse_key` checks a key as git does, with `KeyError` git's
  message (`empty config key`, `key does not contain a section`,
  `key does not contain variable name`, `invalid key`, `invalid key (newline)`).
- `grft -c <name>=<value>` (repeatable; `-c <name>` for a value-less true),
  added to `GIT_CONFIG_PARAMETERS` as git adds it, read only when git reads the
  config; `-c` with nothing after it is git's
  `-c expects a configuration string` with its usage and exit code 129.
- git's ownership check before using a repository the search found
  (`grft_repo::safe`, `grft_repo::user`): the work tree, the git dir and a
  gitfile must be the user's, as git decides (on Unix the owner's uid against
  the effective uid, with root also trusting the user `SUDO_UID` names,
  `user::uid_owns` and `user::parse_sudo_uid`; on Windows the owner's SID
  against the user's, with Git for Windows' exceptions for files owned by the
  Administrators group when the user is an administrator and for `HOME` (the
  strings compared as they are, in any ASCII case, and none past `MAX_PATH`),
  and its report of who owns what), unless `safe.directory` in the protected
  configuration takes it: `*`, a path ending in `/*` for every directory below
  it, a path compared by its real path, `.` for the working directory, an empty
  value (or none) resetting the list, `~`, `~user` and `%(prefix)/` expanded
  (`safe::Interpolation`; `%(prefix)/` is the installed git's prefix), and a
  relative value warned about (`safe.directory '<value>' not absolute`) and
  skipped. A refusal is `DiscoverError::DubiousOwnership`, git's
  `detected dubious ownership in repository at '<path>'` with its advice and the
  path quoted for a shell as git quotes it (`safe::shell_word`); a `~user` that
  names no one is `failed to expand user dir in`. `:(optional)` before a value
  takes it only if the path exists, and skips it without a word otherwise; a
  value is resolved whole before a trailing `/*` is looked at, so a link named
  `*` is followed. A `GIT_DIR` is not checked, as in git.
  `safe.bareRepository=explicit` refuses a bare repository the search found
  (`cannot use bare repository '<path>' (safe.bareRepository is 'explicit')`)
  unless it is a work tree's `.git`, or below `.git/worktrees/` or
  `.git/modules/` (`safe::bare_allowed`); a value other than `all` or `explicit`
  is refused with git's message. `GIT_TEST_ASSUME_DIFFERENT_OWNER`, git's test
  knob, is honoured as git honours it. Both checks come where git makes them:
  after a gitfile is read and before the repository's format is.
  `grft_repo::report` prints warnings and a failure as `Discovery::report` does,
  and `Warning::level` says which warnings git prints as `error:`. On Windows,
  `HOME` and `GIT_CONFIG_SYSTEM` are taken with `/` for `\`, as Git for Windows
  prints the config file names derived from them (`GIT_CONFIG_GLOBAL` and
  `XDG_CONFIG_HOME` are kept as given), and a `safe.directory` value is taken
  with its `..` collapsed by text when the collapsed path exists, as Windows
  opens it; one that does not exist collapsed (a `*` at the end, a missing last
  part) is resolved step by step, where a missing directory takes nothing.
- `grft_core::install`: `system_config` and `runtime_prefix` ask the git
  `GRFT_GIT` names for its system config file (`git var GIT_CONFIG_SYSTEM`) and
  its runtime prefix, which grft has none of its own to take them from. Without
  `GRFT_GIT` grft reads `PLATFORM_SYSTEM_CONFIG` (`/etc/gitconfig` on Unix, none
  on Windows) unless `GIT_CONFIG_SYSTEM` or `GIT_CONFIG_NOSYSTEM` says
  otherwise; with a `GRFT_GIT` it cannot use, a command that would read the
  installed git's system file fails as `--exec-path` does, and a git that cannot
  answer (one older than 2.42) is named with that requirement
  (`ExecPathError::SystemConfigQuery`); one that dies with a message of its own
  (a bad system file, exit status 128) is heard once, as
  `ExecPathError::SystemConfigDied`, which `already_reported` says needs no line
  of grft's. git is asked with `GIT_DIR` naming a path that cannot exist, so no
  repository around it is read; a grft run with `GRFT_FINDING_EXEC_PATH` set
  asks for no system file rather than failing, so only `--exec-path` refuses for
  it.
- `include.path` and `includeIf.<condition>.path` in every config git reads,
  before setup, for `safe.*` and after setup (`grft_repo::include`): an included
  file's entries come in place, in the including file's scope; its path has `~`,
  `~user` and `%(prefix)/` expanded and is relative to the including file (one
  from the command line must be absolute:
  `relative config includes must come from files`); a missing file is skipped,
  at any depth, a directory warned about and refused at the including line, a
  file that cannot be opened is fatal, and more than `MAX_INCLUDE_DEPTH` files
  deep is git's `exceeded maximum include depth (10) while including ...`, which
  also ends a cycle. The conditions are git's: `gitdir:` and `gitdir/i:` (the
  git dir as git holds it and its real path), `worktree:` and `worktree/i:` (the
  work tree's real path), `onbranch:` (the branch `HEAD` resolves to through
  loose symbolic refs, as many as git follows; never matching in a reftable
  repository until grft reads reftable), each needing a repository and so false
  before setup and for `safe.*`, and `hasconfig:remote.*.url:`, against the
  remote URLs of every source being read, a file an `includeIf` brings in then
  refused if it holds one (the first pass prints what reading prints, again, as
  git's does). Patterns are matched by `grft_config::wildmatch`, git's glob for
  paths (`*`, `?`, sets with classes, `**` across components, case folding),
  with `~`, `~/` (the real path of `HOME`; a `HOME` with no real path is fatal,
  as in git, and none leaves the pattern as written) and `~user`, `~user/` (that
  user's home as the system gives it; one that cannot be found leaves the
  pattern as written), `./` (the including file's directory, taken literally), a
  leading `**/` and a trailing `**` added as git adds them. A `./` condition
  from the command line is an error that takes the condition for true, except
  `worktree:` in a bare repository, which is false. The condition is read for
  every key of an `includeIf` section, not only `path`. The repository's format,
  and whether it has a work tree, are still read from its config file alone, as
  git reads them.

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

[Unreleased]: https://github.com/kryptic-sh/grft/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/kryptic-sh/grft/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/kryptic-sh/grft/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kryptic-sh/grft/releases/tag/v0.1.0
