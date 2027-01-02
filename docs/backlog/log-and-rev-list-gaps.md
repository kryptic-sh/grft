# `log`, `show` and `rev-list` lack formats and options

2027-01-02

Probed against git 2.56.1.

- **Refused placeholders:** the mailmap names (`%aN`, `%aE`, `%aL` and the
  committer's), `%N`, the reflog (`%gd` and its kin) and signature (`%G?` and
  its kin) ones, padding and wrapping (`%<(n)`, `%>(n)`, `%w(...)`),
  `%(trailers)` and `%(describe)`. One that is built moves from
  `pretty/user_format/refused.rs` to `parse.rs`.
- **Local time:** `%ah`, `%ch` and `--date=human` are refused unless `TZ` names
  UTC, as grft reads no time zone data. It would take a TZif and POSIX `TZ`
  reader (with a fuzz target) and an answer for Windows. The `local` and
  `-local` date modes, `auto:` and `format:` are refused too.
- **Color:** grft prints none, so `%C(...)` and `%C(auto)` expand to nothing
  where git, on a terminal or with `color.ui=always`, writes codes. A negative
  `%<|(n)` is judged against `COLUMNS` or 80, never the terminal's width.
- **Names of formats:** `format.pretty` and `pretty.<name>` are not read, and an
  abbreviated name (`--pretty=one`) is `invalid --pretty format`.
- **Refused as unknown, with git's own error:** `log` does not take `-s`, and
  neither `log` nor `show` takes `--no-walk`, `--reflog`, `-i` or `--encoding`;
  `rev-list` prints its usage for `--no-walk`, `--left-only`, `--cherry-pick`,
  `--reflog`, `--timestamp`, `--no-commit-header` and `--date`. What is not
  built should say so.
- **Paths:** `log HEAD a` and `rev-list HEAD a` call `a` an ambiguous argument;
  git takes an existing path without `--`. Limiting by path needs tree
  comparison, which the diff phase brings.
