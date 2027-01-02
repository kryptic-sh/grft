//! Wording a moment in the past as `<n> <unit> ago`.

const MINUTE_SECS: u64 = 60;
const HOUR_SECS: u64 = 60 * MINUTE_SECS;
const DAY_SECS: u64 = 24 * HOUR_SECS;
const WEEK_SECS: u64 = 7 * DAY_SECS;
const MONTH_SECS: u64 = 30 * DAY_SECS;
const YEAR_SECS: u64 = 365 * DAY_SECS;

// A count begins before the age has reached that many whole units. Each unit's
// head start is half of itself on top of a finer unit's head start, because the
// observable steps round in stages rather than once.
const MINUTE_LEAD_SECS: u64 = MINUTE_SECS / 2;
const HOUR_LEAD_SECS: u64 = HOUR_SECS / 2 + MINUTE_LEAD_SECS;
const DAY_LEAD_SECS: u64 = DAY_SECS / 2 + HOUR_LEAD_SECS;
const WEEK_LEAD_SECS: u64 = WEEK_SECS / 2 + HOUR_LEAD_SECS;
const MONTH_LEAD_SECS: u64 = MONTH_SECS / 2 + DAY_LEAD_SECS;
// Years alone start a further whole day early.
const YEAR_LEAD_SECS: u64 = YEAR_SECS / 2 + DAY_SECS + HOUR_LEAD_SECS;

#[derive(Clone, Copy)]
struct Unit {
    name: &'static str,
    length_secs: u64,
    lead_secs: u64,
}

impl Unit {
    const fn new(name: &'static str, length_secs: u64, lead_secs: u64) -> Self {
        Self {
            name,
            length_secs,
            lead_secs,
        }
    }

    /// The first age, in seconds, that counts as `count` of this unit.
    const fn begins_secs(self, count: u64) -> u64 {
        count * self.length_secs - self.lead_secs
    }

    /// How many of this unit an age counts as.
    const fn count(self, age_secs: u64) -> u64 {
        (age_secs + self.lead_secs) / self.length_secs
    }

    fn words(self, count: u64) -> String {
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} {}{plural}", self.name)
    }
}

const SECOND: Unit = Unit::new("second", 1, 0);
const MINUTE: Unit = Unit::new("minute", MINUTE_SECS, MINUTE_LEAD_SECS);
const HOUR: Unit = Unit::new("hour", HOUR_SECS, HOUR_LEAD_SECS);
const DAY: Unit = Unit::new("day", DAY_SECS, DAY_LEAD_SECS);
const WEEK: Unit = Unit::new("week", WEEK_SECS, WEEK_LEAD_SECS);
const MONTH: Unit = Unit::new("month", MONTH_SECS, MONTH_LEAD_SECS);
const YEAR: Unit = Unit::new("year", YEAR_SECS, YEAR_LEAD_SECS);

#[derive(Clone, Copy)]
enum Form {
    One(Unit),
    YearsAndMonths,
}

/// Each form with the age at which it stops being used, finest first. Older
/// ages are told in years alone.
const STEPS: [(u64, Form); 7] = [
    (MINUTE.begins_secs(2), Form::One(SECOND)),
    (HOUR.begins_secs(2), Form::One(MINUTE)),
    (DAY.begins_secs(2), Form::One(HOUR)),
    (DAY.begins_secs(14), Form::One(DAY)),
    (DAY.begins_secs(70), Form::One(WEEK)),
    (DAY.begins_secs(365), Form::One(MONTH)),
    (DAY.begins_secs(5 * 365), Form::YearsAndMonths),
];

/// Words how long before `now` the moment `timestamp` was, both in seconds.
///
/// The units, their rounding and the ages at which one gives way to the next
/// are the steps git can be observed to take.
pub(super) fn relative(timestamp: i64, now: i64) -> Vec<u8> {
    let Ok(age_secs) = u64::try_from(now.saturating_sub(timestamp)) else {
        return b"in the future".to_vec();
    };
    let form = STEPS
        .iter()
        .find(|&&(until_secs, _)| age_secs < until_secs)
        .map_or(Form::One(YEAR), |&(_, form)| form);
    let span = match form {
        Form::One(unit) => unit.words(unit.count(age_secs)),
        Form::YearsAndMonths => years_and_months(DAY.count(age_secs)),
    };
    format!("{span} ago").into_bytes()
}

