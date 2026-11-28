# Backlog

Work raised and not finished, decisions still open, and gaps in what has been
verified. Delete an entry when it ships; `git log` keeps the history.

## Decisions for the owner

- **Which git version is the compatibility target**, and how it is pinned for
  tests (a vendored git.git checkout at a tag, or the system git in CI).
- **How compatibility is proven:** run git's own `t/` suite against `grft`
  installed as `git`, compare `grft` with real git command by command (a
  differential oracle, as tmxr does with `tmxr-compat-oracle`), or both.
- **What to build first.** A read-only slice (open a repository, read loose and
  packed objects, resolve refs, `cat-file`, `rev-parse`, `log`) is the usual
  start, since every other command stands on it.
- **SHA-256 object format** from the start, or SHA-1 first.
- **Whether to reuse gitoxide crates** for any part (hashing, pack decoding,
  config parsing) or build everything in-house like the other kryptic-sh
  projects.

## Not set up yet

- **No remote.** The repo exists only locally; `kryptic-sh/grft` has not been
  created on GitHub.
- **No CI**, no README, no changelog: each waits for the first real change.
