//! Shore: waves run up dark sand and back, seen from above. The sea is at the top right, the waterline goes across.

use crate::noise::{chance, line, plane, Far};
use crate::{mix, mix3, smooth, Cell, Grid};

const SAND: [f32; 3] = [0.74, 0.62, 0.44];
const WET: [f32; 3] = [0.46, 0.40, 0.33];
const FOAM: [f32; 3] = [0.86, 0.90, 0.90];
const NEAR: [f32; 3] = [0.34, 0.58, 0.56];
const DEEP: [f32; 3] = [0.22, 0.36, 0.46];

/// The two wave trains: how long one takes from wave to wave, in seconds.
const TRAINS: [f64; 2] = [10.0, 13.7];
/// Points along the waterline that are worked out, and how far it goes (in screen heights) between two.
const STEP: f32 = 0.02;

/// How far up the sand a wave of train `k` stands at `t`, and how long ago (0 to 1 of its time) it began. It runs up fast and
/// slides back slowly, and begins and ends at nothing.
fn wave(k: usize, t: f64, seed: u32) -> (f32, f32) {
    let way = t / TRAINS[k] + 0.5 * k as f64;
    let n = way.floor();
    let p = (way - n) as f32;
    let high = 0.17 + 0.17 * chance(n as i64 as i32, k as i32, seed ^ 0x5a);
    let up = if p < 0.32 { 1.0 - (1.0 - p / 0.32).powi(2) } else { 1.0 - smooth(0.32, 1.0, p) };
    (high * up, p)
}

