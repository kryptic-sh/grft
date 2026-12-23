# Fix stale messages, notes and comments

2026-12-13

- `not_implemented` in `grft-command` prints "no git commands are implemented
  yet", though `version`, `--exec-path` and parts of `rev-parse` are. Name the
  command that isn't, and update the tests that pin the text in
  `apps/grft/tests/cli.rs` and `grft-command`.
- The `READS_BINARY` doc in `grft-config/src/value.rs` and the comment on the
  corpus case `binary_integers_as_the_c_library_reads_them` call Git for Windows
  and macOS git unverified on `0b`. CI run 48988849970 passed that case on both,
  so they refuse `0b` as grft does there. Only musl remains unverified.
- `known_divergences.toml` notes "rev-parse is not implemented"
  (`rev_parse_resolves_head_then_its_tree`) and "no command is parsed yet" (two
  cases), though commands are parsed and `rev-parse` is partly answered.
- The crate doc in `grft-config/src/lib.rs` cites the read path plan for config
  writing, which is the write path's (`docs/plan/05-write-path.md`).
