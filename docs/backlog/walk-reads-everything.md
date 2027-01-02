# A walk reads all of history before it prints

2027-01-02

`rev-list -n 1 HEAD` on a history of 40,380 commits takes about 270 ms in a
debug build with a commit-graph and 2,500 ms without, and under 10 ms in git
either way. That is about as long as listing everything: `grft-revision`
collects the whole set of commits, orders it, and only then applies `-n`.

git prints while it walks when the order allows it (the default order with
nothing excluded needs no lookahead). Doing the same means a walk that yields
commits one at a time, with the collecting form kept for the topological orders,
`--reverse` and ranges. It changes the library's API, so it is cheaper before a
release than after one.
