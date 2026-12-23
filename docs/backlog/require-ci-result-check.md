# Decide whether to make `CI result` a required check

2026-12-12

Every slice is pushed to `main` directly (AGENTS.md). The `main` ruleset refuses
deletion and force-pushes and requires no status check. A required check would
refuse those pushes until a run passed on the commit, which a direct push cannot
have.

Options:

- Keep it so, and watch CI after each push.
- Require `CI result` on `main`, and move delivery to pull requests.
- Require it with a bypass for the owner, who keeps pushing directly while pull
  requests are held to it.

The same question is open in tmxr, krypt and crcbl.
