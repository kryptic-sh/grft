# Decide whether to cap the reads config includes make

2026-11-28

A config file that includes the next one k times, ten deep
(`MAX_INCLUDE_DEPTH`), makes k^10 reads, in git as in grft, so a hostile
repository's config can make both very slow. AGENTS.md has untrusted input never
cause a hang, and puts compatibility with git first.

Options:

- Cap the total reads: a hostile config is an error, and grft differs from git
  on one past the cap.
- Keep git's behaviour, and record it in [the overview](../overview.md) as a
  known limit.
