#!/usr/bin/env bash
# Reads a pull request's changed paths, NUL-separated, on stdin and prints the
# CI job groups they need, as GitHub step outputs:
#   rust=true    the check job of each OS (linux, windows, macos), miri and
#                package
#   deps=true    the dependency audits (cargo-deny, cargo-audit) in linux
#   fuzz=true    the fuzz crate's replay of its seeds and regressions
#   oracle=true  the git compatibility oracle and the ownership check in the
#                check job of each OS
# A path no rule names selects the rust group: a new kind of file costs a
# full test run instead of slipping through untested.
set -euo pipefail

rust=false
deps=false
fuzz=false
oracle=false
while IFS= read -r -d '' path || [ -n "$path" ]; do
  [ -n "$path" ] || continue
  case "$path" in
    # Nothing a pull request job builds or reads: prose and project notes.
    docs/* | CHANGELOG.md | README.md | LICENSE | AGENTS.md | CONTRIBUTING.md | \
      SECURITY.md | .git-blame-ignore-revs) ;;
    # The workflows, this selector, the dependency graph and its policy, the
    # toolchain, the lint, format and test settings, and the checkout rules
    # (.gitattributes decides how seeds, regressions and test data are
    # written out): everything. The selector is here so a pull request that
    # breaks it cannot skip its own checks.
    .cargo/* | .github/* | scripts/ci-changes.sh | \
      Cargo.lock | */Cargo.lock | Cargo.toml | */Cargo.toml | deny.toml | \
      clippy.toml | rustfmt.toml | .config/* | .gitattributes | \
      rust-toolchain | rust-toolchain.toml)
      rust=true
      deps=true
      fuzz=true
      oracle=true
      ;;
    # The fuzz crate is its own workspace, so only its replay builds it, and
    # machete, which walks every Cargo.toml under the root, checks it too.
    fuzz/*)
      rust=true
      fuzz=true
      ;;
    # Every library crate feeds the grft binary, the oracle and the fuzz
    # targets, so a source change reaches all of them.
    crates/* | apps/*)
      rust=true
      fuzz=true
      oracle=true
      ;;
    *) rust=true ;;
  esac
done

echo "rust=$rust"
echo "deps=$deps"
echo "fuzz=$fuzz"
echo "oracle=$oracle"
