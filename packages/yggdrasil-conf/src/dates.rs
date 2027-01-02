//! How a date is written for a person: the month first where the region writes it so ("Jan 1"), the day first elsewhere ("1 Jan"). The
//! names of the months and days stay English, as all the text in the apps. Each function gives the pattern for strftime (libc's and
//! jiff's read these alike).
//!
//! The region is read once: a change in Settings counts for a program from its next start.

use std::sync::OnceLock;

struct Patterns {
    long: &'static str,
    bar: &'static str,
    day: &'static str,
    day_year: &'static str,
}

const MONTH_FIRST: Patterns = Patterns { long: "%A, %B %-d, %Y", bar: "%a %b %-d", day: "%b %-d", day_year: "%b %-d, %Y" };
const DAY_FIRST: Patterns = Patterns { long: "%A, %-d %B %Y", bar: "%a %-d %b", day: "%-d %b", day_year: "%-d %b %Y" };

/// The regions that write the month before the day, whatever the language.
const REGIONS: [&str; 8] = ["US", "PR", "GU", "VI", "AS", "MP", "UM", "PH"];
/// The languages that do so in every region (most of them with the year before both).
const LANGUAGES: [&str; 11] = ["zh", "yue", "cmn", "hak", "nan", "lzh", "ja", "ko", "hu", "lt", "mn"];

/// This person's region for dates and times, by its name in the system ("en_US.UTF-8"). Empty: none is set.
fn region() -> String {
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    ["LC_ALL", "LC_TIME", "LANG"].into_iter().find_map(set).unwrap_or_default()
}

fn month_first_in(region: &str) -> bool {
    let name = region.split(['.', '@']).next().unwrap_or_default();
    let (language, country) = name.split_once('_').unwrap_or((name, ""));
    // (no region at all is the system's own English, which is American. Canada's English has the month first, its French doesn't)
    ["", "C", "POSIX", "en", "en_CA"].contains(&name) || REGIONS.contains(&country) || LANGUAGES.contains(&language)
}

/// Whether this person writes the month before the day.
pub fn month_first() -> bool {
    static FIRST: OnceLock<bool> = OnceLock::new();
    *FIRST.get_or_init(|| month_first_in(&region()))
}

fn patterns(month_first: bool) -> &'static Patterns {
    if month_first {
        &MONTH_FIRST
    } else {
        &DAY_FIRST
    }
}

/// "Friday, January 1, 2027" or "Friday, 1 January 2027".
pub fn long() -> &'static str {
    patterns(month_first()).long
}

/// "Fri Jan 1" or "Fri 1 Jan", for the bar.
pub fn bar() -> &'static str {
    patterns(month_first()).bar
}

/// "Jan 1" or "1 Jan".
pub fn day() -> &'static str {
    patterns(month_first()).day
}

/// "Jan 1, 2027" or "1 Jan 2027".
pub fn day_year() -> &'static str {
    patterns(month_first()).day_year
}

/// The time `seconds` (since 1970) on this computer's clock.
#[cfg(unix)]
fn local(seconds: i64) -> Option<libc::tm> {
    // SAFETY: tm is plain numbers, and localtime_r only fills it
    unsafe {
        let (mut tm, time): (libc::tm, _) = (std::mem::zeroed(), seconds as libc::time_t);
        (!libc::localtime_r(&time, &mut tm).is_null()).then_some(tm)
    }
}

#[cfg(unix)]
fn write(pattern: &str, tm: &libc::tm) -> String {
    let (pattern, mut text) = (std::ffi::CString::new(pattern).unwrap_or_default(), [0u8; 64]);
    // SAFETY: strftime writes no more than it is given room for
    let n = unsafe { libc::strftime(text.as_mut_ptr().cast(), text.len(), pattern.as_ptr(), tm) };
    String::from_utf8_lossy(&text[..n]).into_owned()
}

/// A time (seconds since 1970) on this computer's clock, by one of the patterns above, alone or with a clock's ("%H:%M") behind it.
/// Empty for a time that no calendar has.
#[cfg(unix)]
pub fn at(pattern: &str, seconds: i64) -> String {
    local(seconds).map(|tm| write(pattern, &tm)).unwrap_or_default()
}

/// How long ago `then` was: "just now", "5 min ago", "1 hour ago", "3 hours ago", "yesterday", then the day: "Nov 30", with its year
/// when that is another one. Both are seconds since 1970. It begins with a small letter, to go into a sentence.
#[cfg(unix)]
pub fn ago(then: i64, now: i64) -> String {
    ago_by(then, now, patterns(month_first()), local)
}

