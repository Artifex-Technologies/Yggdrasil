//! Moon in the rain: a full moon in a puddle at night, black and white. Drops fall, and their rings break the picture up.

use crate::noise::{chance, plane, Far};
use crate::{smooth, Cell, Grid};

const LIGHT: [f32; 3] = [0.93, 0.95, 1.0];

/// Drops a second on a square screen, how long the rings of one last, and how long it is seen falling.
const RATE: f64 = 3.2;
const RINGS: f64 = 2.6;
const FALL: f64 = 0.28;
/// How fast a ring gets wider (screen heights a second).
const SPREAD: f32 = 0.055;

/// The dark plains and the craters of our moon: where (in radii), how large, how dark. Made up.
const PLAINS: [(f32, f32, f32, f32); 9] = [
    (-0.38, -0.30, 0.34, 0.30),
    (0.06, -0.44, 0.24, 0.24),
    (0.36, -0.10, 0.30, 0.28),
    (-0.18, 0.12, 0.26, 0.20),
    (0.20, 0.38, 0.20, 0.16),
    (-0.52, 0.30, 0.18, 0.20),
    (0.62, 0.32, 0.13, 0.18),
    (-0.05, 0.68, 0.12, -0.14),
    (0.52, -0.52, 0.10, -0.12),
];

/// How rough the ground is, over the water where it is more than `BANK`.
const BANK: f32 = 0.60;

