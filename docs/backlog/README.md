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

- [grft can choose another commit or name than git](commit-and-name-choices.md)
- [`log`, `show` and `rev-list` lack formats and options](log-and-rev-list-gaps.md)
- [Some revision selectors do not resolve](revision-selectors.md)
- [`for-each-ref` lacks some fields and most filters](ref-listing-fields-and-filters.md)
- [A walk reads all of history before it prints](walk-reads-everything.md)

## Compatibility with git

- [A broken ref stops commands that git carries on with](broken-refs.md)
- [Some error messages are not byte-exact](config-error-bytes.md)
- [`config` reads some things differently from git](config-reading-differences.md)
- [Discovery and `safe.directory` differ from git in corners](discovery-and-safe-directory-differences.md)
- [The grafts file is not read](grafts.md)
- [`hash-object` refuses some of what git does](hash-object-refusals.md)
- [Give grft an install prefix and exec dir of its own](install-prefix.md)
- [`log` and `show` print some commits differently from git](log-output-differences.md)
- [Objects over 64 MiB cannot be read](object-size-limit.md)
- [Replaced objects are not followed](replace-refs.md)
- [Some revision answers differ from git](revision-error-differences.md)
- [A broken shallow file is not refused exactly where git refuses it](shallow-file-differences.md)
- [Options git has that grft refuses](unimplemented-options.md)

## Tests

- [Behaviour not checked against git outside Linux](platform-behaviour-unverified.md)
- [Behaviour read from git's source or not probed](unprobed-git-behaviour.md)

## CI and release

- [Two CI paths have never run](unrun-pipeline-paths.md)

## Dependencies

- [Two dependency upgrades are waiting](waiting-dependency-upgrades.md)
