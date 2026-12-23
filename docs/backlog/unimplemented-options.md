# Options git has that grft refuses

2026-11-28

All of these answer "not implemented", or are not read. The revision options
`rev-parse` refuses come with the revisions slice of
[the read path](../plan/04-read-path.md).

- `--exec-path=<dir>`, git's global option that sets the exec path for the
  command that follows.
- git's other global options, listed in `is_known_global_option`
  (`grft-command`): `--html-path`, `--man-path`, `--info-path`, paging,
  `--no-replace-objects`, `--no-lazy-fetch`, `--no-optional-locks`,
  `--no-advice`, `--namespace`, `--config-env`, `--list-cmds`, `--shallow-file`,
  `--attr-source` and the pathspec flags.
- `-c` for an unknown command: git reads it to look up aliases, and grft looks
  up none.
- `rev-parse --local-env-vars`, `--sq-quote` and `--parseopt`, which git answers
  before setup.
- `rev-parse`'s repository questions `--git-path`, `--path-format`,
  `--resolve-git-dir`, `--show-superproject-working-tree` and
  `--shared-index-path`.
- `version --build-options`. git's `t/` test-lib reads the default hash from it,
  so the `t-suite` job in `ci.yml` sets `GIT_TEST_DEFAULT_HASH=sha1`; drop that
  once the option matches git.
