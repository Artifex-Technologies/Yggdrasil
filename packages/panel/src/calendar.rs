//! Month grids for the date popover. Weeks start on Sunday, like the picture it follows.

use yggdrasil_conf::dates;

pub const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
pub const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// Day of the week, 0 = Sunday (Sakamoto's method).
pub fn weekday(y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i32).rem_euclid(7)) as u32
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// The month `delta` months from (y, m).
pub fn shift_month(y: i32, m: u32, delta: i32) -> (i32, u32) {
    let idx = y * 12 + (m as i32 - 1) + delta;
    (idx.div_euclid(12), (idx.rem_euclid(12) + 1) as u32)
}

/// Six rows of seven days: (day of the month, belongs to this month). The first and last rows
/// show the end of the month before and the start of the next, which the popover draws dimmer.
pub fn grid(y: i32, m: u32) -> [[(u32, bool); 7]; 6] {
    let lead = weekday(y, m, 1) as i32;
    let (py, pm) = shift_month(y, m, -1);
    let prev_days = days_in_month(py, pm) as i32;
    let this = days_in_month(y, m) as i32;
    let mut g = [[(0u32, false); 7]; 6];
    for (i, cell) in g.iter_mut().flatten().enumerate() {
        let n = i as i32 - lead + 1;
        *cell = if n < 1 {
            ((prev_days + n) as u32, false)
        } else if n > this {
            ((n - this) as u32, false)
        } else {
            (n as u32, true)
        };
    }
    g
}

/// "Saturday, December 19, 2026"; with `short`, "Saturday, Dec 19, 2026" (12-hour times are longer, so the month gives way).
pub fn full_date(y: i32, m: u32, d: u32, short: bool) -> String {
    let month = MONTHS[(m - 1) as usize];
    written(dates::month_first(), DAYS[weekday(y, m, d) as usize], if short { &month[..3] } else { month }, d, Some(y))
}

/// "Saturday, December 19": the notification centre's calendar card, as Windows 11 heads it (the year is with the month below).
pub fn day_title(y: i32, m: u32, d: u32) -> String {
    written(dates::month_first(), DAYS[weekday(y, m, d) as usize], MONTHS[(m - 1) as usize], d, None)
}

/// "Sat, Dec 19", with the year when it is `with_year`: for a line in a list.
pub fn short_day((y, m, d): (i32, u32, u32), with_year: bool) -> String {
    let (day, month) = (&DAYS[weekday(y, m, d) as usize][..3], &MONTHS[(m - 1) as usize][..3]);
    written(dates::month_first(), day, month, d, with_year.then_some(y))
}

/// "Saturday, December 19, 2026", or "Saturday, 19 December 2026" where the day comes first.
fn written(month_first: bool, weekday: &str, month: &str, d: u32, year: Option<i32>) -> String {
    let (day, comma) = if month_first { (format!("{month} {d}"), ",") } else { (format!("{d} {month}"), "") };
    format!("{weekday}, {day}{}", year.map(|y| format!("{comma} {y}")).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_are_right() {
        assert_eq!(weekday(2020, 11, 6), 5); // Friday, the picture's date
        assert_eq!(weekday(1993, 12, 19), 0); // a Sunday
        assert_eq!(weekday(2000, 2, 29), 2);
    }

    #[test]
    fn month_lengths_and_shifts() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 10, 14), (2027, 12));
    }

    #[test]
    fn the_grid_for_november_2020_matches_the_picture() {
        let g = grid(2020, 11);
        // 1 Nov 2020 was a Sunday: the first row starts with 1 and runs to 7.
        assert_eq!(g[0].map(|c| c.0), [1, 2, 3, 4, 5, 6, 7]);
        assert!(g[0].iter().all(|c| c.1));
        // The last week runs on into December.
        assert_eq!(g[4].map(|c| c.0), [29, 30, 1, 2, 3, 4, 5]);
        assert_eq!(g[4].map(|c| c.1), [true, true, false, false, false, false, false]);
    }

    #[test]
    fn a_month_starting_midweek_shows_the_end_of_the_one_before() {
        let g = grid(2026, 10); // 1 Oct 2026 is a Thursday
        assert_eq!(g[0].map(|c| (c.0, c.1)), [(27, false), (28, false), (29, false), (30, false), (1, true), (2, true), (3, true)]);
    }

    #[test]
    fn full_date_reads_like_the_header() {
        let words = |first| [written(first, "Friday", "November", 6, Some(2020)), written(first, "Friday", "December", 4, None)];
        assert_eq!(words(true), ["Friday, November 6, 2020", "Friday, December 4"]);
        assert_eq!(words(false), ["Friday, 6 November 2020", "Friday, 4 December"]);
        let here = |month: &str, d, year| written(dates::month_first(), "Sunday", month, d, year);
        assert_eq!(full_date(1993, 12, 19, false), here("December", 19, Some(1993)));
        assert_eq!(full_date(1993, 12, 19, true), here("Dec", 19, Some(1993)));
        assert_eq!(day_title(2026, 12, 6), here("December", 6, None));
    }
}
