//! Makes a country's list of cells (data/*.txt, read by src/country.rs) from its official outline:
//!
//!     cargo run --release --example cells -- "Germany" "where it is from" 0.001 vg250_sta.json > data/germany.txt
//!
//! The files are GeoJSON in degrees (EPSG:4326 or 4258); every polygon in them belongs to the country, and its waters to the
//! territorial limit should be in them, so that islands and the coast are. The number is how far past a cell's edge it has to be in the
//! country as well, in degrees: as far as the outline can be wrong. The README says where the two come from, and with which number.

use serde_json::Value;
use std::collections::BTreeSet;

/// Lines looked along in each cell.
const LINES: usize = 25;
/// Two parts with less between them are one: the municipalities of one country, drawn beside each other.
const SEAM: f64 = 0.0002;

type Point = (f64, f64);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [name, source, past, files @ ..] = args.as_slice() else { panic!("usage: cells NAME SOURCE DEGREES FILE...") };
    let past: f64 = past.parse().expect("degrees");
    let mut polygons = vec![];
    for f in files {
        collect(&serde_json::from_str(&std::fs::read_to_string(f).expect("the file")).expect("JSON"), &mut polygons);
    }
    println!("# {name}: the cells of 0.01 degrees that are wholly in it. Each row: the latitude in hundredths, then the first and the");
    println!("# last longitude of every run. Made by examples/cells.rs from {source}");
    let edges: Vec<(usize, Point, Point)> = polygons
        .iter()
        .enumerate()
        .flat_map(|(i, rings)| rings.iter().flat_map(move |r: &Vec<Point>| r.windows(2).map(move |w| (i, w[0], w[1]))))
        .collect();
    let hundredth = |y: f64| (y * 100.0).round() as i32;
    let (south, north) = edges.iter().fold((90.0, -90.0), |(s, n), (_, a, _)| (a.1.min(s), a.1.max(n)));
    for row in hundredth(south)..=hundredth(north) {
        let (low, high) = (f64::from(row) / 100.0 - 0.005 - past, f64::from(row) / 100.0 + 0.005 + past);
        let near: Vec<_> = edges.iter().filter(|(_, a, b)| a.1.min(b.1) <= high + 1e-6 && a.1.max(b.1) >= low).collect();
        let mut cells: Option<BTreeSet<i32>> = None;
        for i in 0..LINES {
            // (a hair beside the corners, which have four decimals)
            let on = along(&near, low + (high - low) * i as f64 / (LINES - 1) as f64 + 1.3e-7, past);
            cells = Some(match cells {
                Some(c) => c.intersection(&on).copied().collect(),
                None => on,
            });
        }
        let runs = runs(&cells.unwrap_or_default());
        if !runs.is_empty() {
            println!("{row}{}", runs.iter().map(|(a, b)| format!(" {a} {b}")).collect::<String>());
        }
    }
}

/// Every polygon in `v`, each as its rings, the first the outer one.
fn collect(v: &Value, out: &mut Vec<Vec<Vec<Point>>>) {
    let rings = |p: &Value| {
        let point = |c: &Value| (c[0].as_f64().expect("a longitude"), c[1].as_f64().expect("a latitude"));
        p.as_array().expect("rings").iter().map(|r| r.as_array().expect("points").iter().map(point).collect()).collect()
    };
    match (v["type"].as_str(), v) {
        (Some("Polygon"), _) => out.push(rings(&v["coordinates"])),
        (Some("MultiPolygon"), _) => out.extend(v["coordinates"].as_array().expect("polygons").iter().map(rings)),
        (_, Value::Array(a)) => a.iter().for_each(|v| collect(v, out)),
        (_, Value::Object(o)) => o.values().for_each(|v| collect(v, out)),
        _ => {}
    }
}

/// The cells that the line at latitude `y` crosses inside of the country from edge to edge, and `past` beyond both.
fn along(edges: &[&(usize, Point, Point)], y: f64, past: f64) -> BTreeSet<i32> {
    let mut at: Vec<(usize, f64)> = edges
        .iter()
        .filter(|(_, a, b)| (a.1 <= y) != (b.1 <= y))
        .map(|(i, a, b)| (*i, a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1)))
        .collect();
    at.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
    let mut parts: Vec<Point> = at.chunks(2).map(|c| (c[0].1, c[1].1)).collect();
    parts.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
    let mut joined: Vec<Point> = vec![];
    for (from, to) in parts {
        match joined.last_mut() {
            Some(l) if from <= l.1 + SEAM => l.1 = l.1.max(to),
            _ => joined.push((from, to)),
        }
    }
    let cells = |(from, to): Point| ((from + 0.005 + past) * 100.0).ceil() as i32..=((to - 0.005 - past) * 100.0).floor() as i32;
    joined.into_iter().flat_map(cells).collect()
}

fn runs(cells: &BTreeSet<i32>) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = vec![];
    for &c in cells {
        match out.last_mut() {
            Some(r) if c == r.1 + 1 => r.1 = c,
            _ => out.push((c, c)),
        }
    }
    out
}
