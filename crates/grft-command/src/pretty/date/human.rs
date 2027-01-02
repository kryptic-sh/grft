//! Dates with the parts dropped that their age makes needless: `human`.

use super::relative::relative;
use super::{
    MONTHS,
    WEEKDAYS,
    civil_from_days,
    format_tz_hhmm,
};

/// `--date=human` and `%ah`, with UTC as the local zone. `offset_secs` is the
/// date's own zone, in which its day and time are read.
pub(super) fn human(timestamp: i64, offset_secs: i64, now: i64) -> Vec<u8> {
    let zone = format_tz_hhmm(offset_secs);
    human_in_zone(timestamp, offset_secs, &zone, timestamp, now)
}

/// The same with the zone written as `zone`, for a caller that shows it as it
/// was stored, and today's age counted from `age_of`, which is not `timestamp`
/// where the caller shows another date in its place.
pub fn human_in_zone(
    timestamp: i64,
    offset_secs: i64,
    zone: &str,
    age_of: i64,
    now: i64,
) -> Vec<u8> {
    let local = timestamp.saturating_add(offset_secs);
    let days = local.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (now_year, now_month, now_day) = civil_from_days(now.div_euclid(86_400));
    let weekday = WEEKDAYS[usize::try_from((days.rem_euclid(7) + 4) % 7).unwrap_or(0)];
    let month_name = MONTHS[usize::try_from(month.saturating_sub(1))
        .unwrap_or(0)
        .min(11)];
    if year != now_year {
        return format!("{month_name} {day} {year}").into_bytes();
    }
    if (month, day) == (now_month, now_day) {
        return relative(age_of, now);
    }
    let seconds = local.rem_euclid(86_400);
    let (hour, minute) = (seconds / 3600, seconds % 3600 / 60);
    // One of the four days before today is named by its weekday, and only
    // that form shows a zone which is not the local one.
    if month == now_month && day < now_day && day + 5 > now_day {
        let mut out = format!("{weekday} {hour:02}:{minute:02}");
        if offset_secs != 0 {
            out.push(' ');
            out.push_str(zone);
        }
        return out.into_bytes();
    }
    format!("{weekday} {month_name} {day} {hour:02}:{minute:02}").into_bytes()
}

#[cfg(test)]
mod tests;