pub fn fill(g: &Grid, seed: u32, t: f64, work: &mut Vec<f32>, cells: &mut [Cell]) {
    // the waterline's way over the screen: down from left to right, less steep on a wide one
    let slope = (0.75 / g.wide).clamp(0.25, 1.1);
    let norm = 1.0 / (1.0 + slope * slope).sqrt();
    // the view goes along the shore, one screen height in ten minutes, and the sea comes and goes a little
    let along = t / 600.0;
    let tide = 0.04 * (t / 170.0 * std::f64::consts::TAU).sin() as f32;
    let (shape, small) = (Far::new(along * 1.3), Far::new(along * 7.0));
    let still = Far::new(0.0);

    // along the line: where the water ends, how far it was up in the last seconds, how fresh its foam is, and each train's
    let reach = (g.wide + slope) * norm + 2.0 * STEP;
    let points = (reach / STEP) as usize + 3;
    work.clear();
    for i in 0..points {
        let s = i as f32 * STEP;
        let coast = 0.16 * (line(s * 1.3, shape, seed) - 0.5) + 0.05 * (line(s * 7.0, small, seed ^ 1) - 0.5);
        let mut front = f32::MIN;
        let mut fresh = 0.0;
        for k in 0..TRAINS.len() {
            // a wave does not come in everywhere at once, nor equally far
            let late = 3.4 * line(s * 1.7, Far::new(along * 1.7 + 40.0 * k as f64), seed ^ 2) as f64;
            let (up, p) = wave(k, t - late, seed);
            let up = up * (0.55 + 0.9 * line(s * 2.6, Far::new(along * 2.6 + t / 45.0), seed ^ 3 ^ k as u32));
            if up > front {
                (front, fresh) = (up, 1.0 - smooth(0.25, 0.95, p));
            }
        }
        // the sand stays wet for a while: where the water was
        let mut wet = front;
        for ago in [1.5, 3.0, 5.0] {
            for k in 0..TRAINS.len() {
                let late = 3.4 * line(s * 1.7, Far::new(along * 1.7 + 40.0 * k as f64), seed ^ 2) as f64;
                let up = wave(k, t - late - ago, seed).0;
                let up = up * (0.55 + 0.9 * line(s * 2.6, Far::new(along * 2.6 + t / 45.0), seed ^ 3 ^ k as u32));
                wet = wet.max(up - 0.004 * ago as f32);
            }
        }
        work.extend([coast + tide + front, coast + tide + wet, fresh]);
    }

    let lace = (Far::new(along * 26.0), Far::new(t * 0.10));
    let fine = (Far::new(along * 60.0), Far::new(t * 0.23));
    let swell = (Far::new(along * 3.0), Far::new(t * 0.21));
    let glint = (Far::new(along * 22.0), Far::new(t * 0.5));
    // (the grains go with the view, a whole cell at a time)
    let grain = Far::new(along / g.du as f64 * norm as f64).whole();
    let down = Far::new(along / g.dv as f64 * (slope * norm) as f64).whole();
    let middle = g.wide * 0.5;
    for (y, row) in cells.chunks_exact_mut(g.cols).take(g.rows).enumerate() {
        let v = (y as f32 + 0.5) * g.dv;
        for (x, cell) in row.iter_mut().enumerate() {
            let u = (x as f32 + 0.5) * g.du;
            // along the waterline, and how far up the sand (down left) from its middle
            let s = (u + v * slope) * norm;
            let d = ((v - 0.44) - (u - middle) * slope) * norm;
            let at = s / STEP;
            let (i, k) = (at as usize, at.fract());
            let [front, wet, fresh] = std::array::from_fn(|n| mix(work[i * 3 + n], work[i * 3 + 3 + n], k));
            let rough = plane(s * 26.0, d * 26.0, lace, seed ^ 4);
            // how deep under the water's edge
            let under = front - d + 0.035 * (rough - 0.5);
            *cell = if under > 0.0 {
                let bits = plane(s * 60.0, d * 60.0, fine, seed ^ 5);
                // the edge itself, a thick band while the wave is fresh, and behind it lace that thins out
                let edge = 1.0 - smooth(0.014, 0.034 + 0.085 * fresh, under);
                let web = 1.0 - ((rough - 0.5).abs() * 5.0).min(1.0);
                let behind = web * (0.4 + 0.8 * bits) * (1.0 - smooth(0.07, 0.20 + 0.20 * fresh, under)) * (0.55 + 0.45 * fresh);
                let foam = (edge * (0.72 + 0.4 * bits)).max(behind);
                // further out: swell that comes in, and glints on it
                let roll = plane(s * 3.0, d * 13.0 - under * 2.0, swell, seed ^ 6);
                let far = smooth(0.0, 0.5, under);
                let water = 0.12 + 0.29 * smooth(0.45, 0.85, roll) * (1.0 - 0.3 * far);
                let spark = smooth(0.80, 0.97, plane(s * 22.0, d * 46.0, glint, seed ^ 7)) * 0.35 * smooth(0.45, 0.7, roll);
                let sea = mix3(NEAR, DEEP, far);
                let white = smooth(0.18, 0.62, foam);
                Cell::new(foam.max(water + spark), mix3(sea, FOAM, white), 0.14 + 0.12 * white)
            } else {
                let (gx, gy) = (x as i32 + grain, y as i32 + down);
                let one = chance(gx, gy, seed ^ 8);
                // most grains are dots, a few are larger, and some of those catch the light now and then
                let size = 0.08 + 0.17 * one + 0.30 * smooth(0.95, 1.0, one);
                let turn = (t * 0.35 + chance(gx, gy, seed ^ 9) as f64 * 9.0).fract() as f32;
                let shine = if one > 0.985 { 0.35 * smooth(0.90, 0.97, turn) * (1.0 - smooth(0.97, 1.0, turn)) } else { 0.0 };
                let hill = 0.80 + 0.55 * plane(s * 2.2, d * 5.0, (Far::new(along * 2.2), still), seed ^ 10);
                let damp = smooth(0.0, 0.03, wet - d);
                let film = 0.10 * damp * (1.0 - smooth(0.0, 0.05, -under));
                Cell::new(size * hill * (1.0 - 0.3 * damp) + shine + film, mix3(SAND, WET, damp), 0.17)
            };
        }
    }
}
