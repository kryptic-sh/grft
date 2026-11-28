# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The `grft` workspace: the `grft-core` library crate and the `grft` binary,
  which exits 1 for anything but `--version`, `-v` and `version`.
- `grft --version` prints git's version line with grft's after it, as
  `git version 2.56.1 (grft 0.1.0)`, so tools that read git's version get the
  release grft is compatible with. `grft_core::GIT_VERSION` names that release
  and `grft_core::version_line()` builds the line.

[Unreleased]: https://github.com/kryptic-sh/grft/commits/main
