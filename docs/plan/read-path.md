# Read path

Reading a repository, which every other command stands on. Nothing here writes
to the repository.

## Library

- **Objects:** parsing blobs, trees, commits and tags, strictly enough to give
  git's errors on malformed ones.
- **Object database:** loose objects, packfiles with `.idx` v1/v2, delta
  resolution (`OFS_DELTA`, `REF_DELTA`), multi-pack-index, alternates, and the
  commit-graph as an accelerator.
- **Refs:** loose refs, `packed-refs`, symbolic refs, `HEAD` and the
  pseudo-refs, reflogs, and the reftable backend.
- **Revisions:** the full `gitrevisions` syntax (`HEAD~2^2`, `@{upstream}`,
  `:/message`, `<rev>:<path>`, ranges), abbreviation and disambiguation of
  object IDs, and history walking with its ordering options.

## Slices

Slices 1 to 10, plus `config --get` / `--list` with typed value helpers
(slice 11a) and alternates, multi-pack-index, and commit-graph reading
(slice 11b), have shipped; only reftable (slice 11c) remains. What
`rev-parse` still refuses of slice 4 is in
[the unimplemented options](../backlog/unimplemented-options.md).

11c. **Reftable** (parked on `wip/reftable-reader`, see
     [the backlog entry](../backlog/reftable-reader-parked.md)): reftable
     binary reader, `RefStore` integration, and `includeIf.onbranch` reading a
     reftable repository's branch (its `HEAD` file only says `.invalid`; the
     corpus case is in `known_divergences.toml`).

## Commands

`cat-file`, `rev-parse`, `show-ref`, `for-each-ref`, `ls-tree`, `rev-list`,
`log` (its formats and the common options), `show`, `merge-base`, `name-rev`,
`describe`, `config --get` and `--list`, `verify-pack`, `count-objects`.

## Done when

Each command above matches git across the corpus in both object formats, with
fuzz targets for the object, pack, index and ref parsers.
