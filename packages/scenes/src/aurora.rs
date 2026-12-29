//! Northern lights: curtains of green, blue, violet and pink over a dark valley with a lake that mirrors them, and stars.

use crate::noise::{chance, line, plane, Far};
use crate::{mix, mix3, smooth, Cell, Grid};

const HILLS: [f32; 3] = [0.22, 0.34, 0.48];
const LAKE: [f32; 3] = [0.16, 0.34, 0.46];
const STAR: [f32; 3] = [0.86, 0.91, 1.0];
/// Where the lake begins, and points on a curtain that are worked out per screen height.
const WATER: f32 = 0.885;
const POINTS: f32 = 160.0;
/// The height above a curtain's foot in steps, for the light that falls off with it.
const FALL: usize = 64;

struct Curtain {
    /// Its foot's height on the screen, how far that goes up and down, and how many folds a screen height has.
    foot: f32,
    folds: f32,
    each: f32,
    /// How high its light goes, how bright it is, how fast it goes sideways, and how much its rays lean.
    tall: f32,
    bright: f32,
    speed: f64,
    lean: f32,
    /// At the foot, in the middle, and at the top.
    colours: [[f32; 3]; 3],
}

const CURTAINS: [Curtain; 4] = [
    Curtain {
        foot: 0.70,
        folds: 0.21,
        each: 1.1,
        tall: 0.30,
        bright: 1.0,
        speed: 0.016,
        lean: 0.55,
        colours: [[0.62, 1.0, 0.62], [0.12, 0.90, 0.50], [0.06, 0.55, 0.52]],
    },
    Curtain {
        foot: 0.52,
        folds: 0.24,
        each: 0.8,
        tall: 0.26,
        bright: 0.72,
        speed: -0.011,
        lean: 0.35,
        colours: [[0.45, 0.95, 0.90], [0.16, 0.62, 0.86], [0.24, 0.26, 0.80]],
    },
    Curtain {
        foot: 0.60,
        folds: 0.24,
        each: 0.9,
        tall: 0.36,
        bright: 0.80,
        speed: 0.009,
        lean: -0.30,
        colours: [[0.98, 0.62, 0.86], [0.88, 0.24, 0.62], [0.44, 0.16, 0.74]],
    },
    Curtain {
        foot: 0.76,
        folds: 0.08,
        each: 0.7,
        tall: 0.07,
        bright: 0.42,
        speed: 0.021,
        lean: 0.0,
        colours: [[0.80, 0.90, 0.34], [0.46, 0.78, 0.30], [0.12, 0.60, 0.40]],
    },
];

