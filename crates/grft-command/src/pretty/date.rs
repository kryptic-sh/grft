//! Git's date modes and their formatting.

mod human;
mod relative;

use grft_core::environment::Environment;

use human::human;
pub use human::human_in_zone as format_human_date;
use relative::relative;

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Supported `--date=<mode>` date formatting modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateMode {
    /// Git's default date format: `Mon Jan 1 05:06:07 2024 +0200`.
    #[default]
    Default,
    /// ISO 8601-like format: `2024-01-01 05:06:07 +0200`.
    Iso,
    /// Strict ISO 8601 format: `2024-01-01T05:06:07+02:00` (or `Z` for UTC).
    IsoStrict,
    /// Date only: `2024-01-01`.
    Short,
    /// Unix epoch seconds: `1704078367`.
    Unix,
    /// Raw git timestamp and timezone: `1704078367 +0200`.
    Raw,
    /// RFC 2822 format: `Mon, 1 Jan 2024 05:06:07 +0200`.
    Rfc,
    /// The age: `2 days ago`.
    Relative,
    /// Parts dropped by age: `Wed 00:13 +0200`.
    Human,
}

/// What dates shown by their age are measured against.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    /// Seconds since the epoch.
    pub now: i64,
    /// Whether the local time zone is known to be UTC. grft reads no time
    /// zone data, so no other local zone is known, and [`DateMode::Human`]
    /// needs it.
    pub local_is_utc: bool,
}

impl Clock {
    /// The system clock, or `GIT_TEST_DATE_NOW`, and the zone `TZ` names.
    pub fn from_env(env: &Environment) -> Self {
        let now = env.var("GIT_TEST_DATE_NOW").map_or_else(
            || {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            },
            |value| {
                value
                    .to_str()
                    .and_then(|text| text.parse().ok())
                    .unwrap_or(0)
            },
        );
        let local_is_utc = env.var("TZ").is_some_and(|tz| {
            ["", "UTC", "UTC0", "GMT", "GMT0", "Etc/UTC", "Etc/GMT"]
                .iter()
                .any(|name| tz == *name)
        });
        Self { now, local_is_utc }
    }
}

/// Result of parsing a `--date=<mode>` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateModeParse {
    Ok(DateMode),
    NotImplemented,
    Unknown,
}

/// Parses `--date=<mode>` into a [`DateModeParse`].
pub fn parse_date_mode(raw: &[u8]) -> DateModeParse {
    match raw {
        b"default" => DateModeParse::Ok(DateMode::Default),
        b"iso" | b"iso8601" => DateModeParse::Ok(DateMode::Iso),
        b"iso-strict" | b"iso8601-strict" => DateModeParse::Ok(DateMode::IsoStrict),
        b"short" => DateModeParse::Ok(DateMode::Short),
        b"unix" => DateModeParse::Ok(DateMode::Unix),
        b"raw" => DateModeParse::Ok(DateMode::Raw),
        b"rfc" | b"rfc2822" => DateModeParse::Ok(DateMode::Rfc),
        b"relative" => DateModeParse::Ok(DateMode::Relative),
        b"human" => DateModeParse::Ok(DateMode::Human),
        b"local"
        | b"relative-local"
        | b"human-local"
        | b"default-local"
        | b"iso-local"
        | b"iso8601-local"
        | b"iso-strict-local"
        | b"iso8601-strict-local"
        | b"short-local"
        | b"rfc-local"
        | b"rfc2822-local"
        | b"raw-local"
        | b"unix-local" => DateModeParse::NotImplemented,
        _ if raw.starts_with(b"auto:")
            || raw.starts_with(b"format:")
            || raw.starts_with(b"format-local:") =>
        {
            DateModeParse::NotImplemented
        }
        _ => DateModeParse::Unknown,
    }
}

/// Formats a Unix timestamp and 5-byte `[+-]HHMM` timezone offset according
/// to `mode`. `now` is what [`DateMode::Relative`] and [`DateMode::Human`]
/// count from; the latter takes the local time zone to be UTC.
pub fn format_date(timestamp: i64, tz_offset: &[u8], mode: DateMode, now: i64) -> Vec<u8> {
    let offset_secs = parse_tz_offset_secs(tz_offset);
    match mode {
        DateMode::Unix => timestamp.to_string().into_bytes(),
        DateMode::Relative => relative(timestamp, now),
        DateMode::Human => human(timestamp, offset_secs, now),
        DateMode::Raw => format!("{timestamp} {}", format_tz_hhmm(offset_secs)).into_bytes(),
        DateMode::Default
        | DateMode::Iso
        | DateMode::IsoStrict
        | DateMode::Short
        | DateMode::Rfc => {
            let local_ts = timestamp.saturating_add(offset_secs);
            let days = local_ts.div_euclid(86_400);
            let secs_of_day = local_ts.rem_euclid(86_400);
            let (year, month, day) = civil_from_days(days);
            let weekday_idx = usize::try_from((days + 4).rem_euclid(7)).unwrap_or(0);
            let weekday = WEEKDAYS[weekday_idx];
            let month_name = MONTHS[usize::try_from(month.saturating_sub(1))
                .unwrap_or(0)
                .min(11)];
            let hour = secs_of_day / 3600;
            let min = (secs_of_day % 3600) / 60;
            let sec = secs_of_day % 60;
            let tz_str = format_tz_hhmm(offset_secs);

            match mode {
                DateMode::Default => format!(
                    "{weekday} {month_name} {day} {hour:02}:{min:02}:{sec:02} {year} {tz_str}"
                )
                .into_bytes(),
                DateMode::Iso => {
                    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02} {tz_str}")
                        .into_bytes()
                }
                DateMode::IsoStrict => {
                    if offset_secs == 0 {
                        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
                            .into_bytes()
                    } else {
                        let sign = if offset_secs < 0 { '-' } else { '+' };
                        let abs_mins = offset_secs.abs() / 60;
                        let hh = abs_mins / 60;
                        let mm = abs_mins % 60;
                        format!(
                            "{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}{sign}{hh:02}:{mm:02}"
                        )
                        .into_bytes()
                    }
                }
                DateMode::Short => format!("{year:04}-{month:02}-{day:02}").into_bytes(),
                DateMode::Rfc => format!(
                    "{weekday}, {day} {month_name} {year} {hour:02}:{min:02}:{sec:02} {tz_str}"
                )
                .into_bytes(),
                DateMode::Unix | DateMode::Raw | DateMode::Relative | DateMode::Human => {
                    unreachable!()
                }
            }
        }
    }
}

