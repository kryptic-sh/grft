# 04 — Read path

Reading a repository, which every other command stands on. Nothing here writes
to the repository.

## First

`git version` and `git --exec-path` answered as git answers them, so git's own
`t/` suite can start its scripts against grft ([03](03-compat-oracle.md)). The
exec path is where git's helper scripts live (`git-sh-setup`, the merge
strategies, ...); which one grft reports, git's or its own, is decided here.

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

## Commands

`cat-file`, `rev-parse`, `show-ref`, `for-each-ref`, `ls-tree`, `rev-list`,
`log` (its formats and the common options), `show`, `merge-base`, `name-rev`,
`describe`, `config --get` and `--list`, `verify-pack`, `count-objects`.

## Done when

Each command above matches git across the corpus in both object formats, with
fuzz targets for the object, pack, index and ref parsers.