/// Words a number of days as years and the months left over.
fn years_and_months(days: u64) -> String {
    // A month is 365/12 days, so this is `days * 12 / 365` rounded to the
    // nearest whole number, kept in integers.
    let months = (days * 24 + 365) / (2 * 365);
    let years = YEAR.words(months / 12);
    match months % 12 {
        0 => years,
        rest => format!("{years}, {}", MONTH.words(rest)),
    }
}

#[cfg(test)]
mod tests {
    use super::relative;

    const THEN: i64 = 1_000_000_000;

    #[track_caller]
    fn check(cases: &[(i64, &str)]) {
        for &(age, words) in cases {
            let got = relative(THEN, THEN + age);
            assert_eq!(String::from_utf8_lossy(&got), words, "age {age}");
        }
    }

    #[test]
    fn a_later_timestamp_is_in_the_future() {
        check(&[(-1, "in the future"), (-THEN, "in the future")]);
    }

    #[test]
    fn only_a_count_of_one_is_singular() {
        check(&[
            (0, "0 seconds ago"),
            (1, "1 second ago"),
            (2, "2 seconds ago"),
        ]);
    }

    #[test]
    fn seconds_give_way_to_minutes_at_a_minute_and_a_half() {
        check(&[(89, "89 seconds ago"), (90, "2 minutes ago")]);
    }

    #[test]
    fn minutes_give_way_to_hours_before_the_second_hour() {
        check(&[
            (149, "2 minutes ago"),
            (150, "3 minutes ago"),
            (5369, "89 minutes ago"),
            (5370, "2 hours ago"),
        ]);
    }

    #[test]
    fn hours_give_way_to_days_before_the_second_day() {
        check(&[
            (8969, "2 hours ago"),
            (8970, "3 hours ago"),
            (127_769, "35 hours ago"),
            (127_770, "2 days ago"),
        ]);
    }

    #[test]
    fn days_give_way_to_weeks_at_the_fourteenth_day() {
        check(&[
            (214_169, "2 days ago"),
            (214_170, "3 days ago"),
            (1_164_569, "13 days ago"),
            (1_164_570, "2 weeks ago"),
        ]);
    }

    #[test]
    fn weeks_give_way_to_months_at_the_seventieth_day() {
        check(&[
            (1_510_169, "2 weeks ago"),
            (1_510_170, "3 weeks ago"),
            (6_002_969, "10 weeks ago"),
            (6_002_970, "2 months ago"),
        ]);
    }

    #[test]
    fn months_give_way_to_years_and_months_at_a_year() {
        check(&[
            (6_434_969, "2 months ago"),
            (6_434_970, "3 months ago"),
            (31_490_969, "12 months ago"),
            (31_490_970, "1 year ago"),
        ]);
    }

    #[test]
    fn leftover_months_are_named_only_when_there_are_any() {
        check(&[
            (32_873_369, "1 year ago"),
            (32_873_370, "1 year, 1 month ago"),
            (35_465_370, "1 year, 2 months ago"),
            (61_730_969, "1 year, 11 months ago"),
            (61_730_970, "2 years ago"),
            (63_072_000, "2 years ago"),
        ]);
    }

    #[test]
    fn months_are_dropped_from_the_fifth_year() {
        check(&[
            (157_634_969, "5 years ago"),
            (157_634_970, "5 years ago"),
            (173_359_769, "5 years ago"),
            (173_359_770, "6 years ago"),
        ]);
    }

    #[test]
    fn the_ends_of_the_range_are_worded_without_overflow() {
        let oldest: &[u8] = b"292471208678 years ago";
        assert_eq!(relative(i64::MIN, i64::MAX), oldest);
        assert_eq!(relative(0, i64::MAX), oldest);
        assert_eq!(relative(i64::MAX, i64::MIN), b"in the future");
        assert_eq!(relative(i64::MIN, i64::MIN), b"0 seconds ago");
        assert_eq!(relative(i64::MAX, i64::MAX), b"0 seconds ago");
    }
}