#[cfg(unix)]
fn ago_by(then: i64, now: i64, patterns: &Patterns, local: fn(i64) -> Option<libc::tm>) -> String {
    match now.saturating_sub(then) {
        // (a time that is still to come: the clock was set back)
        ..60 => return "just now".into(),
        s @ 60..3600 => return format!("{} min ago", s / 60),
        3600..7200 => return "1 hour ago".into(),
        s @ 7200..86_400 => return format!("{} hours ago", s / 3600),
        _ => {}
    }
    let (Some(was), Some(is)) = (local(then), local(now)) else { return String::new() };
    let day = |tm: &libc::tm| (tm.tm_year, tm.tm_yday);
    // (twelve hours before this day began it was the day before, also when the clocks change)
    let since_midnight = i64::from(is.tm_hour) * 3600 + i64::from(is.tm_min) * 60 + i64::from(is.tm_sec);
    if local(now - since_midnight - 43_200).is_some_and(|before| day(&before) == day(&was)) {
        return "yesterday".into();
    }
    write(if was.tm_year == is.tm_year { patterns.day } else { patterns.day_year }, &was)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn utc(seconds: i64) -> Option<libc::tm> {
        // SAFETY: tm is plain numbers, and gmtime_r only fills it
        unsafe {
            let (mut tm, time): (libc::tm, _) = (std::mem::zeroed(), seconds as libc::time_t);
            (!libc::gmtime_r(&time, &mut tm).is_null()).then_some(tm)
        }
    }

    #[test]
    fn the_month_comes_first_only_where_the_region_writes_it_so() {
        for first in ["", "C", "C.UTF-8", "POSIX", "en", "en_US", "en_US.UTF-8", "es_US.UTF-8", "en_CA.UTF-8", "en_PH.UTF-8", "fil_PH"] {
            assert!(month_first_in(first), "{first}");
        }
        for first in ["ja_JP.UTF-8", "zh_CN.UTF-8", "zh_TW", "ko_KR.utf8", "hu_HU.UTF-8", "lt_LT.UTF-8"] {
            assert!(month_first_in(first), "{first}");
        }
        for day in [
            "en_GB.UTF-8",
            "en_AU",
            "en_IE.UTF-8",
            "de_DE.UTF-8",
            "de_DE@euro",
            "de_AT.UTF-8",
            "fr_FR",
            "fr_CA.UTF-8",
            "es_ES",
            "sr_RS@latin",
            "xx",
        ] {
            assert!(!month_first_in(day), "{day}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_date_reads_as_it_should_in_both_orders() {
        // (the first of January 2027, a Friday, in the middle of the day)
        let friday = utc(1_798_804_800).unwrap();
        let write = |pattern: &str| write(pattern, &friday);
        let all = |first: bool| {
            let p = patterns(first);
            [p.long, p.bar, p.day, p.day_year].map(write)
        };
        assert_eq!(all(true), ["Friday, January 1, 2027", "Fri Jan 1", "Jan 1", "Jan 1, 2027"]);
        assert_eq!(all(false), ["Friday, 1 January 2027", "Fri 1 Jan", "1 Jan", "1 Jan 2027"]);
    }

    /// Each function gives its own pattern of the one order this program reads in.
    #[test]
    fn all_of_them_follow_the_same_region() {
        let p = patterns(month_first());
        assert_eq!([long(), bar(), day(), day_year()], [p.long, p.bar, p.day, p.day_year]);
        assert_eq!(month_first(), month_first_in(&region()));
    }

    #[cfg(unix)]
    #[test]
    fn an_age_is_told_in_minutes_hours_and_days_then_as_the_date() {
        // noon on the 30th of November 2026, and two in the morning on the second of January 2027
        let (noon, night) = (1_796_040_000, 1_798_855_200);
        let ago = |seconds: i64, now: i64| ago_by(now - seconds, now, &MONTH_FIRST, utc);
        for (seconds, said) in [
            (-500, "just now"),
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (300, "5 min ago"),
            (3599, "59 min ago"),
            (3600, "1 hour ago"),
            (7199, "1 hour ago"),
            (7200, "2 hours ago"),
            (86_399, "23 hours ago"),
            (86_400, "yesterday"),
            (36 * 3600, "yesterday"),
            (36 * 3600 + 1, "Nov 28"),
            (20 * 86_400, "Nov 10"),
            (365 * 86_400, "Nov 30, 2025"),
        ] {
            assert_eq!(ago(seconds, noon), said, "{seconds}");
        }
        // yesterday is the day before, not any time up to 48 hours ago
        assert_eq!(ago(25 * 3600, night), "yesterday");
        assert_eq!(ago(27 * 3600, night), "Dec 31, 2026");
        assert_eq!(ago_by(noon - 20 * 86_400, noon, &DAY_FIRST, utc), "10 Nov");
        // the public one, on this computer's own clock
        assert_eq!(super::ago(noon - 300, noon), "5 min ago");
        assert_eq!(super::ago(noon - 20 * 86_400, noon), at(day(), noon - 20 * 86_400));
    }
}
