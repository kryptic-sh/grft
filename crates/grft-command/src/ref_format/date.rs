//! A ref field's date. git shows the zone as the number it read, whatever its
//! digits, and dies on a date its calendar cannot hold.

use super::FieldError;
use crate::pretty::{
    DateMode,
    civil_from_days,
    format_date,
    format_human_date,
};

/// The first second of the first year whose `tm_year` exceeds `i32`, where
/// git's calendar gives up and shows the epoch.
const CALENDAR_END_SECS: u64 = 67_768_036_191_676_800;

/// The first second of year 2^31, from which git's 32-bit year is negative.
const YEAR_WRAP_SECS: i64 = 67_767_976_233_532_800;

/// Formats a timestamp in a zone written as hours times 100 plus minutes.
pub(super) fn format(
    timestamp: u64,
    zone: i32,
    mode: DateMode,
    now: i64,
) -> Result<Vec<u8>, FieldError> {
    let seconds = i64::try_from(timestamp).unwrap_or(i64::MAX);
    let zone_text = format!("{zone:+05}");
    match mode {
        DateMode::Unix => return Ok(timestamp.to_string().into_bytes()),
        DateMode::Raw => return Ok(format!("{timestamp} {zone_text}").into_bytes()),
        DateMode::Relative => return Ok(format_date(seconds, b"+0000", mode, now)),
        _ => {}
    }

    let local = local_seconds(timestamp, zone)?;
    // Past the calendar git shows the epoch, in UTC, though `human` still
    // counts an age from the timestamp.
    let age_of = seconds;
    let (seconds, local, zone) = if local >= CALENDAR_END_SECS.cast_signed() {
        (0, 0, 0)
    } else {
        (seconds, local, zone)
    };
    let zone_text = format!("{zone:+05}");
    let mut out = if mode == DateMode::Human {
        let offset = local.saturating_sub(seconds);
        format_human_date(seconds, offset, &zone_text, age_of, now)
    } else {
        // Format the local time as UTC, then put the zone in place of UTC's.
        format_date(local, b"+0000", mode, now)
    };
    match mode {
        DateMode::Default | DateMode::Iso | DateMode::Rfc => {
            out.truncate(out.len().saturating_sub(5));
            out.extend_from_slice(zone_text.as_bytes());
        }
        DateMode::IsoStrict if zone != 0 => {
            out.pop();
            let sign = if zone < 0 { '-' } else { '+' };
            let digits = zone.unsigned_abs();
            let text = format!("{sign}{:02}:{:02}", digits / 100, digits % 100);
            out.extend_from_slice(text.as_bytes());
        }
        _ => {}
    }
    Ok(if local >= YEAR_WRAP_SECS {
        wrap_year(&out, civil_from_days(local / 86_400).0)
    } else {
        out
    })
}

/// `shown` with `year` written as the signed 32 bits git keeps of it.
fn wrap_year(shown: &[u8], year: i64) -> Vec<u8> {
    let year_text = year.to_string();
    let Some(at) = shown
        .windows(year_text.len())
        .position(|window| window == year_text.as_bytes())
    else {
        return shown.to_vec();
    };
    let wrapped = (year - (1 << 32)).to_string();
    [
        &shown[..at],
        wrapped.as_bytes(),
        &shown[at + year_text.len()..],
    ]
    .concat()
}

/// The seconds of the local time, or git's message where it has none.
fn local_seconds(timestamp: u64, zone: i32) -> Result<i64, FieldError> {
    let offset = (i64::from(zone / 100) * 60 + i64::from(zone % 100)) * 60;
    let local = i128::from(timestamp) + i128::from(offset);
    if local > i128::from(u64::MAX) {
        let message = format!("Timestamp+tz too large: {timestamp} {zone:+05}");
        return Err(FieldError::fatal(message.into_bytes()));
    }
    if local < 0 {
        // Here alone the sign counts towards the four characters.
        let message = format!("Timestamp before Unix epoch: {timestamp} {zone:04}");
        return Err(FieldError::fatal(message.into_bytes()));
    }
    let Ok(seconds) = i64::try_from(local) else {
        let message = format!("Timestamp too large for this system: {local}");
        return Err(FieldError::fatal(message.into_bytes()));
    };
    Ok(seconds)
}
