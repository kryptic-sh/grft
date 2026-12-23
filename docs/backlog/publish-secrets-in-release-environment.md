# Decide where the publish secrets live

2026-12-14

The `release` environment has a `v*` tag policy and holds no secrets, and the
repository has none of its own, so the jobs that name it (`publish-crates`,
`aur-bin`, `brew-tap`, `scoop-bucket`) read the organisation's, which every job
can see. Whether the secrets move into the environment or stay on the
organisation is with the owner: the recorded decisions of 2026-12-13 and
2026-12-18 contradict each other. It is neither decided nor done.

Options:

- Move them. The owner, who holds the values, runs for each of
  `CARGO_REGISTRY_TOKEN`, `AUR_SSH_KEY`, `BREW_SSH_KEY` and `SCOOP_SSH_KEY`
  `gh secret set <NAME> --env release -R kryptic-sh/grft`.
- Leave them on the organisation.
