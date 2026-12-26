# Backlog

Open work only, one line per item: its title, linked to its file in this
directory, and its issue number if it has one. The commit that closes an item
deletes its file and its line.

## Waiting on the owner

- [Decide whether to cap the reads config includes make](config-include-fan-out.md)
- [Decide where the publish secrets live](publish-secrets-in-release-environment.md)
- [Say when the refactor starts, and whether `ci.yml` is split](refactor-plan-decisions.md)
- [Decide whether to make `CI result` a required check](require-ci-result-check.md)

## Next

- [Review read path slices 1 to 3](read-path-reviews-owed.md)

## Compatibility with git

- [Config error messages are not byte-exact](config-error-bytes.md)
- [A config name cut at a NUL is not found by the settings check](config-name-cut-at-nul.md)
- [Discovery and `safe.directory` differ from git in corners](discovery-and-safe-directory-differences.md)
- [Give grft an install prefix and exec dir of its own](install-prefix.md)
- [Fix stale messages, notes and comments](stale-wording.md)
- [Options git has that grft refuses](unimplemented-options.md)

## Tests

- [Behaviour not checked against git outside Linux](platform-behaviour-unverified.md)
- [Gaps in the test harness let a check pass unrun or hang](test-harness-gaps.md)
- [Behaviour read from git's source or not probed](unprobed-git-behaviour.md)

## CI and release

- [Two CI paths have never run](unrun-pipeline-paths.md)

## Dependencies

- [Two dependency upgrades are waiting](waiting-dependency-upgrades.md)
