# 04 — Read path

Reading a repository, which every other command stands on. Nothing here writes
to the repository.

## First

`git version` and `git --exec-path` answered as git answers them, so git's own
`t/` suite can start its scripts against grft ([the oracle](../../crates/grft-compat-oracle/README.md)).
`--exec-path` reports the installed git's exec path, as decided in
[01](01-overview.md), and the `t/` runner follows.

## Library

- **Repository discovery:** `.git` directories and files, `GIT_DIR`,
  `GIT_WORK_TREE`, `GIT_CEILING_DIRECTORIES`, bare repositories, worktrees'
  `commondir`, and the `safe.directory` ownership check.
- **Config reading:** system, global, local, worktree and command-line scopes,
  `include` and `includeIf`, value types (bool, int with suffixes, color, path),
  and `extensions.*`, refusing a repository whose extensions are unknown as git
  does.
- **Object IDs and hashing:** SHA-1 (with collision detection, as git uses) and
  SHA-256; abbreviation and disambiguation.
- **Objects:** parsing blobs, trees, commits and tags, strictly enough to give
  git's errors on malformed ones.
- **Object database:** loose objects, packfiles with `.idx` v1/v2, delta
  resolution (`OFS_DELTA`, `REF_DELTA`), multi-pack-index, alternates, and the
  commit-graph as an accelerator.
- **Refs:** loose refs, `packed-refs`, symbolic refs, `HEAD` and the
  pseudo-refs, reflogs, and the reftable backend.
- **Revisions:** the full `gitrevisions` syntax (`HEAD~2^2`, `@{upstream}`,
  `:/message`, `<rev>:<path>`, ranges) and history walking with its ordering
  options.

## Slices

In build order, each one coder brief and one review, each ending with its corpus
cases matching git in both object formats:

1. **`--exec-path` and the `t/` runner.** `git --exec-path` (and
   `GIT_EXEC_PATH`) answered as decided in [01](01-overview.md): without
   `GIT_EXEC_PATH`, grft asks the real git named by `GRFT_GIT`, an absolute
   path, and never searches `PATH`, where it may find itself installed as `git`.
   Then the CI job that runs git's `t/` suite against grft installed as `git`
   and reports pass counts per script.
2. **Object IDs and hashing** (`grft-hash`): an ID type carrying its algorithm,
   hex parsing and formatting, SHA-1 with collision detection (`sha1-checked`)
   and SHA-256 (`sha2`). Unit tests against IDs git computes; no command yet.
3. **Repository discovery and the config it needs**: finding `.git` (directory
   or gitfile), `GIT_DIR`, `GIT_WORK_TREE`, `GIT_CEILING_DIRECTORIES`, bare
   repositories, `safe.directory`; reading the local config far enough for
   `core.repositoryformatversion` and `extensions.objectFormat`, refusing
   unknown extensions. Command: `rev-parse` for the repository questions
   (`--git-dir`, `--show-toplevel`, `--is-bare-repository`, ...).
4. **Objects and loose storage** (`grft-object`, `grft-odb`): parsing blobs,
   trees, commits and tags strictly; reading loose objects (`flate2` on
   `zlib-rs`). Command: `cat-file` (`-t`, `-s`, `-e`, `-p`, `<type>`), with fuzz
   targets for the object parsers.
5. **Packs**: `.pack` and `.idx` v1/v2, `OFS_DELTA` and `REF_DELTA`, then
   `verify-pack` and `count-objects`. Fuzz targets for pack and index parsing.
6. **Refs**: loose refs, `packed-refs`, symbolic refs, `HEAD` and the
   pseudo-refs, reflogs. Commands: `show-ref`, `for-each-ref`, `symbolic-ref`
   (reading), `rev-parse` for refs.
7. **Revisions**: the `gitrevisions` syntax (`~`, `^`, `@{...}`, `:/`,
   `<rev>:<path>`, ranges), with `rev-parse` covering it, and `ls-tree`.
8. **History**: walking with its orderings, then `rev-list`, `log` and its
   formats, `show`, `merge-base`, `name-rev`, `describe`.
9. **The rest of reading**: the full config (scopes, `include`, `includeIf`,
   value types) and `config --get` / `--list`; reftable; multi-pack-index;
   alternates; the commit-graph.

## Commands

`cat-file`, `rev-parse`, `show-ref`, `for-each-ref`, `ls-tree`, `rev-list`,
`log` (its formats and the common options), `show`, `merge-base`, `name-rev`,
`describe`, `config --get` and `--list`, `verify-pack`, `count-objects`.

## Done when

Each command above matches git across the corpus in both object formats, with
fuzz targets for the object, pack, index and ref parsers.
