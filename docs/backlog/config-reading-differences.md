# `config` reads some things differently from git

2027-01-02

Each was seen by running git 2.56.1 and grft side by side; each needs a corpus
case and a fix.

- **`GIT_CONFIG`:** git's `config` reads the file it names, as with `-f`. grft
  ignores it and reads the usual files. `-f` overrides it; with `--local`,
  `--global`, `--system`, `--worktree` or `--blob` git refuses:
  `only one config file at a time`, exit 129.
- **`GIT_CONFIG_SYSTEM` that climbs out of the directory:** git keeps `./../sys`
  and `x/../../sys` as written in messages and `--show-origin`; grft says
  `../sys`. With `./x/../../sys` git ends up reading no file, and grft reads
  `../sys`.
- **A bad line in a listed file:** `config -f <file> --list` in git prints the
  entries before the line, then dies. grft prints only the error.
- **A bad typed value from a blob:** `config --blob <blob> --type=color --get`
  on a key with no value prints two `error:` lines, an empty line on stdout and
  exits 0 in git. grft adds `fatal: error processing config file(s)` and
  exits 128.
- **A `~` that names no home in `core.attributesfile` or `core.excludesfile`:**
  git stops in every command that reads the `core` settings. grft does in
  `hash-object` only.
