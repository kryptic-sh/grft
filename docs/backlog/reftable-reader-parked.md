# Finish the parked reftable reader (read-path slice 11c)

Read-path slice 11c (reftable binary reader, `RefStore` reftable backend,
`includeIf.onbranch` in reftable repositories, `reftable` fuzz target, and
SHA-1/SHA-256 oracle corpus cases) is parked on branch `wip/reftable-reader`
(commit `8b468bc`, pushed to `origin`).

## State at wrap-up

The initial implementation passed unit tests, Miri on `grft-repo`, fuzz replay,
and 285/285 git 2.56.1 oracle cases (including moving
`onbranch_in_a_reftable_repository_names_the_real_branch` out of
`known_divergences.toml`).

Round 1 independent review found 3 blockers and 4 nits. Fixes were partway
applied (`stack.rs` split and `sha1_indexed.ref` / `sha1_log_only.ref` fixtures
were started) when the session wrapped up, so the parked commit is not yet
verified or re-reviewed.

## What is left

1. Finish and verify all Round 1 review findings on `wip/reftable-reader`:
   - **Blocker 1:** In `search_ref_index` and `search_log_index`
     (`crates/grft-refs/src/reftable.rs`), map `block_position == 0` to
     `self.header_len` for the first block (real git writes `0` in index
     records for the first block) and test against a real git 2.56.1 table with
     `ref_index_position != 0`.
   - **Blocker 2:** Support real git log-only tables where
     `data[header_len] == b'g'`, `footer.log_position == 0`, and the first
     `'g'` block is header-relative (`header_off = header_len`), and test
     against a real git log-only table.
   - **Blocker 3:** In `fuzz/src/lib.rs`, only assert
     `lookup_ref(&rec.name) == Ok(Some(rec))` when
     `footer.ref_index_position == 0`; when indexed, still exercise
     `lookup_ref` without panicking on `Err`/`None` from a corrupt index block.
   - **Nit 1:** Point `crates/grft-refs/src/reftable/tests.rs` at
     `crates/grft-refs/testdata/reftable` instead of `../../fuzz/seeds/reftable`
     and exclude `testdata/` in `crates/grft-refs/Cargo.toml` if appropriate.
   - **Nit 2:** Complete the split of `ReftableStack`, `parse_tables_list`, and
     `format_tz_offset` into `crates/grft-refs/src/reftable/stack.rs` so
     `reftable.rs` stays under 1,000 lines.
   - **Nit 3:** Remove the unreachable `footer.ref_index_position != 0` branch
     in `Reftable::lookup_ref`.
   - **Nit 4:** Simplify `by_update_idx` to `BTreeMap<u64, ReftableLogValue>`
     and drop the redundant `line == b".."` check in `parse_tables_list`.
2. Run Round 2 independent review until 0 blockers and 0 nits.
3. Run the full gate (workspace `fmtv`, `clippy`, Windows cross-clippy,
   `nextest`, doc tests, `cargo doc`, `cargo deny`, `cargo machete`, fuzz
   checks, `cargo +nightly miri test -p grft-repo --locked`, `grft-core`
   `the_installed_git_answers`, and git 2.56.1 oracle).
4. Land on `main`, mark [the read path](../plan/read-path.md) done in
   [the plan index](../plan/README.md), delete this backlog item and the
   `wip/reftable-reader` branch, and watch CI.

## CI verdict owed from wrap-up

- Commit `5706bb3` (`feat(odb): add alternates, multi-pack-index, and
  commit-graph reading`), CI run `52439851552`: Linux, Miri (`grft-repo`),
  `cargo package`, fuzz replay, and `git t/ suite` were green; macOS and
  Windows were still running when the session wrapped up. Check their verdict
  before or alongside landing slice 11c.
