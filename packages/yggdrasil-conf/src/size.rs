//! How the desktop writes the size of a file, a disk or a download (YGG-784): in steps of 1024, as Windows counts, with the units
//! written KB, MB, GB and TB. Every app calls this, so a disk has one size everywhere. (A speed, such as MB/s, is no size, and
//! what another program says of itself, such as Flatpak's "81.9 MB", keeps that program's way of counting.)

/// BYTES for people, in about three digits: "12 B", "1.5 KB", "29.8 GB", "932 GB".
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut u) = (bytes as f64, 0);
    // (what would be rounded up to 1024 is one of the next unit)
    while v >= 1023.5 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    // (and what would be rounded up to 100.0 is 100)
    if u == 0 || v >= 99.95 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_counted_as_windows_counts_them() {
        for (bytes, text) in [
            (0, "0 B"),
            (10, "10 B"),
            (1023, "1023 B"),
            (1024, "1.0 KB"),
            (1536, "1.5 KB"),
            (10_000_000, "9.5 MB"),
            (10 << 30, "10.0 GB"),
            (32_000_000_000, "29.8 GB"), // a stick sold as 32 GB
            (512 << 20, "512 MB"),
            (1_000_204_886_016, "932 GB"), // a disk sold as 1 TB
            (1000 << 30, "1000 GB"),
            (1 << 40, "1.0 TB"),
            (2048 << 40, "2048 TB"),
        ] {
            assert_eq!(human_size(bytes), text, "{bytes}");
        }
    }

    #[test]
    fn a_size_that_rounds_up_to_a_step_is_one_of_the_next_unit() {
        for (from, unit, next) in [(10, "KB", "1.0 MB"), (20, "MB", "1.0 GB"), (30, "GB", "1.0 TB")] {
            let half = (1023 << from) + (1 << (from - 1)); // 1023.5
            assert_eq!(human_size(half - 1), format!("1023 {unit}"));
            assert_eq!(human_size(half), next);
            assert_eq!(human_size((1024 << from) - 1), next);
        }
    }

    #[test]
    fn from_a_hundred_on_there_is_no_decimal() {
        // 99.95 MB is 104,805,171.2 bytes
        assert_eq!(human_size(104_805_171), "99.9 MB");
        assert_eq!(human_size(104_805_172), "100 MB", "not 100.0 MB");
        assert_eq!(human_size(100 << 20), "100 MB");
        assert_eq!(human_size((100 << 20) + (3 << 18)), "101 MB");
    }
}
