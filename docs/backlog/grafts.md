# The grafts file is not read

2027-01-02

git reads `info/grafts` in the common dir, or the file `GIT_GRAFT_FILE` names:
each line is a commit and the parents it is to have instead of its own. The file
is deprecated, and git says so when it reads one. grft ignores it, so history
follows the parents the commits name.

The parents readers see come from one place, `Odb` (`store/history.rs` in
`grft-odb`), where the shallow file is applied, so the grafts go there too.
`cat-file` and `--pretty=raw` show what the object says, and `Odb` already gives
them that. Whether git uses a commit-graph with grafts, what wins over what with
the shallow file, and how a malformed line is reported each need probing.
