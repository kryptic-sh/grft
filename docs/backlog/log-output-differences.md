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
- **`--ancestry-path` with nothing excluded** is fatal in git
  (`--ancestry-path given but there are no bottom commits`); grft lists commits.
  With `a...b` and other tips together it can list more than git.
- **`--first-parent`** can list commits in another order with `--boundary`, or
  with a topological order and several tips.
- **`%S` under `--topo-order`, `--date-order` or `--author-date-order`:** git's
  answer can change with the commit-graph; grft gives one answer.
