//! Every expected value is git 2.56.1's, with `GIT_TEST_DATE_NOW` set.

use super::*;

#[test]
fn a_human_date_drops_parts_by_age_and_zone() {
    for (timestamp, offset_secs, now, shown) in [
        (1_718_449_200, 0, 1_718_452_800, "60 minutes ago"),
        (1_718_409_600, 0, 1_718_452_800, "12 hours ago"),
        (1_718_409_540, 0, 1_718_452_800, "Fri 23:59"),
        (1_718_456_400, 0, 1_718_452_800, "in the future"),
        // The day is read in the date's own zone.
        (1_718_409_540, 7_200, 1_718_452_800, "12 hours ago"),
        (1_718_366_400, 7_200, 1_718_452_800, "Fri 14:00 +0200"),
        (1_718_366_400, -12_600, 1_718_452_800, "Fri 08:30 -0330"),
        // Four days back is a weekday alone, five a full date.
        (1_718_107_200, 0, 1_718_452_800, "Tue 12:00"),
        (1_718_020_800, 0, 1_718_452_800, "Mon Jun 10 12:00"),
        (1_718_020_800, 7_200, 1_718_452_800, "Mon Jun 10 14:00"),
        (1_718_539_200, 0, 1_718_452_800, "Sun Jun 16 12:00"),
        // Two days back, in the month before.
        (1_719_748_800, 0, 1_719_921_600, "Sun Jun 30 12:00"),
        (1_704_110_400, 0, 1_718_452_800, "Mon Jan 1 12:00"),
        (1_704_024_000, 0, 1_718_452_800, "Dec 31 2023"),
        (1_749_988_800, 0, 1_718_452_800, "Jun 15 2025"),
        (1_704_066_600, 3_600, 1_704_067_800, "20 minutes ago"),
        (1_704_067_200, -3_600, 1_704_067_800, "Dec 31 2023"),
    ] {
        assert_eq!(
            human(timestamp, offset_secs, now),
            shown.as_bytes(),
            "{timestamp} {offset_secs} {now}"
        );
    }
}
