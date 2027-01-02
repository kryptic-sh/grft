# Some revision selectors do not resolve

2027-01-02

`grft-revision` parses these and answers `RevisionError::Unsupported`, which the
commands report as an unknown revision; git resolves them. Each was probed with
`rev-parse` against git 2.56.1.

- **`@{upstream}`, `@{u}` and `@{push}`**, with and without a branch name. They
  need only the config and refs grft reads already (`branch.*`, `remote.*`,
  `push.default`).
- **`@{<date>}`** (`@{yesterday}`, `HEAD@{2027-01-01}`): needs git's loose date
  syntax, which `commit --date` and `log --since` take too, and its warning when
  the reflog does not go back that far.
- **`:<path>` and `:<n>:<path>`:** wait for the index
  ([write path](../plan/write-path.md)).
