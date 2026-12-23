# Give grft an install prefix and exec dir of its own

2026-11-28

grft has neither, so it takes them from an installed git named by `GRFT_GIT`:

- `--exec-path` reports that git's exec path ([why](../overview.md#decisions)).
- When `GRFT_GIT` is set and no variable decides the system config file, every
  command spawns `git var GIT_CONFIG_SYSTEM`, and `%(prefix)/` is asked of git
  too. A bad `GRFT_GIT` therefore fails every command, `--version` included.
- That query needs git 2.42 or later; an older git fails every command with a
  message saying so.

A prefix and exec dir of grft's own, with the helpers git's scripts use
(`git-sh-setup`, the merge strategies, `git-upload-pack`), end all of this.

Until then, one fix: with `GRFT_FINDING_EXEC_PATH` left in the environment,
`install::system_config` does not ask git and says nothing, so every command but
`--exec-path` reads `/etc/gitconfig` on Unix and no system file on Windows. It
should fail, as `--exec-path` does; `the_system_file_query_and_its_failures`
pins today's answer.
