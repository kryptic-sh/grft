# 05 — Write path

Creating repositories, objects, refs and the index, enough to make commits.

## Library

- Writing loose objects, and packs with their indexes.
- Ref transactions: atomic updates with locking, reflog entries, and both the
  files and reftable backends.
- The index: reading and writing every version and extension, and the work-tree
  scan that `status` needs (stat data, racy-git handling, untracked cache,
  `.gitignore` and `.git/info/exclude`).
- Config writing.
- Hooks, run where git runs them.

## Commands

`init`, `hash-object`, `update-index`, `write-tree`, `commit-tree`,
`update-ref`, `symbolic-ref`, `config` (set and unset), `add`, `rm`, `mv`,
`commit`, `status`, `tag`, `branch`, `reset`, `checkout` / `switch` / `restore`
(without merging).

## The oracle's snapshot

The snapshot compares refs, reflogs, objects by content, `ls-files --stage`, the
repository's `config` file, `fsck` and the files outside `.git`. Not compared:
index extensions and stat data, how refs are stored (loose or packed), the
contents of nested repositories' `.git` (submodules, a repository `init`ed in a
subdirectory), worktrees' private directories, and hooks. Each command that
writes one of them adds its section to `grft-compat-oracle`'s `snapshot`.

## Done when

These commands match git across the corpus, and git's `t/` suite has enough to
build its fixtures, so its pass counts become the measure going forward.
