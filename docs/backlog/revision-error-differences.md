# Three revision answers differ from git

2027-01-02

- **`cat-file -p ':/text'`** prints the commit in grft; git says
  `fatal: Not a valid object name :/text` and exits 128.
- **`rev-parse 'HEAD^{blob}'`:** grft's error says the object dereferences to
  commit type, git's to tree type.
- **`describe` with only a lightweight tag to use**, and no `--tags`: git says
  `fatal: No annotated tags can describe '<oid>'.` and then
  `However, there were unannotated tags: try --tags.`; grft says
  `fatal: No names found, cannot describe anything.` Both exit 128.
