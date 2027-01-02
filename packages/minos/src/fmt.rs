//! Small formatting helpers shared by the app and the preview.

use std::time::{SystemTime, UNIX_EPOCH};

/// Whole seconds since 1970, less than 0 before that.
pub fn seconds(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64) - i64::from(e.duration().subsec_nanos() > 0),
    }
}

/// "Oct 10, 2026, 13:21" as the computer's clock said it then, written as the region and the chosen clock have it: what a person reads.
pub fn local(t: SystemTime) -> String {
    yggdrasil_conf::dates::at(&yggdrasil_ui::theme::day_and_time(), seconds(t))
}

/// A time in every month, before and after noon, as `local` writes them: no other is wider, but for its digits.
pub fn widest() -> impl Iterator<Item = String> {
    let form = yggdrasil_ui::theme::day_and_time();
    // (from the 15th of January 2027 on, every 30 days: a day of two digits in each month. At eleven, so the hour has two as well, also
    // when the clocks change)
    let eleven = 1_800_010_800 - utc_offset(1_800_010_800);
    (0..24).map(move |n| yggdrasil_conf::dates::at(&form, eleven + n / 2 * 30 * 86_400 + n % 2 * 43_200))
}

/// "2026-10-10 13:21" on the same clock, for the name of a file: a folder sorts by it.
pub fn stamp(t: SystemTime) -> String {
    let at = seconds(t);
    date(at + utc_offset(at))
}

/// The computer's time zone at that moment (its summer time too), in seconds east of UTC; 0 when it cannot be read.
pub fn utc_offset(at: i64) -> i64 {
    // SAFETY: localtime_r fills the tm given; both live on this stack
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&at, &mut tm) }.is_null() {
        return 0;
    }
    tm.tm_gmtoff as i64
}

/// "2026-10-10 13:21" in UTC, the same on every computer (no date crate needed for one column).
pub fn datetime(t: SystemTime) -> String {
    date(seconds(t))
}

/// The same for a time in seconds.
pub fn date(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

/// "1 file", "3,402 files".
pub fn count(n: u64, one: &str) -> String {
    let digits = n.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("{grouped} {one}{}", if n == 1 { "" } else { "s" })
}

/// "1 folder, 2 files", without what there is none of. "Nothing" when there is neither.
pub fn contents(folders: u64, files: u64) -> String {
    match (folders, files) {
        (0, 0) => "Nothing".into(),
        (0, _) => count(files, "file"),
        (_, 0) => count(folders, "folder"),
        _ => format!("{}, {}", count(folders, "folder"), count(files, "file")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn counts_are_worded_as_a_person_says_them() {
        assert_eq!([0, 1, 3402, 1_234_567].map(|n| count(n, "file")), ["0 files", "1 file", "3,402 files", "1,234,567 files"]);
        let said = [(1, 2), (2, 1), (0, 1), (0, 3), (1, 0), (0, 0)].map(|(folders, files)| contents(folders, files));
        assert_eq!(said, ["1 folder, 2 files", "2 folders, 1 file", "1 file", "3 files", "1 folder", "Nothing"]);
    }

    /// What the clock said, in winter and in summer: this test runs itself in a zone seven hours west of UTC, six in summer.
    #[test]
    fn a_person_reads_their_own_time() {
        if std::env::var_os("MINOS_TEST_ZONE").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "fmt::tests::a_person_reads_their_own_time"])
                .envs([("MINOS_TEST_ZONE", "1"), ("TZ", "MST7MDT,M3.2.0,M11.1.0"), ("LC_ALL", "en_US.UTF-8")])
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        // 2026-12-31 01:30 and 2026-07-01 12:00 in UTC
        let (winter, summer) = (UNIX_EPOCH + Duration::from_secs(1_798_680_600), UNIX_EPOCH + Duration::from_secs(1_782_907_200));
        assert_eq!([local(winter), local(summer)], ["Dec 30, 2026, 18:30", "Jul 1, 2026, 06:00"]);
        assert_eq!([stamp(winter), stamp(summer)], ["2026-12-30 18:30", "2026-07-01 06:00"]);
        // a column is as wide as the widest: each month is there, with two digits wherever there can be two
        let widest: Vec<String> = widest().collect();
        for month in ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"] {
            assert_eq!(
                widest.iter().filter(|d| d.starts_with(month) && d.len() == "Dec 30, 2026, 18:30".len()).count(),
                2,
                "{month}: {widest:?}"
            );
        }
        // an archive's file says the time that it gets when it is taken out: 7-Zip writes both by the offset of today
        let now = seconds(SystemTime::now());
        let listed =
            crate::archive::parse_listing(&format!("Path = a\nModified = {}:00\n", stamp(UNIX_EPOCH + Duration::from_secs(now as u64))));
        assert_eq!(listed[0].modified.map(seconds), Some(now - now.rem_euclid(60)));
    }

    #[test]
    fn formats_known_instants() {
        assert_eq!(datetime(UNIX_EPOCH), "1970-01-01 00:00");
        assert_eq!(datetime(UNIX_EPOCH + Duration::from_secs(1_791_638_519)), "2026-10-10 13:21");
        // leap day
        assert_eq!(datetime(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29 00:00");
        // a scan with the date of the old photo
        assert_eq!(datetime(UNIX_EPOCH - Duration::from_millis(500)), "1969-12-31 23:59");
        assert_eq!((datetime(UNIX_EPOCH - Duration::from_secs(460_468_800)), seconds(UNIX_EPOCH)), ("1955-05-30 12:00".into(), 0));
    }
}
