# `log` and `show` print some commits differently from git

2027-01-02

Probed against git 2.56.1; each needs a corpus case with its fix.

- **Re-encoding:** git converts a commit whose `encoding` header names another
  charset to UTF-8 and drops the header from `--pretty=raw`; grft prints the
  stored bytes.
- **Message lines** in the built-in formats keep trailing white space, and
  `medium`, `full` and `fuller` do not expand tabs as git does.
- **Decorations** include every ref; git's default leaves out `refs/notes/` and
  namespaces of the user's own.
- **Odd identities:** a zone whose minutes pass 59 is shown reckoned anew
  (`+9999` as `+10039`, `+0099` as `+0139`), and `+05` is fatal where git shows
  `+0005`; git leaves a `-0001` zone out of the default date; an email with no
  space before it is fatal where git prints the commit; white space that ends a
  name is kept.
- **Extreme dates:** git dies when the zone takes a date before 1970
  (`Timestamp before Unix epoch`), and grft prints it; git shows 1970 from
  timestamp 67768036191676800 on, where grft prints the year up to 2^63 and
  refuses the commit from there.
- **A tag before a user format:** `show -s --format=%h <tag>` ends the tag's
  message and starts the commit on one line in git; grft puts a line break
  between them.
- **`--ancestry-path` with nothing excluded** is fatal in git
  (`--ancestry-path given but there are no bottom commits`); grft lists commits.
  With `a...b` and other tips together it can list more than git, and without
  `a...b` too: `--ancestry-path c4 ^c5 ^c1` lists `c4` where git lists nothing,
  with `c1` to `c4` in a line, `c5` merging `c1` and `c3`, and `c3` to `c5`
  older than `c1`.
- **`--first-parent`** can list commits in another order with `--boundary`, or
  with a topological order and several tips. With `--boundary` it can also list
  other commits than git.
- **`%S` under `--topo-order`, `--date-order` or `--author-date-order`:** git's
  answer can change with the commit-graph; grft gives one answer.
- **Topological orders with a commit-graph**, where the walk stops early: git
  can list other commits than it does without the graph; grft gives the answer
  git gives without it.
- **Commits read while a revision is parsed:** git's exclusion of parents goes
  on through them too, and grft's through tips and walked commits only. Seen
  with `~<n>`, with `<rev>^@` and `<tag>^-<n>` (which read `<rev>` and the
  tagged merge) and with the merge base search of `a...b`: after twelve commits
  with rising dates and then `h1`, `h2`, `h3`, each older than the last,
  `log h3~3 ^h3 ^c11` prints nothing in git and `c12` in grft. It needs the
  revision parser to report what it read, and a merge base search that reads
  what git's does.
- **`^<rev>^@`** is an unknown revision to grft; git excludes the parents.
- **`--ancestry-path` where the excluded commits are older than what they
  exclude** can list nothing where git lists commits
  (`--ancestry-path ^h2 c12 ^c5` on the history above).