pub fn fill(g: &Grid, seed: u32, t: f64, work: &mut Vec<f32>, cells: &mut [Cell]) {
    // the way the water's surface leans in each cell, from the rings: to the side and down
    work.clear();
    work.resize(g.cols * g.rows * 3, 0.0);
    let rate = RATE * (g.wide as f64).clamp(0.5, 4.0);
    let first = ((t - RINGS) * rate).ceil() as i64;
    let last = ((t + FALL) * rate).floor() as i64;
    let place = |n: i64| {
        let n = n as i32;
        (chance(n, 1, seed) * g.wide, 0.04 + 0.96 * chance(n, 2, seed), 0.55 + 0.75 * chance(n, 3, seed))
    };
    for n in first..=last {
        let age = (t - n as f64 / rate) as f32;
        let (u, v, size) = place(n);
        if age < 0.0 {
            continue;
        }
        let far = 0.012 + age * SPREAD * size.sqrt();
        let left = (1.0 - age / RINGS as f32).max(0.0);
        let strong = size * left * left.sqrt();
        let (r, half) = (far + 0.012, 0.62);
        let cols = ((u - r) / g.du).floor().max(0.0) as usize..(((u + r) / g.du).ceil().max(0.0) as usize).min(g.cols);
        let rows = ((v - r * half) / g.dv).floor().max(0.0) as usize..(((v + r * half) / g.dv).ceil().max(0.0) as usize).min(g.rows);
        for y in rows {
            let dy = ((y as f32 + 0.5) * g.dv - v) / half;
            for x in cols.clone() {
                let dx = (x as f32 + 0.5) * g.du - u;
                let way = (dx * dx + dy * dy).sqrt();
                // three rings, the outer one the strongest, none before the drop's edge has come so far
                let back = far - way;
                if !(-0.012..=0.075).contains(&back) {
                    continue;
                }
                let lean = (back * 210.0).cos() * (1.0 - smooth(0.004, 0.075, back)) * smooth(-0.012, 0.0, back) * strong;
                let at = (y * g.cols + x) * 3;
                work[at] += lean * dx / way.max(0.004);
                work[at + 1] += lean * dy / way.max(0.004);
                work[at + 2] = work[at + 2].max(lean);
            }
        }
    }

    // the moon goes slowly from side to side, and a little up and down: no place of the screen is bright for long
    let turn = |seconds: f64, from: f64| ((t / seconds + from) * std::f64::consts::TAU).sin() as f32;
    let radius = 0.215 * (g.wide / 0.9).min(1.0);
    let side = (g.wide * 0.5 - radius * 1.08).max(0.0);
    let (mu, mv) = (g.wide * 0.5 + side * turn(1060.0, 0.03), 0.42 + 0.15 * turn(390.0, 0.0));
    let ground = (Far::new(t / 190.0), Far::new(t / 900.0));
    let wind = (Far::new(t * 0.12), Far::new(t * 0.55));
    let slow = (Far::new(t * 0.05), Far::new(-t * 0.30));
    let stone = (Far::new(t / 190.0 / 3.1 / g.du as f64).whole(), Far::new(t / 900.0 / 3.1 / g.dv as f64).whole());
    for (y, row) in cells.chunks_exact_mut(g.cols).take(g.rows).enumerate() {
        let v = (y as f32 + 0.5) * g.dv;
        // further from the moon the water is less still, so its light is drawn out below it
        let calm = 0.004 + 0.075 * smooth(mv + 0.08, 1.0, v);
        for (x, cell) in row.iter_mut().enumerate() {
            let u = (x as f32 + 0.5) * g.du;
            let from_middle = ((u / g.wide - 0.5).abs() * 2.0).powi(2) + ((v - 0.5).abs() * 2.0).powi(4) * 0.45;
            let land =
                plane(u * 3.1, v * 3.1, ground, seed ^ 11) * 0.72 + plane(u * 11.0, v * 11.0, (ground.0, ground.0), seed ^ 12) * 0.28;
            // (never over the moon and the way of its light)
            let clear = 1.0 - smooth(0.9, 2.3, (((u - mu) / radius).powi(2) + ((v - mv - 0.12) / radius * 0.62).powi(2)).sqrt());
            let bank = land + 0.42 * from_middle - 0.27 - 0.5 * clear;
            if bank > BANK {
                // gravel: lit where it is wet, along the water
                let (gx, gy) = (x as i32 + stone.0, y as i32 + stone.1);
                let one = chance(gx, gy, seed ^ 13);
                let shore = 1.0 - smooth(BANK, BANK + 0.035, bank);
                let light = (0.30 * one * one + 0.42 * smooth(0.86, 1.0, one)) * (0.45 + 0.4 * land) + shore * (0.18 + 0.45 * one);
                *cell = Cell::new(light, LIGHT, 0.06);
                continue;
            }
            let at = (y * g.cols + x) * 3;
            let (lean_u, lean_v, ring) = (work[at], work[at + 1], work[at + 2]);
            let sway = plane(u * 5.0, v * 48.0, wind, seed ^ 14) - 0.5;
            let mu = u + lean_u * 0.10 + sway * calm * 2.2 - mu;
            // below the moon its light is stretched downwards
            let below = (v - mv).max(0.0);
            let mv = (v + lean_v * 0.10 - mv) + sway * calm;
            let (ru, rv) = (mu / radius, mv / radius);
            let way = (ru * ru + rv * rv).sqrt();
            let mut light = 0.0;
            if way < 1.06 {
                let dark: f32 = PLAINS
                    .iter()
                    .map(|&(pu, pv, size, dark)| dark * (1.0 - smooth(0.45, 1.25, ((ru - pu).powi(2) + (rv - pv).powi(2)).sqrt() / size)))
                    .sum();
                light = (1.0 - dark - 0.10 * way * way) * (1.0 - smooth(0.97, 1.06, way));
            }
            let streak = smooth(0.44, 0.78, plane(u * 4.0, v * 70.0, slow, seed ^ 15));
            let path = (1.0 - smooth(0.35, 1.15, (mu / radius).abs()))
                * smooth(0.75, 1.1, way)
                * smooth(0.0, 0.06, below)
                * (1.0 - smooth(0.25, 0.62, below));
            let halo = 0.27 * (-(way - 1.0).max(0.0) * 1.15).exp() * (0.55 + 0.75 * streak);
            light = light.max(path * streak * 0.72).max(halo);
            // a ring shows by itself where the water is dark
            light += ring.max(0.0) * 0.60 * (1.0 - light);
            *cell = Cell::new(light, LIGHT, 0.22);
        }
    }

    // drops on their last way down: a short upright line, thinner at the top
    for n in first..=last {
        let age = (t - n as f64 / rate) as f32;
        let (u, v, size) = place(n);
        let x = (u / g.du) as usize;
        if !(-(FALL as f32)..0.03).contains(&age) || x >= g.cols {
            continue;
        }
        let foot = v + age.min(0.0) * 1.9;
        let long = 0.030 + 0.030 * size;
        let rows = ((foot - long) / g.dv).max(0.0) as usize..((foot / g.dv).max(0.0) as usize).min(g.rows);
        for y in rows {
            let k = 1.0 - (foot - (y as f32 + 0.5) * g.dv) / long;
            cells[y * g.cols + x] = Cell::new(0.25 + 0.5 * k.clamp(0.0, 1.0), LIGHT, 0.10);
        }
    }
}
