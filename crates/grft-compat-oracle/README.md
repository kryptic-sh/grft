# grft-compat-oracle

Runs the same git commands with grft and with real git and compares what each
does, for git-compatibility regression testing, as `tmxr-compat-oracle` does for
tmxr against tmux. Workspace-only (`publish = false`).

Each case builds a fixture with real git, then for each side puts a fresh copy
of it at the same path and runs the case's commands. After each command it
compares stdout, stderr and the exit status byte for byte, and the state left
behind: refs, reflogs, every object by content, the index, the config file,
`fsck --strict`, and the files outside `.git`. The state is read with real git
on both sides, so grft is never trusted to describe its own output.

## Running

Name git by its absolute path, after checking it is the release the corpus is
measured against (a `git` found on `PATH` may be grft installed as `git`):

```sh
/usr/bin/git --version   # git version 2.56.1
cargo build -p grft
GIT_BIN=/usr/bin/git cargo test -p grft-compat-oracle -- --nocapture
```

`GIT_BIN` names the git to compare against; without it the oracle checks grft
alone against the values cases pin, and skips the rest. The corpus is measured
against git 2.56.1: another version differs for its own reasons. `GRFT_BIN`
names the grft under test (default: the workspace's debug build). Both must be
absolute paths, and a relative one is refused, so neither `PATH` nor the
directory a command runs in decides which program runs. With
`ORACLE_REQUIRE_GIT` set, as CI sets it, a missing git fails instead of
skipping. CI runs it on Linux, macOS and Windows; on Windows the git is Git for
Windows' build of 2.56.1, which reports `2.56.1.windows.1`.

`git_matches_itself` runs every case with git on both sides, and must pass: a
difference there is the oracle's own (a leaking environment, output that is not
deterministic), not grft's.

Both sides run with `HOME` in the sandbox, no system config, discovery stopped
at the sandbox, fixed author and committer names, emails and dates (so object
IDs match), `TZ=UTC`, `LC_ALL=C`, `cat` as the pager, `:` as the editor, no
terminal prompts, and every other `GIT_*` and `GRFT_*` variable removed. With a
git given, both sides also get `GRFT_GIT` set to its absolute path: grft takes
the exec path it reports (`--exec-path`) from that git, never from one found on
`PATH`, and git ignores the variable.

## Adding a case

Cases live in `corpus/*.toml`; every file but `known_divergences.toml` must
match git.

```toml
[[cases]]
name = "cat_file_pretty_prints_a_commit"
formats = ["sha1", "sha256"]      # default: both, each from its own fixture
setup = [                         # real git, in the work directory
  "init -q",                      # arguments after `git`; must succeed
  { write = "a.txt", content = "hello\n" },
  "add a.txt",
  "commit -q -m first",
]
run = "cat-file -p HEAD"          # or several: ["rev-parse HEAD", "log"]
cwd = "dir/sub"                   # where `run` runs, relative to the work
                                  # directory; default: the work directory
stdin = ""                        # default: closed
env = { GIT_TRACE = "0" }         # over the oracle's own, for setup too
run_env = { GIT_TEST_ASSUME_DIFFERENT_OWNER = "1" } # over env, for `run` only
checks = ["stdout", "stderr", "status", "repo"] # default: all four
platforms = ["unix"]              # default: everywhere; else skipped
expect_status = 0                 # pinned for the last command, both sides
expect_stdout = "..."
expect_stderr = ""
```

Command lines split as a shell would split them, quotes and backslashes
included, with nothing expanded but `{work}`. Setup always runs in the work
directory; `cwd` moves only the commands under test, and must exist once setup
is done. In `env` and `run_env` values and in the words of `setup` and `run`
command lines, `{work}` stands for the work directory's absolute path, which
differs from run to run (`GIT_CEILING_DIRECTORIES = "{work}/a"`,
`"-c safe.directory={work}/r rev-parse"`). `run_env` is for what would stop git
in setup or when it reads the state back: `GIT_CONFIG_PARAMETERS` it cannot
parse, or `GIT_TEST_ASSUME_DIFFERENT_OWNER`, git's test knob (which grft honours
too) that makes every repository the search finds someone else's, so the
`safe.directory` rules can be compared by one user. The home directory is
`../home` from the work directory, so `{ write = "../home/.gitconfig" }` writes
the global config file; a case that reads a system file sets
`GIT_CONFIG_NOSYSTEM = "0"` and names it in `GIT_CONFIG_SYSTEM`.

A case whose setup needs what only some platforms have (Unix links or
permissions; on Windows `git apply` makes a link a plain file, and `chmod` does
nothing) names them in `platforms` (`"unix"`, `"windows"`), and is skipped
elsewhere with that reason.

## Command inventory

```sh
GIT_BIN=/usr/bin/git cargo run -p grft-compat-oracle --bin inventory
```

prints, as Markdown, every command git lists (`git --list-cmds=main`) with its
category, how many corpus cases run it and how many of those are still known
divergences, and how many of its long options a matching case passes. CI puts it
in the `linux` job's summary. The options come from each builtin's shell
completion list, which leaves out short options and the revision and diff
options shared between commands, so that count is a floor; builtins that do not
use git's option parser have no list and are named in the report.

## Known divergences

`corpus/known_divergences.toml` holds cases grft does not match yet, each with a
`note` saying why. They run and are reported, never failing; move one to its
corpus file once it matches.
