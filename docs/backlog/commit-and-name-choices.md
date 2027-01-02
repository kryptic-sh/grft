# grft can choose another commit or name than git

2027-01-02

Silent wrong output: both exit 0. Found by differential fuzzing and probes
against git 2.56.1; none of it is about shallow clones. Histories with dates
below give each commit's committer date in seconds after a common start; each
bullet needs a corpus case with its fix.

- **`merge-base` picks another commit** where several best bases share one
  committer date. All commits of one date: `c1`; `c2` and `c3` on it; `c4` and
  `c5`, each a merge of `c2` and `c3`; `c6`, a merge of `c2` and `c4`; `c7` on
  `c5`. `git merge-base c6 c7` prints `c3`, grft `c2`, and `--all` lists `c3 c2`
  in git and `c2 c3` in grft.
- **`:/<text>` picks another commit** among commits of one committer date: with
  `b1` to `b4` each on a branch of its own off `main`, and `HEAD` on `main`, git
  takes `b4` and grft `b1`.
- **`describe` picks another tag.** `c1` (0), `c2` (200); from `c2` a side
  commit `c5` (482) with the lightweight tag `v`, and on the first branch `c3`
  (300) and `c4` (400), `c4` with the annotated tag `w`; `c6` (600) merges `c5`
  into `c4`. `git describe --tags c6` prints `v-3-g<c6>`, grft `w-2-g<c6>`. A
  fuzz run also found the same shape with two tags of one name apart in depth
  (`n5-4` from git's `n1-5`).
- **`describe --long` abbreviates another ID** where a tag names a tag. `c1`, an
  annotated tag `t` of it, an annotated tag `n` of `t`, then `tag -d t`:
  `git describe --long` prints `n-0-g<t>`, the ID of the tag `n` names, and grft
  `n-0-g<c1>`.
- **`name-rev` picks another path.** `c1` (100), `c2` (200) on it, and `c3`
  (300), a merge with the parents `c2` and `c1`, with the annotated tag `v`.
  `git name-rev <c1>` prints `tags/v^2`, grft `tags/v~2`.
