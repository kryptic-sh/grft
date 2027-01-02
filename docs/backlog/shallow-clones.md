# History commands fail in a shallow clone

2027-01-02

The `shallow` file names the commits whose parents a shallow clone left out.
grft finds it (`Repository::is_shallow` in `grft-repo`), but nothing that reads
history uses it. A walk that lists one dies with `fatal: object <oid> not found`
where git treats it as having no parents; in a `clone --depth 6` of a longer
history, plain `log` fails, and CI systems check code out this way. A missing
parent of an excluded commit is passed over, but where the object is present all
the same, grft reads past the cut: after a full clone of 30 commits and
`fetch --depth 3`, `rev-list --count HEAD` is 3 in git and 30 in grft.

It takes the list from the file (bounded, with a fuzz target), and every reader
of a commit's parents using it: the walk, `<rev>~<n>` and `<rev>^<n>`, merge
bases, `describe`, `name-rev`, `%p`, `%P` and the `Merge:` line, and
`for-each-ref`'s `parent` and `numparent`. git does not use a commit-graph in a
shallow repository. The grafts file (`info/grafts`, deprecated) belongs here
too.