fn format_tz_hhmm(offset_secs: i64) -> String {
    if offset_secs == 0 {
        return "+0000".to_owned();
    }
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs_mins = offset_secs.abs() / 60;
    let hh = abs_mins / 60;
    let mm = abs_mins % 60;
    format!("{sign}{hh:02}{mm:02}")
}

fn parse_tz_offset_secs(tz: &[u8]) -> i64 {
    if tz.len() != 5 || !matches!(tz[0], b'+' | b'-') || !tz[1..].iter().all(u8::is_ascii_digit) {
        return 0;
    }
    let hh = i64::from((tz[1] - b'0') * 10 + (tz[2] - b'0'));
    let mm = i64::from((tz[3] - b'0') * 10 + (tz[4] - b'0'));
    let mag = (hh * 60 + mm) * 60;
    if tz[0] == b'-' { -mag } else { mag }
}

/// Howard Hinnant's `civil_from_days` algorithm (days since `1970-01-01`).
pub fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_formatting_matches_git_across_modes_and_timezones() {
        let ts = 1_704_078_367; // 2024-01-01 03:06:07 UTC
        let tz = b"+0200";
        assert_eq!(
            format_date(ts, tz, DateMode::Default, 0),
            b"Mon Jan 1 05:06:07 2024 +0200"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::Iso, 0),
            b"2024-01-01 05:06:07 +0200"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::IsoStrict, 0),
            b"2024-01-01T05:06:07+02:00"
        );
        assert_eq!(format_date(ts, tz, DateMode::Short, 0), b"2024-01-01");
        assert_eq!(format_date(ts, tz, DateMode::Unix, 0), b"1704078367");
        assert_eq!(format_date(ts, tz, DateMode::Raw, 0), b"1704078367 +0200");
        assert_eq!(
            format_date(ts, tz, DateMode::Rfc, 0),
            b"Mon, 1 Jan 2024 05:06:07 +0200"
        );

        // Negative timezone crossing midnight backward into previous year.
        assert_eq!(
            format_date(ts, b"-0330", DateMode::Iso, 0),
            b"2023-12-31 23:36:07 -0330"
        );
        assert_eq!(
            format_date(ts, b"-0330", DateMode::Default, 0),
            b"Sun Dec 31 23:36:07 2023 -0330"
        );

        // Zero offset uses 'Z' in iso-strict.
        assert_eq!(
            format_date(951_782_400, b"+0000", DateMode::IsoStrict, 0),
            b"2000-02-29T00:00:00Z"
        );
        assert_eq!(
            format_date(951_782_400, b"+0000", DateMode::Default, 0),
            b"Tue Feb 29 00:00:00 2000 +0000"
        );
    }

    #[test]
    fn date_formatting_handles_epoch_and_pre_1970_timestamps() {
        assert_eq!(
            format_date(0, b"+0000", DateMode::IsoStrict, 0),
            b"1970-01-01T00:00:00Z"
        );
        assert_eq!(
            format_date(-1, b"+0000", DateMode::Iso, 0),
            b"1969-12-31 23:59:59 +0000"
        );
        assert_eq!(
            format_date(-86_400, b"+0000", DateMode::Default, 0),
            b"Wed Dec 31 00:00:00 1969 +0000"
        );
    }

    #[test]
    fn date_formatting_normalizes_negative_zero_timezone() {
        let ts = 1_704_078_367; // 2024-01-01 03:06:07 UTC
        let tz = b"-0000";
        assert_eq!(
            format_date(ts, tz, DateMode::Default, 0),
            b"Mon Jan 1 03:06:07 2024 +0000"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::Iso, 0),
            b"2024-01-01 03:06:07 +0000"
        );
        assert_eq!(
            format_date(ts, tz, DateMode::IsoStrict, 0),
            b"2024-01-01T03:06:07Z"
        );
        assert_eq!(format_date(ts, tz, DateMode::Short, 0), b"2024-01-01");
        assert_eq!(format_date(ts, tz, DateMode::Unix, 0), b"1704078367");
        assert_eq!(format_date(ts, tz, DateMode::Raw, 0), b"1704078367 +0000");
        assert_eq!(
            format_date(ts, tz, DateMode::Rfc, 0),
            b"Mon, 1 Jan 2024 03:06:07 +0000"
        );
    }

    // git 2.56.1's answers; months are still named just short of five years.
    #[test]
    fn a_relative_date_reaches_five_years_by_rounding_its_months() {
        let then = 1_000_000_000;
        for (age, shown) in [
            (156_338_969, "4 years, 11 months ago"),
            (156_338_970, "5 years ago"),
        ] {
            let got = format_date(then, b"+0000", DateMode::Relative, then + age);
            assert_eq!(got, shown.as_bytes(), "{age}");
        }
    }
}
