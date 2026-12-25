//! The sky against an almanac, day files that are and are not what they should be, the pictures against those of the engine this
//! crate was ported from, and the place. But for one look at its clock nothing here reads anything of the computer it runs on.

mod almanac;
mod beside;
mod files;
mod pictures;
mod places;

/// Seconds since 1970 of a date and a time of day, UTC.
fn unix(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64 {
    // a year that begins in March has its leap day at the end
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day - 1 - 719_468;
    days * 86_400 + hour * 3600 + minute * 60
}

#[test]
fn the_tests_own_calendar_is_right() {
    assert_eq!(unix(1970, 1, 1, 0, 0), 0);
    assert_eq!(unix(2000, 2, 29, 12, 0), 951_825_600);
    assert_eq!(unix(2026, 12, 21, 0, 0), 1_797_811_200);
    assert_eq!(unix(1965, 1, 2, 21, 7), -157_603_980);
}
