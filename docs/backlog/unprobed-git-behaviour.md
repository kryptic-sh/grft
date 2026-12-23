# Behaviour read from git's source or not probed

2026-11-28

Each needs a run against real git, then a corpus case where one can reach it.

- **Settings checked after setup.** The keys checked for `rev-parse <args>`
  (`REPOSITORY_KEYS`) and the `advice.*` names are what probing found; git may
  check keys nobody tried.
- **Config origins** `submodule-blob`, the named command line and the "other"
  wordings in `grft_config::Origin`: no command run reached them.
- **The config size cap.** Past `INT_MAX` characters git reads NULs; grft's
  `READ_LIMIT` behaviour is tested with a lowered limit, and its expected
  results come from reading git's source, not from running git on a 2 GiB file.
- **git older than 2.42 as `GRFT_GIT`:** the failure is checked only against a
  script standing in for it.
- **Discovery:** the filesystem-boundary message has no corpus case (checked by
  a probe only; the oracle's sandbox is one filesystem). An empty `commondir`'s
  message ends with an errno text pinned from Linux.
