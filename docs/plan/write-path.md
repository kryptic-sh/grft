# Write path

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

## Slices

In build order. Each is one coder brief and one review, and ends with its corpus
cases matching git in both object formats and with the
[snapshot](#the-oracles-snapshot) section for what it writes. One that turns out
too big for a single review is split.

1. **Loose object writing** (done; what it refuses is in the
   [backlog](../backlog/hash-object-refusals.md))**:** `hash-object` (`-w`,
   `-t`, `--stdin`, `--stdin-paths`, `--literally`, `--path` without filters).
   Objects are compared by content, since `zlib-rs` and git's zlib compress
   differently. A blob over `core.bigFileThreshold` goes into a pack in git;
   that waits for slice 12.
2. **Config writing:** set, unset, add, replace, and renaming and removing a
   section, keeping the rest of the file's bytes as git keeps them. It comes
   before `init`, which writes a config file.
3. **`init`:** bare or not, `--object-format`, `-b`, `--separate-git-dir`,
   `--shared`, templates, and running it again on an existing repository, all
   with the files backend. git copies its template directory, hook samples
   included. Those samples are GPL, so grft cannot ship them: it reads the
   directory git's rules name, and what it does when none is named is settled
   with the [install prefix](../backlog/install-prefix.md).
4. **Ref transactions, files backend:** lock files, atomic updates, reflog
   entries, deleting from `packed-refs`. Commands: `update-ref` (`--stdin`
   included) and writing with `symbolic-ref`. Also running hooks, since a
   transaction runs `reference-transaction`.
5. **Ref transactions, reftable backend:** writing and compacting tables, and
   `init --ref-format=reftable`, which writes its first table.
6. **The index:** `grft-index`, reading and writing versions 2 to 4 and the
   extensions, with a fuzz target; stat data and racy entries, which refreshing
   and writing it need; the `post-index-change` hook. Commands: `ls-files` for
   what the index holds, `update-index`, `write-tree`, `read-tree` without
   merging.
7. **Commits, tags and branches:** `commit-tree`, `tag` and `branch`, with the
   editor and the message cleanup modes that `tag -a` and
   `branch --edit-description` use. Their listings need the
   [fields and filters](../backlog/ref-listing-fields-and-filters.md) that
   `for-each-ref` lacks.
8. **The work-tree scan:** ignore rules, pathspecs, the untracked cache.
   Commands: `add`, `rm`, `mv`, `check-ignore`, and the `ls-files` options that
   scan (`--others` and its excludes) or take a pathspec.
9. **`status`:** the long, short and porcelain formats. git detects renames here
   by default, so this needs the rename detection of the diff phase.
10. **`commit`**, with its message sources and hooks. Its summary prints a line
    count and renames, so it needs the line diff too.
11. **Moving the work tree:** `reset`, `checkout`, `switch` and `restore`,
    without merging, with the `post-checkout` hook.
12. **Writing packs** with their indexes. The commands above write one only for
    a blob over `core.bigFileThreshold`: `hash-object -w` and everything that
    stages a file (`add`, `update-index`, `commit -a`). Its cases are theirs.

Slices 9 and 10 wait for the part of the diff phase that they use (tree and blob
comparison, a line diff, rename detection). That part gets its own plan file
before slice 9 starts.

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
