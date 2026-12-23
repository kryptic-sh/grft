# 04 — Read path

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

Slices 1 to 5 have shipped (`--exec-path` and the `t/` runner, object IDs and
hashing, config file syntax, discovery and `rev-parse`, `safe.directory`); the
rest keep their numbers. What `rev-parse` still refuses of slice 4 is in
[the unimplemented options](../backlog/unimplemented-options.md). In build
order, each one coder brief and one review, each ending with its corpus cases
matching git in both object formats:

6. **Objects and loose storage** (`grft-object`, `grft-odb`): parsing blobs,
   trees, commits and tags strictly; reading loose objects (`flate2` on
   `zlib-rs`). Command: `cat-file` (`-t`, `-s`, `-e`, `-p`, `<type>`), with fuzz
   targets for the object parsers. `grft-hash` gains what this needs:
   `io::Write` for `Hasher` (streaming a file or a loose object) and an object
   type for `hash_object`, which takes the type as bytes. The crate is
   published, so additions are compatible but changing that type is breaking and
   needs a minor bump.
7. **Packs**: `.pack` and `.idx` v1/v2, `OFS_DELTA` and `REF_DELTA`, then
   `verify-pack` and `count-objects`. Fuzz targets for pack and index parsing.
8. **Refs**: loose refs, `packed-refs`, symbolic refs, `HEAD` and the
   pseudo-refs, reflogs. Commands: `show-ref`, `for-each-ref`, `symbolic-ref`
   (reading), `rev-parse` for refs.
9. **Revisions**: the `gitrevisions` syntax (`~`, `^`, `@{...}`, `:/`,
   `<rev>:<path>`, ranges), with `rev-parse` covering it, and `ls-tree`. Short
   IDs need a form of their own in `grft-hash`. git 2.56.1 also resolves a SHA-1
   ID of 41 up to 64 digits whose extra digits are zeros (65 digits is "Not a
   valid object name"), and refuses other extra digits; a SHA-256 ID takes no
   padding. Match that in the lookup (likely git's short-ID path);
   `ObjectId::from_hex` stays strict, as git's full-ID parser is.
10. **History**: walking with its orderings, then `rev-list`, `log` and its
    formats, `show`, `merge-base`, `name-rev`, `describe`.
11. **The rest of reading**: the rest of the config (the typed value helpers
    `config` needs, colour and path among them) and `config --get` / `--list`;
    reftable; multi-pack-index; alternates; the commit-graph. `config --get`
    must print git's `key does not contain a section: ...` or `invalid key: ...`
    (exit 1), so `grft-config`'s lookup-key validation, which turns such a key
    into "no match", becomes public. The reftable reader also makes
    `includeIf.onbranch` read a reftable repository's branch (its `HEAD` file
    only says `.invalid`); the corpus case is in `known_divergences.toml`.

## Commands

`cat-file`, `rev-parse`, `show-ref`, `for-each-ref`, `ls-tree`, `rev-list`,
`log` (its formats and the common options), `show`, `merge-base`, `name-rev`,
`describe`, `config --get` and `--list`, `verify-pack`, `count-objects`.

## Done when

Each command above matches git across the corpus in both object formats, with
fuzz targets for the object, pack, index and ref parsers.
