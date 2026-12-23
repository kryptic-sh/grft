# grft plan — index

grft is a git implementation in Rust: a library covering git's full feature set,
and a command line that is only an interface over it and is 100% compatible with
git's own CLI.

| #   | Section                                  | Status  | Covers                                                  |
| --- | ---------------------------------------- | ------- | ------------------------------------------------------- |
| 00  | [00-index.md](00-index.md)               | —       | This list                                               |
| 01  | [01-overview.md](01-overview.md)         | draft   | Goals, compatibility target, decisions, prior art       |
| 02  | [02-architecture.md](02-architecture.md) | draft   | Library/CLI split, expected crates, cross-cutting rules |
| 03  | Compatibility oracle                     | done    | Differential oracle, corpus, git's `t/` suite runner    |
| 04  | [04-read-path.md](04-read-path.md)       | next    | Discovery, config, objects, packs, refs, revisions      |
| 05  | [05-write-path.md](05-write-path.md)     | planned | Objects, refs, index and the commands that make commits |
| 06  | [06-later-phases.md](06-later-phases.md) | outline | Diff, merging, network, maintenance, the rest, release  |
| 07  | CI and release                           | done    | CI aligned with the org, and the release pipeline       |
| 08  | [08-refactor.md](08-refactor.md)         | planned | File seams, long functions, names and Rust idiom        |
