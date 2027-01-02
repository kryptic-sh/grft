# Replaced objects are not followed

2027-01-02

git reads another object in the place of one that `refs/replace/<oid>` names, in
almost every command; grft ignores those refs, so `log`, `cat-file`, `show` and
`for-each-ref` print the original object without a word.

It belongs where objects are read (`grft-odb`, given the map from the refs), so
that every command follows it: type, size and content come from the replacement,
and the object ID shown stays the original's. The parents history sees are
already read in one place, `Odb` (`store/history.rs` in `grft-odb`).
`GIT_NO_REPLACE_OBJECTS`, `--no-replace-objects`, `core.useReplaceRefs` and
`GIT_REPLACE_REF_BASE` control it, `%(decorate)` marks a replaced commit, and
git does not use a commit-graph in a repository that has such refs. Each needs
probing against git 2.56.1 first.
