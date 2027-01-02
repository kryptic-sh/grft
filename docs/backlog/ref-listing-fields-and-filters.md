# `for-each-ref` lacks some fields and most filters

2027-01-02

Probed against git 2.56.1. The fields read from the ref and its object are done,
in `grft-command`'s `ref_format`, which `branch` and `tag` are to share. This
stays ahead of them in the [write path](../plan/write-path.md).

- **Fields refused:** `upstream`, `push`, `ahead-behind`, `is-base`, `raw`,
  `trailers` (and `contents:trailers`), the `mailmap` forms, `objectsize:disk`,
  `deltabase`, `worktreepath`, `signature`, `describe`, `flag`, the layout ones
  (`align`, `if`, `then`, `else`, `end`, `color`), the `-local`, `format:` and
  `auto:` date modes, and `human` unless `TZ` names UTC. git's own message for a
  bad argument to one of these is not given.
- **Sort keys refused:** `version:refname` (`v:refname`), and `version:` before
  any other field.
- **Options refused:** `--points-at`, `--merged`, `--no-merged`, `--contains`,
  `--no-contains`, `--exclude`, `--stdin`, `--ignore-case`, `--omit-empty`,
  `--include-root-refs`, `--start-after` and the quoting ones (`--shell`,
  `--perl`, `--python`, `--tcl`).
- **`core.warnAmbiguousRefs`** is not read: `%(refname:short)` is always the
  strict form, where git with it `false` prints a shorter name.
- **A tag that declares the wrong type** for an object git has already seen as
  another type: with a commit shown first and a later tag calling it a tree, git
  prints the commit's line, then `error: object X is a commit, not a tree`,
  `error: bad tag pointer to X in T` and
  `fatal: parse_object_buffer failed on T for <ref>`, and exits 128; with the
  tag read first, the commit's ref fails instead. `%(objecttype)` alone never
  triggers it. grft checks the type only when it follows the tag.
- **A damaged blob or tree** passes for `%(subject)`, `%(*refname)`, or
  `%(*subject)` through a tag, since grft reads only its header. git says what
  is wrong (`error: corrupt loose object '<oid>'`, or an `inflate` error for a
  packed one), then `fatal: missing object <oid> for <ref>`, and exits 128.
- **Damaged and misnamed commits and tags:** a damaged loose one exits 128 with
  the object store's text (`fatal: truncated object: …`) in place of those two
  lines; for a tag in the middle of a chain git's second line is
  `fatal: loose object <oid> (stored in <path>) is corrupt`. One stored under
  the wrong name is refused; git shows it where a ref names it or it is a tag's
  final target, and only in the middle of a chain says
  `error: hash mismatch <oid>` and `fatal: bad tag`.
