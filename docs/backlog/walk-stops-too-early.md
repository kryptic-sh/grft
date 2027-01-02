# A history walk can list an excluded commit

2027-01-02

When the excluded tip has an older date than the commits it excludes, grft can
stop walking before it reaches that tip, and lists what it should leave out.
Every command that walks a range is affected.

To see it: six commits with rising dates, then a seventh, `HEAD`, dated before
all of them. `log --format=%s ^HEAD HEAD^^!` prints nothing in git 2.56.1 and
the sixth commit in grft. With four commits before `HEAD` the two agree.

The early stop is `UNINTERESTING_SLOP` in `grft-revision`'s `walk.rs`: a few
excluded commits with newer dates seem to use it up while the excluded tip still
waits in the queue (not confirmed). The fix needs corpus cases with clock skew
in both directions, merges included, and a comparison over random histories.
