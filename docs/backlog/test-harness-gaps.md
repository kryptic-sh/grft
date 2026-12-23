# Gaps in the test harness let a check pass unrun or hang

2026-11-28

- **An oracle case can pass having compared nothing.** `run_case` in
  `grft-compat-oracle` refuses an empty `formats`, but not `run = []` or
  `checks = []`: with no command, `compare_sides` compares nothing and
  `judge_pins` skips even the pinned values; with no check, only pins are
  judged. `platforms = []` skips the case on every platform, and a platform skip
  never fails. No corpus case has any of these today.
- **A command whose child outlives it can hang the oracle.** `process::run`
  enforces `COMMAND_TIMEOUT` only while the command runs. When it exits
  normally, `run` then reads its stdout and stderr to their end with no
  deadline, so a grandchild holding them open (a daemon a command starts) would
  block it. Nothing in the corpus does this yet.
- **`the_installed_git_answers` never asks a git in CI.** The test in
  `grft-core/src/install.rs` returns early without `GIT_BIN`, which `ci.yml`
  exports only after the step that runs it.
