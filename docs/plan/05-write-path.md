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

## Done when

These commands match git across the corpus, and git's `t/` suite has enough to
build its fixtures, so its pass counts become the measure going forward.
