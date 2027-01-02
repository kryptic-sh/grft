# Some revision answers differ from git

2027-01-02

- **`cat-file -p ':/text'`** prints the commit in grft; git says
  `fatal: Not a valid object name :/text` and exits 128.
- **`rev-parse 'HEAD^{blob}'`:** grft's error says the object dereferences to
  commit type, git's to tree type.
- **`describe` with only a lightweight tag to use**, and no `--tags`: git says
  `fatal: No annotated tags can describe '<oid>'.` and then
  `However, there were unannotated tags: try --tags.`; grft says
  `fatal: No names found, cannot describe anything.` Both exit 128.
- **An excluded revision that does not resolve** (`rev-list ^nope main`,
  `^a...b`): git says `fatal: bad revision '^nope'`, grft that the argument is
  ambiguous.
- **`:/text..b`** is a range in git; grft does not find the revision.
- **`log ..`:** git takes `..` as a path; grft takes it as the range
  `HEAD..HEAD` and prints nothing.
- **`merge-base --octopus` and `--independent`** take their commits last to
  first in git, so with several that do not resolve it names the last one; grft
  names the first.
- **`rev-parse --verify` or `--short` of a range** (`a..b`, `<rev>^@`,
  `<rev>^-`): git prints the IDs before `fatal: Needed a single revision`, and
  with `--verify -q` prints them and exits 1; grft prints nothing.
- **`describe <unknown>` with no tag to use:** git says
  `fatal: No names found, cannot describe anything.`, grft
  `fatal: Not a valid object name <unknown>`.
- **`name-rev --all`** lists the commits in another order than git.
- **`name-rev <missing full ID>`:** git prints
  `Could not get object for <id>. Skipping.` on stderr, grft `<id> undefined` on
  stdout.
- **`describe <commit>` that no tag reaches, where every tag is lightweight**,
  without `--tags`: git says `fatal: No tags can describe '<oid>'.` and
  `Try --always, or create some tags.`; grft
  `fatal: No names found, cannot describe anything.`
- **`HEAD:<path>..HEAD`** is a range in git; grft looks for a path
  `<path>..HEAD` in `HEAD`.
