# Two pull requests wait to land

2027-01-02

Work stopped with both open. Land #14 first; #15 sits on top of it.

**#14, shallow clones** (branch `shallow-parents`, `0ff5ce9`). The review is
done, with nothing open. CI passed on Linux, Miri and the fuzz replay; macOS and
Windows were still running (run 53286845876), so read those two first. `main`
has this note since, so the branch needs a rebase before it can be
fast-forwarded.

**#15, `hash-object` and loose object writing** (branch `hash-object`,
`7bcd8e2`, draft, parked). Its first review found 14 blockers and 7 nits, and
all are reported fixed in the last commit. The second review was stopped early,
so that commit counts as not reviewed. What is left:

- Two warnings of git's are missing, where such files are meant to be refused:
  for a `[attr]` macro in the top `.gitattributes` when the path is spelled
  `sub/../b` or is absolute, and for a last line of 2047 bytes that ends in CR
  with no LF (`scan_attributes` drops the CR before it measures).
- On Windows a file named `d/nul` is hashed as an empty one, where git prints no
  ID for it. The corpus no longer has the case; record or match it.
- Nothing has compiled the unit tests and fuzz targets of the last commit. The
  commit before it passed Windows clippy and unit tests, and its only difference
  from git there was the `nul` one.
- A full second review, then one commit out of the two, rebased on #14.

**`main` at `e496581`:** every job of its CI passed but the macOS release build,
which had not started (run 53277591861).
