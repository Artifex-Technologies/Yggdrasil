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

#[cfg(test)]
mod tests {
    use super::*;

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
        let write = |pattern: &str| {
            let (pattern, mut text) = (std::ffi::CString::new(pattern).unwrap(), [0u8; 64]);
            // SAFETY: tm is plain numbers, and strftime writes no more than it is given room for
            let n = unsafe {
                let mut tm: libc::tm = std::mem::zeroed();
                (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_wday) = (127, 0, 1, 5);
                libc::strftime(text.as_mut_ptr().cast(), text.len(), pattern.as_ptr(), &tm)
            };
            String::from_utf8_lossy(&text[..n]).into_owned()
        };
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
}
