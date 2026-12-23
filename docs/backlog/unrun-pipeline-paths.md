# Two CI paths have never run

2026-12-12

- **A pull request touching only a crate.** The `changes` selector was seen on
  pushes to `main`, on a tag and on a docs-only pull request (#6); a crate-only
  one should skip cargo-deny and cargo-audit in the `linux` job.
- **The Homebrew formula's completion and man page steps.** Nothing installs the
  formula: `brew style` only reads it. (The AUR template's `package()` does run,
  in the `linux` job.)
