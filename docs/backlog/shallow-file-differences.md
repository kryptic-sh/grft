# A broken shallow file is not refused exactly where git refuses it

2027-01-02

Probed against git 2.56.1 with hand-written files that no git writes.

- **A listed ID that names a tree, a blob or a tag:** git takes the object for a
  commit from then on, and a command that then reads it as what it is fails
  (`error: object <oid> is a commit, not a tree`). grft passes the ID over.
- **Output before the failure:** with a malformed file, `git rev-parse a...b`
  prints both sides and then dies on the file, where grft prints neither.
- **Which failure comes first:** where a command line is wrong in some other way
  too (`log --bogus`, `merge-base HEAD nope`), git reports the file and grft the
  command line.
- **A malformed file and a later argument that does not resolve**
  (`rev-list HEAD:<dir> nope`): git stops at the file while it takes the first
  argument; grft reports `nope`.
- **Arguments that name no commit through a peel or a range**
  (`rev-list <tag of a blob>^{}`, `rev-list --remotes <blob tag>..<tree tag>`):
  git exits 0 without reading a malformed file; grft dies on it.
