# A broken ref stops commands that git carries on with

2027-01-02

Probed against git 2.56.1 in a repository whose `HEAD` is fine.

- **A loose ref that holds garbage** (`.git/refs/heads/x` with `bad`): git's
  `for-each-ref` prints `warning: ignoring broken ref refs/heads/x` and lists
  the others, and `log --format=%d` leaves it out without a word. Both die in
  grft with `fatal: a sha1 object ID is 40 hex digits, not 3`. With `log --all`
  git dies too, with `fatal: bad object refs/heads/x`.
- **A corrupt `packed-refs`:** git dies in every command that resolves a
  revision or lists refs, with
  `fatal: unexpected line in .git/packed-refs: <line>`. grft prints the commit
  for `log -1`, calls `HEAD` an ambiguous argument in `rev-list HEAD`, and has a
  message of its own where it lists refs.

Listing refs needs a form that gives the broken ones as such, so that each
command can warn, skip or fail as git does.
