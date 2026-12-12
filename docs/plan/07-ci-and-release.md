# 07 — CI and release

Brought forward from [06](06-later-phases.md): grft's CI is aligned with the
other kryptic-sh projects and gets the release pipeline they run, so a release
can be cut as soon as one is worth shipping. hrdr and gatr are the models (hrdr
says its pipeline mirrors gpur's); copy their jobs' shape and comments' intent,
adapted to grft's crates and binary.

## Where grft differs from the org today

- **Actions are pinned by tag** (`actions/checkout@v7`); hrdr and gatr pin every
  `uses:` by commit SHA with the version in a comment, and let Dependabot's
  `github-actions` ecosystem refresh the pins.
- **Dependabot updates cargo dependencies too.** The org updates them at release
  cuts (BCTP step 1) instead, so Dependabot covers only `github-actions`.
- **No `changes` selector and no `ci-result` summary.** Every pull request runs
  every job (the backlog's "Scope PR CI runs" entry). hrdr and gatr have a
  `changes` job that runs `scripts/ci-changes.sh` over the PR's changed files
  and a `ci-result` job that is the one check to require.
- **No release jobs.** The org's `ci.yml` carries them, gated on `v*` tags:
  `build` (a target matrix with zigbuild for glibc 2.28 and musl, plus Windows
  and both macOS targets, checking the tag against `Cargo.toml`),
  `publish-github-release`, `publish-crates` (dependency order, idempotent,
  rate-limit aware, failing on publish-list drift), `aur-bin`, `brew-tap`,
  `scoop-bucket`, `alpine`, and `tag-release-status`; the publishing jobs run in
  the `release` environment, whose secrets are set org-wide.
- **Concurrency** differs on purpose: the org cancels every superseded run
  except a tag's, while grft cancels only a pull request's. Every push to `main`
  runs to the end, so each pushed sha gets its own verdict, which the delivery
  rules watch for. grft keeps its rule.
- **The weekly cron** runs only `cargo-deny`; gatr's also runs `cargo-audit`.
- **Workflows lack `permissions: contents: read`** at the top, which hrdr and
  hjkl set (the release jobs ask for `contents: write` themselves).

grft's fuzzing already goes beyond the org's: a smoke run of every target on
each push to `main` and a long nightly run that saves the grown corpus, against
hrdr's 30-second nightly loop and hjkl's weekly run. It keeps that design and
only takes the SHA pins and permissions.

## Slices

1. **Alignment:** SHA-pin every action, Dependabot for `github-actions` only,
   `permissions`, `cargo-audit` in the weekly cron, and the `changes` selector
   with `scripts/ci-changes.sh` and `ci-result` (closing the backlog's "Scope PR
   CI runs" entry). The oracle, `t-suite`, `fuzz-replay` and Miri jobs join the
   groups the selector knows.
2. **Release pipeline:** the jobs above, for the `grft` binary and every
   publishable crate, with each crate's manifest made publishable (description,
   license, repository, versions on internal path dependencies) and the test and
   oracle crates kept out (`publish = false`). The first tag run is what
   verifies it; watch every job and the package channels.

## Done when

A pull request runs only the jobs its files need, `ci-result` passes or fails
for the whole run, and a `v*` tag publishes the binaries, the GitHub Release,
the crates and every package channel, with `tag-release-status` green.
