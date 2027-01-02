# `log`, `show` and `rev-list` lack formats and options

2027-01-02

Probed against git 2.56.1.

- **Wrong output, silently:** a `--format` placeholder grft lacks is printed as
  typed, and the command exits 0. Missing are the mailmap and local-part names
  (`%aN`, `%aE`, `%al`, `%aL` and the committer's), the date forms `%aD`, `%ar`,
  `%as`, `%ah` and the committer's, `%S`, `%e`, `%f`, `%m`, `%N`, the reflog
  (`%gd` and its kin) and signature (`%G?` and its kin) ones, `%C(...)` and the
  short colours, padding and wrapping (`%<(n)`, `%>(n)`, `%w(...)`),
  `%(trailers)`, `%(describe)`, `%(decorate)`, and the `+`, `-` and space
  modifiers. Until each works, grft should refuse it rather than print it.
- **Refused as unknown, with git's own error:** `log` does not take `-s`, and
  neither `log` nor `show` takes `--no-walk`, `--reflog`, `-i` or `--encoding`;
  `rev-list` prints its usage for `--no-walk`, `--left-only`, `--cherry-pick`,
  `--reflog`, `--timestamp`, `--no-commit-header` and `--date`. What is not
  built should say so.
- **Paths:** `log HEAD a` and `rev-list HEAD a` call `a` an ambiguous argument;
  git takes an existing path without `--`. Limiting by path needs tree
  comparison, which the diff phase brings.
