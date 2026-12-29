# Finish the parked reftable reader (read-path slice 11c)

Read-path slice 11c (reftable binary reader, `RefStore` reftable backend,
`includeIf.onbranch` in reftable repositories, `reftable` fuzz target, and
SHA-1/SHA-256 oracle corpus cases) is parked on branch `wip/reftable-reader`
(commit `b418827`, pushed to `origin`).

## State at wrap-up

The initial implementation (`8b468bc`) passed unit tests, Miri on `grft-repo`,
fuzz replay, and 285/285 git 2.56.1 oracle cases (including moving
`onbranch_in_a_reftable_repository_names_the_real_branch` out of
`known_divergences.toml`).

All 3 blockers and 4 nits from Round 1 independent review are now fixed in
`b418827` and verified locally (`cargo fmtv --check`, `clippy`, `grft-refs` /
`grft-repo` / `grft-command` unit tests, fuzz clippy/replay, Miri on
`grft-repo`, and `cargo doc`), but Round 2 review and the full workspace +
oracle gate have not been run on `b418827` yet.

## What is left

1. Run Round 2 independent review on `wip/reftable-reader` (`b418827`) until 0
   blockers and 0 nits (verifying `block_position == 0` in `search_ref_index`
   and `search_log_index`, real git log-only tables with header-relative first
   `'g'` blocks, the fuzz target guard on corrupt ref indexes, the `stack.rs`
   split, and `testdata/reftable` fixture paths).
2. Run the full gate (workspace `fmtv`, `clippy`, Windows cross-clippy,
   `nextest`, doc tests, `cargo doc`, `cargo deny`, `cargo machete`, fuzz
   checks, `cargo +nightly miri test -p grft-repo --locked`, `grft-core`
   `the_installed_git_answers`, and git 2.56.1 oracle).
3. Land on `main`, mark [the read path](../plan/read-path.md) done in
   [the plan index](../plan/README.md) (updating links to `read-path.md`),
   delete this backlog item and the `wip/reftable-reader` branch, and watch CI.

## CI verdict owed from wrap-up

- Commit `5706bb3` (`feat(odb): add alternates, multi-pack-index, and
  commit-graph reading`), CI run `52439851552`: Linux, Miri (`grft-repo`),
  `cargo package`, fuzz replay, and `git t/ suite` were green; macOS and
  Windows were still running when the session wrapped up. Check their verdict
  before or alongside landing slice 11c.
