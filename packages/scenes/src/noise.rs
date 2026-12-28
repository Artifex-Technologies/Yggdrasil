//! Chance that is the same each time it is asked: hashes of whole numbers, and smooth noise between them. Places may be far out (a scene
//! that has run for days): the whole part is kept apart from the rest, so nothing gets coarse.

pub fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    h = (h ^ h >> 15).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ h >> 12).wrapping_mul(0x297A_2D39);
    h ^ h >> 15
}

/// 0 up to 1.
pub fn chance(x: i32, y: i32, seed: u32) -> f32 {
    (hash(x, y, seed) >> 8) as f32 / 16_777_216.0
}

/// A long way as its whole part and the rest.
#[derive(Clone, Copy)]
pub struct Far {
    whole: i32,
    rest: f32,
}

impl Far {
    pub fn new(x: f64) -> Far {
        let whole = x.floor();
        Far { whole: whole as i64 as i32, rest: (x - whole) as f32 }
    }

    pub fn whole(self) -> i32 {
        self.whole
    }

    /// This way and `x` more: the cell of the noise it is in, and how far in.
    fn at(self, x: f32) -> (i32, f32) {
        let x = x + self.rest;
        let cell = x.floor();
        (self.whole.wrapping_add(cell as i32), x - cell)
    }
}

fn ease(k: f32) -> f32 {
    k * k * (3.0 - 2.0 * k)
}

/// Smooth noise along a line, 0 to 1.
pub fn line(x: f32, from: Far, seed: u32) -> f32 {
    let (i, k) = from.at(x);
    let (a, b) = (chance(i, 0, seed), chance(i.wrapping_add(1), 0, seed));
    a + (b - a) * ease(k)
}

/// Smooth noise on a plane, 0 to 1.
pub fn plane(x: f32, y: f32, (fx, fy): (Far, Far), seed: u32) -> f32 {
    let ((i, kx), (j, ky)) = (fx.at(x), fy.at(y));
    let (kx, ky, i1, j1) = (ease(kx), ease(ky), i.wrapping_add(1), j.wrapping_add(1));
    let top = chance(i, j, seed) * (1.0 - kx) + chance(i1, j, seed) * kx;
    let low = chance(i, j1, seed) * (1.0 - kx) + chance(i1, j1, seed) * kx;
    top + (low - top) * ky
}
