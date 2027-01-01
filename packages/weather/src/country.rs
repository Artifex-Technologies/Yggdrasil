//! Whether a place is certainly in a country, worked out on this computer, so that nobody is asked for it. Each list has the cells
//! of 0.01 degrees that are wholly in the country, its waters to the territorial limit included (made from the official outlines by
//! examples/cells.rs; where they are from is in the README). A place is asked about by its two decimals, so a cell is all the places
//! that round to the same point, and that point. A cell that the border goes through is in no list: there nothing is certain.

use geolocate::round2;

pub const GERMANY: &str = include_str!("../data/germany.txt");
pub const AUSTRIA: &str = include_str!("../data/austria.txt");

pub fn has(country: &str, lat: f64, lon: f64) -> bool {
    let hundredths = |x: f64| (round2(x) * 100.0).round() as i32;
    let (row, cell) = (hundredths(lat), hundredths(lon));
    let rows = country.lines().filter(|l| !l.starts_with('#')).map(|l| l.split(' ').filter_map(|n| n.parse::<i32>().ok()));
    for mut numbers in rows {
        if numbers.next() == Some(row) {
            while let (Some(first), Some(last)) = (numbers.next(), numbers.next()) {
                if (first..=last).contains(&cell) {
                    return true;
                }
            }
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "D", "A" or "" for a place.
    fn of(lat: f64, lon: f64) -> String {
        [("D", GERMANY), ("A", AUSTRIA)].iter().filter(|(_, c)| has(c, lat, lon)).map(|(n, _)| *n).collect()
    }

    #[test]
    fn towns_on_both_sides_of_the_borders() {
        for (town, lat, lon, country) in [
            ("Berlin", 52.52, 13.405, "D"),
            ("Hamburg", 53.5511, 9.9937, "D"),
            ("Helgoland", 54.1829, 7.8868, "D"),
            ("Flensburg", 54.7843, 9.4396, "D"),
            ("Krus\u{e5}", 54.85, 9.4022, ""),
            ("Ahlbeck", 53.94, 14.189, "D"),
            ("\u{15a}winouj\u{15b}cie", 53.9105, 14.2471, ""),
            ("Frankfurt (Oder)", 52.3424, 14.5498, "D"),
            ("S\u{142}ubice", 52.3506, 14.5606, ""),
            ("G\u{f6}rlitz", 51.1526, 14.9869, "D"),
            ("Zgorzelec", 51.1494, 15.0083, ""),
            ("Aachen", 50.7766, 6.0834, "D"),
            ("Vaals", 50.7708, 6.0180, ""),
            ("Kehl", 48.5730, 7.8152, "D"),
            ("Strasbourg", 48.5839, 7.7455, ""),
            ("Basel", 47.5584, 7.5733, ""),
            ("Schaffhausen", 47.6973, 8.6349, ""),
            ("Jestetten", 47.6525, 8.5708, "D"),
            ("Freilassing", 47.8409, 12.9813, "D"),
            ("Salzburg", 47.7994, 13.0440, "A"),
            ("Lindau", 47.5461, 9.6840, "D"),
            ("Bregenz", 47.5031, 9.7471, "A"),
            ("Feldkirch", 47.2382, 9.5983, "A"),
            ("Vaduz", 47.1410, 9.5209, ""),
            ("Vienna", 48.2082, 16.3738, "A"),
            ("Hainburg", 48.1467, 16.9450, "A"),
            ("Bratislava", 48.1486, 17.1077, ""),
            ("Gm\u{fc}nd", 48.7693, 14.9868, "A"),
            ("\u{10c}esk\u{e9} Velenice", 48.7689, 14.9636, ""),
            ("Brenner", 47.0017, 11.5050, ""),
            ("Sopron", 47.6817, 16.5845, ""),
            // Germany's outline is drawn for 1:250,000, and here Austria's own goes through the cell
            ("the lake off Lindau", 47.53, 9.68, ""),
            // the border goes through their cells: not certain
            ("Konstanz", 47.6603, 9.1758, ""),
            ("Kreuzlingen", 47.6450, 9.1783, ""),
            ("Braunau", 48.2563, 13.0434, ""),
            ("Paris", 48.8566, 2.3522, ""),
            ("nowhere", f64::NAN, 0.0, ""),
        ] {
            assert_eq!(of(lat, lon), country, "{town}");
        }
    }

    #[test]
    fn no_cell_is_in_two_countries_and_every_line_is_read() {
        let all = |country: &str| {
            let mut cells = std::collections::HashSet::new();
            for l in country.lines().filter(|l| !l.starts_with('#')) {
                let n: Vec<i32> = l.split(' ').map(|n| n.parse().unwrap()).collect();
                assert!(n.len() >= 3 && n.len() % 2 == 1 && n[1..].chunks(2).all(|r| r[0] <= r[1]), "{l}");
                cells.extend(n[1..].chunks(2).flat_map(|r| r[0]..=r[1]).map(|c| (n[0], c)));
            }
            cells
        };
        // "4729 1020 1025"
        let ends = [10.19, 10.2, 10.25, 10.26].map(|lon| has(GERMANY, 47.29, lon));
        assert_eq!(ends, [false, true, true, false]);
        let [d, a] = [GERMANY, AUSTRIA].map(all);
        assert!(d.is_disjoint(&a));
    }
}
