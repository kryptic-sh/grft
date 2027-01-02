# Contributing

Thanks for taking a look. The project is in early development; the plan in
[docs/plan/](docs/plan/README.md) shows the build order and where help fits.

## Commit style

This repo follows
**[Conventional Commits](https://www.conventionalcommits.org/)**.

```
type(scope): short summary

Longer body explaining the WHY, not the WHAT.

Closes #123
```

Types: `feat`, `fix`, `docs`, `style`, `refactor`, `test`, `chore`, `perf`,
`ci`, `build`. Scope is optional; use the crate without its prefix
(`feat(core): …`), or the git command for CLI work (`fix(cat-file): …`).

Breaking changes: append `!` after type (`feat(core)!: ...`) and explain in the
body.

## Development

```sh
cargo fmtv
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

CI runs the same on Linux, macOS and Windows, plus `cargo nextest`,
`cargo deny`, `cargo audit` and `cargo machete`. Platform-gated code
(`#[cfg(windows)]`, `#[cfg(unix)]`) is only compiled on its platform, so a green
local run does not cover the others — CI does.

MSRV is **Rust 1.95** (`rust-version` in the workspace `Cargo.toml`). The
workspace is `edition = "2024"`, `resolver = "3"`.

## Repo layout

```
apps/
└── grft/           # bin: `grft`
crates/
├── grft-command/       # lib: git's commands, argv in and an exit code out
├── grft-core/          # lib: the git library, re-exporting the split crates
├── grft-config/        # lib: config syntax, lookups, value types, -c config
├── grft-hash/          # lib: object IDs, SHA-1 and SHA-256, and the shallow file
├── grft-object/        # lib: git object parsing and formatting (blob, tree, commit, tag)
├── grft-odb/           # lib: object database reading (loose objects)
├── grft-refs/          # lib: reference storage reading (loose refs, packed-refs,
│                       #      symrefs, and reflogs)
├── grft-repo/          # lib: finding a repository, its config files and format,
│                       #      and the ownership and safe.* checks
├── grft-revision/      # lib: gitrevisions parsing, path/reflog/search/range resolution
└── grft-compat-oracle/ # test harness: grft compared with git (unpublished)
fuzz/                   # cargo-fuzz targets, a workspace of their own
├── fuzz_targets/       # one binary per target, calling src/lib.rs
├── seeds/<target>/     # starting inputs, committed
└── regressions/<target>/ # inputs that once crashed, minimized, committed
```

The binary stays thin: every bit of git behaviour belongs in a library crate,
where other programs can use it and it can be tested without the CLI. The
library is split into more `grft-*` crates as its seams appear.

## Fuzzing

Every parser of untrusted input has a target in `fuzz/`, with its body in
`fuzz/src/lib.rs`. The replay test runs each committed seed and regression input
through its target on stable, as CI's `fuzz-replay` job does:

```sh
cargo test --manifest-path fuzz/Cargo.toml --locked
```

Fuzzing itself needs nightly and
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz):

```sh
cargo +nightly fuzz run --fuzz-dir fuzz config_file \
  fuzz/corpus/config_file fuzz/seeds/config_file -- -max_total_time=60
```

`fuzz.yml` runs every target briefly on each push to `main` and for longer
nightly. An input that crashes a target is fixed with that input, minimized
(`cargo +nightly fuzz tmin`), committed under `fuzz/regressions/<target>/`.

## Compatibility with git

Behaviour that differs from git is a bug, unless it is listed as a known
divergence. A change to a command's output, exit code or on-disk effect is
checked against real git with the compatibility oracle; see
[its README](crates/grft-compat-oracle/README.md) to add a case.

## Issues + PRs

- Pick an open issue, comment that you're starting.
- Branch off `main`, name like `feat/cat-file` or `fix/pack-index`.
- Squash on merge unless commits are individually meaningful.

## License

By contributing, you agree your changes are MIT-licensed.
