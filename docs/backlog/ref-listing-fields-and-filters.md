# `for-each-ref` lacks most fields and filters

2027-01-02

Probed against git 2.56.1. `branch` and `tag` list refs with the same fields,
sort keys and filters, so this belongs in a library module they can share, and
comes before them in the [write path](../plan/write-path.md).

- **Fields:** only `refname` (with `short`, `strip` and `lstrip`), `objecttype`,
  `objectname`, `objectsize`, `symref` and `HEAD` work. Missing are the commit
  and tag fields (author, committer, tagger, creator, subject, body, contents,
  trailers), `*` for a tag's target, `upstream` and `push`, `ahead-behind`,
  `raw`, the object header ones (`tree`, `parent`, `object`, `type`, `tag`),
  `refname:rstrip`, `symref:strip`, `objectsize:disk`, `deltabase`,
  `worktreepath`, `is-base`, `signature`, and the layout ones (`align`, `if`,
  `color`). `--sort` lacks them too, and `version:refname`.
- **A missing field reads as a wrong one:** grft says
  `fatal: unknown field name: authorname`, git's message for a field that does
  not exist, where it should say that it is not implemented.
- **Options:** `--points-at`, `--merged`, `--no-merged`, `--contains`,
  `--no-contains`, `--exclude`, `--stdin`, `--ignore-case`, `--omit-empty`,
  `--include-root-refs`, `--start-after` and the quoting ones (`--shell`,
  `--perl`, `--python`, `--tcl`) are refused as not implemented.
