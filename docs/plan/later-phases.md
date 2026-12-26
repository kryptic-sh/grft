# Later phases

Outlined, not yet planned in detail. The order follows the consumers
([overview](../overview.md#consumers)): after the CLI's read and write paths,
what krypt and hjkl need (network clone and fetch, checkout, status, diff,
blame, stash) comes before the rest. Each gets its own file, added to the
[list](README.md) in build order, when the one before it is under way; this file
is deleted once all of them have.

- **Diff:** tree and blob diffs (Myers, patience, histogram), rename and copy
  detection, every output format, `diff`, `diff-tree`, `diff-index`,
  `diff-files`, `apply`, `format-patch`, `am`.
- **Merging:** the `ort` strategy, conflict output, rerere, `merge`,
  `cherry-pick`, `revert`, `rebase` (including interactive), `stash`.
- **Network:** pack protocol v0/v1/v2, the file, ssh, git and smart HTTP
  transports, credential helpers, pack negotiation and generation, `fetch`,
  `pull`, `push`, `clone`, `ls-remote`, the server side (`upload-pack`,
  `receive-pack`), shallow and partial clones, bundles.
- **Maintenance:** `gc`, `repack`, `prune`, `fsck`, `maintenance`, commit-graph
  and multi-pack-index writing.
- **Everything else** in the command inventory
  ([the oracle](../../crates/grft-compat-oracle/README.md)): submodules,
  worktrees, sparse checkout, notes, bisect, blame, grep, archive, filters and
  attributes, and the remaining plumbing. Also dispatch by `git-<command>`
  names, external `git-<name>` programs and aliases
  ([architecture](../architecture.md#command-dispatch)).