pub fn fill(g: &Grid, seed: u32, t: f64, work: &mut Vec<f32>, cells: &mut [Cell]) {
    // each curtain along the sky: where its foot is and how bright the light there; a ray leans, so more than the screen is needed
    let margin = 0.7;
    let points = ((g.wide + 2.0 * margin) * POINTS) as usize + 2;
    work.clear();
    for (k, c) in CURTAINS.iter().enumerate() {
        let seed = seed ^ (100 + 10 * k as u32);
        let go = t * c.speed;
        let (big, mid, ray, thin) = (
            Far::new(go * c.each as f64 + t / 70.0),
            Far::new(go * 3.7 - t / 38.0),
            Far::new(go * 17.0 + t / 11.0),
            Far::new(go * 46.0 - t / 7.0),
        );
        let part = Far::new(go * 0.9 - t / 52.0);
        for i in 0..points {
            let u = i as f32 / POINTS;
            let fold = line(u * c.each, big, seed) - 0.5 + 0.28 * (line(u * 3.7, mid, seed ^ 1) - 0.5);
            let rays = 0.40 + 0.75 * line(u * 17.0, ray, seed ^ 2) * (0.55 + 0.45 * line(u * 46.0, thin, seed ^ 3) * 2.0);
            // a curtain is not everywhere: it comes and goes along the sky
            let there = smooth(0.24, 0.62, line(u * 0.9, part, seed ^ 4));
            work.extend([c.foot + c.folds * 2.0 * fold, c.bright * rays * there]);
        }
    }
    let falls: [f32; FALL + 1] =
        std::array::from_fn(|i| (-3.4 * i as f32 / FALL as f32).exp() * (1.0 - smooth(0.75, 1.0, i as f32 / FALL as f32)));

    // the light of the sky at a place, as colour that adds up
    let table = &work[..];
    let sky = |u: f32, v: f32| {
        let mut sum = [0.0f32; 3];
        for (k, c) in CURTAINS.iter().enumerate() {
            let at = ((u + margin + c.lean * (0.8 - v) * 0.5) * POINTS).clamp(0.0, (points - 2) as f32);
            let (i, part) = (at as usize, at.fract());
            let own = &table[(k * points + i) * 2..][..4];
            let (foot, bright) = (mix(own[0], own[2], part), mix(own[1], own[3], part));
            let up = foot - v;
            // under its foot a curtain ends within a finger's width
            let (light, high) = if up < 0.0 {
                let left = 1.0 + up / 0.045;
                if left <= 0.0 {
                    continue;
                }
                (left * left * left, 0.0)
            } else {
                let high = up / (c.tall * 2.4);
                if high >= 1.0 {
                    continue;
                }
                (falls[(high * FALL as f32) as usize] + 0.30 * (-up * 26.0).exp() - 0.30 * (-up * 90.0).exp(), high)
            };
            let colour = if high < 0.22 {
                mix3(c.colours[0], c.colours[1], high / 0.22)
            } else {
                mix3(c.colours[1], c.colours[2], (high - 0.22) / 0.78)
            };
            let light = light * bright;
            (0..3).for_each(|n| sum[n] += colour[n] * light);
        }
        sum
    };
    let cell_of = |sum: [f32; 3]| {
        // (curtains over each other would turn grey: most of what is in all three colours is left out)
        let grey = sum[0].min(sum[1]).min(sum[2]) * 0.62;
        let sum = sum.map(|c| c - grey);
        let most = sum[0].max(sum[1]).max(sum[2]);
        if most < 0.02 {
            return Cell::default();
        }
        // very bright light turns towards white, as on a photograph
        let over = (most - 1.0).max(0.0) * 0.35;
        Cell::new((most * 0.95).min(1.0).powf(0.72), sum.map(|c| (c / most + over).min(1.0)), 0.46)
    };

    // the valley goes by slowly, and the sky turns with it
    let pan = t / 420.0;
    let (ridge, rough) = (Far::new(pan * 1.7), Far::new(pan * 13.0));
    let (tree, star) = (Far::new(pan / g.du as f64).whole(), Far::new(pan * 0.4 / g.du as f64).whole());
    let ripple = (Far::new(pan * 5.0 + t * 0.03), Far::new(t * 0.35));
    let edge = |u: f32| {
        let hills = 0.15 * (line(u * 1.7, ridge, seed ^ 20) - 0.30).max(0.0) + 0.025 * line(u * 13.0, rough, seed ^ 21);
        WATER - 0.022 - hills
    };
    // (what the hills and the lake have of the sky's light)
    for x in 0..g.cols {
        let u = (x as f32 + 0.5) * g.du;
        let top = edge(u);
        for y in 0..g.rows {
            let v = (y as f32 + 0.5) * g.dv;
            let (wx, one) = (x as i32 + tree, chance(x as i32 + tree, y as i32, seed ^ 22));
            cells[y * g.cols + x] = if v >= WATER {
                // the lake: the sky upside down, broken into level lines
                let deep = (v - WATER) / (1.0 - WATER);
                let wave = plane(u * 5.0, v * 95.0, ripple, seed ^ 23);
                let above = sky(u + (wave - 0.5) * 0.05, WATER - (v - WATER) * 3.6 - 0.12);
                let broken = 0.25 + 0.75 * smooth(0.42, 0.75, wave);
                let own = 0.05 + 0.16 * smooth(0.62, 0.85, wave) * (1.0 - 0.6 * deep);
                cell_of(std::array::from_fn(|n| above[n] * 0.55 * broken * (1.0 - 0.5 * deep) + LAKE[n] * own))
            } else if v >= top {
                let rim = 1.0 - smooth(0.0, 0.02, v - top);
                let light = 0.10 + 0.20 * one * one + 0.16 * rim + 0.10 * chance(wx, y as i32 / 3, seed ^ 24);
                Cell::new(light * 0.9, HILLS, 0.12)
            } else {
                let mut sum = sky(u, v);
                let lit = sum[0].max(sum[1]).max(sum[2]);
                let (sx, sy) = (x as i32 + star, y as i32);
                if hash_star(sx, sy, seed) {
                    let size = chance(sx, sy, seed ^ 26);
                    let blink = 0.72 + 0.28 * ((t * (0.6 + size as f64)) + size as f64 * 40.0).sin() as f32;
                    let k = (0.10 + 0.55 * size * size * size) * blink * (1.0 - 1.6 * lit).max(0.0);
                    (0..3).for_each(|n| sum[n] += STAR[n] * k);
                }
                cell_of(sum)
            };
        }
    }
}

fn hash_star(x: i32, y: i32, seed: u32) -> bool {
    chance(x, y, seed ^ 25) > 0.988
}
