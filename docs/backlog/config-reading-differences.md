# `config` reads some things differently from git

2027-01-02

Each was seen by running git 2.56.1 and grft side by side; each needs a corpus
case and a fix.

- **`GIT_CONFIG`:** git's `config` reads the file it names, as with `-f`. grft
  ignores it and reads the usual files. `-f` overrides it; with `--local`,
  `--global`, `--system`, `--worktree` or `--blob` git refuses:
  `only one config file at a time`, exit 129.
- **A bad line in a listed file:** `config -f <file> --list` in git prints the
  entries before the line, then dies. grft prints only the error.
- **A bad typed value from a blob:** `config --blob <blob> --type=color --get`
  on a key with no value prints two `error:` lines, an empty line on stdout and
  exits 0 in git. grft adds `fatal: error processing config file(s)` and
  exits 128.
