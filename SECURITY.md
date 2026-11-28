# Security Policy

## Supported versions

grft is pre-1.0. Only the latest published release receives security fixes;
older releases are best-effort.

## Reporting a vulnerability

**Do not open a public GitHub issue for security reports.**

Email `mxaddict@kryptic.sh` with:

- Affected crate(s) and version(s)
- Description of the issue and impact
- Reproduction steps or proof-of-concept
- Disclosure timeline preference

Acknowledgment within 72 hours. Coordinated disclosure window is typically 30
days from acknowledgment, extendable for complex issues.

## Threat model

A repository is untrusted input: one cloned or fetched from someone else can be
crafted to attack the program reading it. grft is expected to hold the same
lines git does, among them:

- Objects, packs, the index and refs are parsed defensively: a malformed or
  hostile file is an error, never a crash, a hang or unbounded memory use.
- A checkout never writes outside the work tree, and never writes a `.git` entry
  or anything git refuses to (case-folding and NTFS/HFS+ aliases included).
- Config, hooks and filters from a repository are only run where git runs them,
  and `safe.directory` ownership checks apply.
- Submodule names and URLs are validated as git validates them.

A bug in any of these is a security issue; report it as above.

## Dependencies

`cargo deny` and `cargo audit` run in CI on every push to `main` and every pull
request, checking RUSTSEC advisories along with the license and source rules in
[`deny.toml`](deny.toml). Dependabot opens grouped dependency PRs weekly (see
[`.github/dependabot.yml`](.github/dependabot.yml)).
