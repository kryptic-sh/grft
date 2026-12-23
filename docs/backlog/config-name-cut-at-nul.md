# A config name cut at a NUL is not found by the settings check

2026-12-22

git 2.56.1's cached lookups add a name cut at a NUL to a lowercased key already
set. With `\0` a real NUL: after `[core] editor = vim` (in the same file or an
earlier one), `[core "Editor\0"]y = nano` makes `git var GIT_EDITOR` print
`nano`; alone it leaves the default, and before `editor = vim` it prints `vim`.
With no value (`y`) after it, `git var`, `rev-parse --git-dir` and `status` fail
with `missing value for 'core.editor'`. `git config --get-all core.editor`
prints only `vim`, and `--list` shows `core.Editor`.

`ConfigFile::get` agrees with `config --get`, but the repository settings check
(`Reader::finish` in `grft-repo/src/settings.rs`) matches names exactly, so by
reading the code grft accepts the repository git refuses (not run). Presumably
git normalises a name to find an existing key but stores a new one as written
(git's source not checked).
