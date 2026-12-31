//! How scores, dollars and dates read on every page.

use nfl_model::to_eastern;
use time::macros::format_description;
use time::{Date, OffsetDateTime};

/// A score in whole hundredths — the precision at which the league reads a
/// score, and so the precision at which two scores are the same score.
pub(crate) fn hundredths(points: f64) -> i64 {
    (points * 100.0).round() as i64
}

/// A projection at the one decimal pick rows show, `"18.4"`.
pub fn format_projection(points: f64) -> String {
    format!("{points:.1}")
}

/// A projection rounded exactly as `format_projection` shows it, so sums and
/// comparisons agree with the rows.
pub fn displayed_projection(points: f64) -> f64 {
    format_projection(points).parse().unwrap_or(points)
}

/// A score as the reader sees it: `1247.5` -> `"1,247.50"`.
///
/// Rounds to whole hundredths first, rather than `trunc`/`fract`, so `9.999`
/// carries into the whole part instead of giving `"9.100"`, and a negative
/// score keeps its sign.
pub fn format_points(points: f64) -> String {
    let hundredths = hundredths(points);
    let sign = if hundredths < 0 { "-" } else { "" };
    let hundredths = hundredths.unsigned_abs();
    let whole = group_digits(&(hundredths / 100).to_string());
    let frac = hundredths % 100;
    format!("{sign}{whole}.{frac:02}")
}

/// A whole-dollar figure as the reader sees it: `5700` -> `"5,700"`.
pub fn format_thousands(v: i64) -> String {
    let sign = if v < 0 { "-" } else { "" };
    format!("{sign}{}", group_digits(&v.unsigned_abs().to_string()))
}

/// `"1234567"` -> `"1,234,567"`.
fn group_digits(digits: &str) -> String {
    let mut out = String::new();
    for (i, ch) in digits.char_indices() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// "Sep 7" for one day, "Jan 10–11" within a month, "Nov 30 – Dec 1" across.
pub fn format_dates(first: Date, last: Date) -> String {
    let start = month_day(first);
    if first == last {
        start
    } else if first.month() == last.month() {
        format!("{start}–{}", last.day())
    } else {
        format!("{start} – {}", month_day(last))
    }
}

/// `"Dec 13"`, Eastern.
pub(crate) fn short_date(instant: OffsetDateTime) -> String {
    month_day(to_eastern(instant).date())
}

/// `"Dec 13"`.
pub(crate) fn month_day(date: Date) -> String {
    date.format(format_description!("[month repr:short] [day padding:none]"))
        .unwrap_or_default()
}

/// A day for display: `"Sun, Oct 5"`. Formats in whatever offset `dt` carries,
/// so callers pass Eastern.
pub fn format_day(dt: OffsetDateTime) -> String {
    let fmt = format_description!("[weekday repr:short], [month repr:short] [day padding:none]");
    dt.format(fmt).unwrap_or_default()
}

/// A kickoff for display: `"Sun, Oct 5 · 1:00 PM"`. Formats in whatever offset
/// `et` carries, so callers pass Eastern.
pub fn format_kickoff(et: OffsetDateTime) -> String {
    let time_fmt = format_description!("[hour repr:12 padding:none]:[minute] [period]");
    format!(
        "{} · {}",
        format_day(et),
        et.format(time_fmt).unwrap_or_default()
    )
}

/// `"Sun 11/23 1:00pm"`, in the offset `et` carries (callers pass Eastern).
pub fn short_kickoff(et: OffsetDateTime) -> String {
    et.format(format_description!(
        "[weekday repr:short] [month padding:none]/[day padding:none] [hour repr:12 padding:none]:[minute][period case:lower]"
    ))
    .unwrap_or_default()
}

/// How far away `to` is, at the coarsest sensible unit: minutes under an hour,
/// hours under 36 hours, calendar days thereafter. Calendar-day counts use
/// Eastern dates. Kickoff is a deadline, so once it arrives the answer stops
/// counting rather than going negative.
pub fn time_until(from: OffsetDateTime, to: OffsetDateTime) -> String {
    let d = to - from;
    let minutes = d.whole_minutes();
    if minutes < 1 {
        return "now".to_string();
    }
    let (n, unit) = if minutes < 60 {
        (minutes, "minute")
    } else if d.whole_hours() < 36 {
        (d.whole_hours(), "hour")
    } else {
        let from_date = to_eastern(from).date();
        let to_date = to_eastern(to).date();
        (
            i64::from(to_date.to_julian_day() - from_date.to_julian_day()),
            "day",
        )
    };
    let s = if n == 1 { "" } else { "s" };
    format!("in {n} {unit}{s}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn format_points_groups_signs_and_rounds() {
        assert_eq!(format_points(1247.5), "1,247.50");
        assert_eq!(format_points(-3.2), "-3.20");
        assert_eq!(format_points(9.999), "10.00");
        assert_eq!(format_points(1234567.0), "1,234,567.00");
    }

    #[test]
    fn format_thousands_groups_and_signs() {
        assert_eq!(format_thousands(700), "700");
        assert_eq!(format_thousands(5700), "5,700");
        assert_eq!(format_thousands(-1234567), "-1,234,567");
    }

    #[test]
    fn time_until_picks_the_coarsest_sensible_unit() {
        let at = datetime!(2025 - 11 - 23 12:00 -5);
        let case = |later, expect: &str| assert_eq!(time_until(at, later), expect);
        case(datetime!(2025 - 11 - 23 12:00:30 -5), "now");
        case(datetime!(2025 - 11 - 23 11:00 -5), "now"); // past: stop counting
        case(datetime!(2025 - 11 - 23 12:01 -5), "in 1 minute");
        case(datetime!(2025 - 11 - 23 12:45 -5), "in 45 minutes");
        case(datetime!(2025 - 11 - 23 13:30 -5), "in 1 hour");
        case(datetime!(2025 - 11 - 24 12:00 -5), "in 24 hours");
        case(datetime!(2025 - 11 - 26 12:00 -5), "in 3 days");
        case(datetime!(2025 - 11 - 24 23:59 -5), "in 35 hours");
        case(datetime!(2025 - 11 - 25 00:00 -5), "in 2 days");
    }
    #[test]
    fn time_until_uses_eastern_dates_for_transition_instants() {
        assert_eq!(
            time_until(
                datetime!(2025 - 11 - 02 04:30 UTC),
                datetime!(2025 - 11 - 06 18:00 UTC),
            ),
            "in 4 days"
        );
        assert_eq!(
            time_until(
                datetime!(2025 - 11 - 01 23:30 -5),
                datetime!(2025 - 11 - 06 13:00 -5),
            ),
            "in 4 days"
        );
    }

    #[test]
    fn time_until_normalizes_utc_midnight_before_counting_days() {
        assert_eq!(
            time_until(
                datetime!(2025 - 11 - 23 12:00 UTC),
                datetime!(2025 - 11 - 25 00:00 UTC),
            ),
            "in 1 day"
        );
    }

    #[test]
    fn time_until_uses_calendar_days_for_multi_day_deadlines() {
        // Thursday afternoon to Sunday's kickoff spans three calendar dates,
        // although fewer than 72 hours elapse.
        let at = datetime!(2025 - 09 - 04 16:00 -4);
        let kickoff = datetime!(2025 - 09 - 07 13:00 -4);
        assert_eq!(time_until(at, kickoff), "in 3 days");
    }
}
