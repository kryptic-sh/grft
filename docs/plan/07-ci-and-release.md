# 07 — CI and release

Brought forward from [06](06-later-phases.md): grft's CI is aligned with the
other kryptic-sh projects and gets the release pipeline they run, so a release
can be cut as soon as one is worth shipping. hrdr and gatr are the models (hrdr
says its pipeline mirrors gpur's); copy their jobs' shape and comments' intent,
adapted to grft's crates and binary.

## Where grft differs from the org

- **Release jobs (landed in slice 2).** The org's `ci.yml` carries them, gated
  on `v*` tags, and grft's now does too: `build` (a target matrix with zigbuild
  for glibc 2.28 and musl, plus Windows and both macOS targets, checking the tag
  against `Cargo.toml`), `smoke-cross`, `package`, `publish-github-release`,
  `publish-crates` (dependency order, idempotent, rate-limit aware, failing on
  publish-list drift), `aur-bin`, `brew-tap`, `scoop-bucket`, `alpine` and
  `tag-release-status`; the publishing jobs run in the `release` environment,
  whose secrets are set org-wide. Where hrdr and gatr differ, grft took gatr's
  (the newer): `set -euo pipefail` and `curl -f` in the render steps, `smoke`
  per target plus `smoke-cross` for the targets a runner cannot execute, and a
  `package` job. `build`, `smoke-cross` and `package` are in `ci-result`'s
  `needs` (a pull request skips them, which stays tolerated); the publish jobs
  are not, as in gatr, and `tag-release-status` covers them.
- **Concurrency** differs on purpose: the org cancels every superseded run
  except a tag's, while grft cancels only a pull request's. Every push to `main`
  runs to the end, so each pushed sha gets its own verdict, which the delivery
  rules watch for. grft keeps its rule.

grft's fuzzing already goes beyond the org's: a smoke run of every target on
each push to `main` and a long nightly run that saves the grown corpus, against
hrdr's 30-second nightly loop and hjkl's weekly run. It keeps that design.

## Slices

1. **Alignment (landed, awaiting CI verification):** SHA-pin every action,
   Dependabot for `github-actions` only, `permissions`, `cargo-audit` in the
   weekly cron, and the `changes` selector with `scripts/ci-changes.sh` and
   `ci-result` (closing the backlog's "Scope PR CI runs" entry). The selector's
   groups are `rust`, `deps`, `fuzz` and `oracle`; `t-suite` stays limited to
   pushes to `main` and manual runs.
2. **Release pipeline (landed, awaiting its first tag run):** the jobs above,
   for the `grft` binary and every publishable crate, in the order
   `grft-hash grft-config grft-repo grft-core grft-command grft`
   (`grft-compat-oracle` is `publish = false`), with the package channels'
   templates under `pkg/`. Every package installs the binary as `grft` only,
   never as `git`, and says so (Homebrew caveats, Scoop notes, an AUR install
   file, an Alpine post-install script). Left out on purpose: `.deb` and `.rpm`
   (no channel consumes them, and hrdr and gatr build them only for their own
   metadata) and shell completions and a man page (grft has no `--completions`
   or `--man`; it must match git's command line). The first tag run is what
   verifies it; watch every job and the package channels. Two things stand
   before the first tag: `grft` and `grft-core` already exist on crates.io at
   0.1.0 from other code, so the first release must be a higher version
   (`publish-crates` checks each published crate's checksum against this tree
   before any upload and fails on a mismatch), and the repository has no
   `release` environment yet, which should admit `v*` tags only.

## Done when

A pull request runs only the jobs its files need, `ci-result` passes or fails
for the whole run, and a `v*` tag publishes the binaries, the GitHub Release,
the crates and every package channel, with `tag-release-status` green.
