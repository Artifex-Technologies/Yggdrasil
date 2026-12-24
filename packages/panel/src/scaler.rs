//! A picture made to fill a screen: as large as it must be to leave no edge, and cut evenly on the two sides that are over. Where
//! it gets smaller each point of the screen is the average of what lies under it (nothing of a photo of 24 million points is
//! passed over, so thin lines stay and nothing shimmers); where it gets larger it goes through the bicubic filter resvg uses, a
//! third and a third of Mitchell and Netravali's; at its own size it is copied.
//!
//! Whole numbers only, first down the columns and then along each row, with the weights of both worked out beforehand. The two
//! loops that do the work are plain ones over rows of numbers that the compiler turns into the processor's own instructions for
//! many at once (SSE2 on every PC, NEON on a Raspberry Pi).

/// A decoded picture, row after row: red, green and blue for each point, and with `alpha` how solid the point is, its colours
/// already multiplied by that.
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub alpha: bool,
    pub data: Vec<u8>,
}

/// A weight of one.
const ONE: i64 = 1 << 14;
/// The points of a row that are worked on together, and their numbers: what the loops need for them stays in the processor's
/// nearest memory.
const BLOCK: usize = 64;
const NUMBERS: usize = BLOCK * 4;

/// Which points of the picture each point of the screen is made of, in one direction, and how much of each: a multiple of four
/// in a row from `first` on (what is over weighs nothing).
struct Parts {
    first: Vec<usize>,
    weights: Vec<[i16; 4]>,
    fours: usize,
}

impl Parts {
    /// For `d` points of the screen, `s` of the picture, the middle of the one on the middle of the other, and one of the screen
    /// as wide as `n / q` of the picture.
    fn new(s: usize, d: usize, n: usize, q: usize) -> Parts {
        let (s, d, n, q) = (s as i64, d as i64, n as i64, q as i64);
        // where point `x` of the screen begins, counted in the 2q-th parts of a point of the picture
        let start = |x: i64| s * q + (2 * x - d) * n;
        let parts = |x: i64| -> Vec<(i64, i64)> {
            let (from, to) = (start(x), start(x + 1));
            if n == q {
                return vec![(x + (s - d + 1) / 2, ONE)];
            }
            if n > q {
                let (mut under, mut given) = (0, 0);
                let one = |i: i64| {
                    under += to.min((i + 1) * 2 * q) - from.max(i * 2 * q);
                    let weight = (under * ONE + n) / (2 * n) - given;
                    given += weight;
                    (i, weight)
                };
                return (from / (2 * q)..=(to - 1) / (2 * q)).map(one).collect();
            }
            let mid = (from + to) / 2 - q;
            let (i, t) = (mid.div_euclid(2 * q), mid.rem_euclid(2 * q) as f64 / (2 * q) as f64);
            let near = |t: f64| (((-21.0 * t + 27.0) * t + 9.0) * t + 1.0) / 18.0;
            let far = |t: f64| (7.0 * t - 6.0) * t * t / 18.0;
            let w = [far(1.0 - t), near(1.0 - t), near(t), far(t)].map(|w| (w * ONE as f64).round() as i64);
            (i - 1..).zip(w).map(|(i, w)| (i.clamp(0, s - 1), w)).collect()
        };
        let all: Vec<Vec<(i64, i64)>> = (0..d).map(parts).collect();
        let first: Vec<usize> = all.iter().map(|p| p[0].0 as usize).collect();
        let longest = all.iter().map(|p| p[p.len() - 1].0 - p[0].0 + 1).max().unwrap_or(1);
        let fours = (longest as usize).div_ceil(4);
        let mut weights = vec![[0; 4]; d as usize * fours];
        for (p, w) in all.iter().zip(weights.chunks_exact_mut(fours)) {
            for (i, weight) in p {
                w.as_flattened_mut()[(i - p[0].0) as usize] += *weight as i16;
            }
        }
        Parts { first, weights, fours }
    }

    fn of(&self, x: usize) -> (usize, &[[i16; 4]]) {
        (self.first[x], &self.weights[x * self.fours..][..self.fours])
    }
}

/// Four rows of the picture, each times its weight, added to `sum`, which counts in 64ths of a step of colour. In 16 bits: a
/// weight's upper byte gives 64ths, its lower one 256ths of them, of which `round` and more make a whole one.
fn down(rows: [&[u8]; 4], weights: [i16; 4], round: u16, sum: &mut [i16]) {
    let [a, b, c, d] = rows;
    let [(ah, al), (bh, bl), (ch, cl), (dh, dl)] = weights.map(|w| ((w >> 8) as u16, w as u16 & 255));
    for ((((s, a), b), c), d) in sum.iter_mut().zip(a).zip(b).zip(c).zip(d) {
        let (a, b, c, d) = (*a as u16, *b as u16, *c as u16, *d as u16);
        // (the upper ones of the outer rows are below nothing, so these four wrap round and are right only as a whole)
        let high = a.wrapping_mul(ah).wrapping_add(b.wrapping_mul(bh)).wrapping_add(c.wrapping_mul(ch)).wrapping_add(d.wrapping_mul(dh));
        let low = ((a * al) >> 2) + ((b * bl) >> 2) + ((c * cl) >> 2) + ((d * dl) >> 2);
        *s = s.wrapping_add(high as i16).wrapping_add(((low + round) >> 6) as i16);
    }
}

/// Four rows of numbers, each number times its own weight, added to `sum`.
fn across(rows: &[[[i16; 4]; BLOCK]; 4], weights: &[[i16; NUMBERS]; 4], sum: &mut [i32; NUMBERS]) {
    let [a, b, c, d] = rows.each_ref().map(|r| r.as_flattened());
    let [e, f, g, h] = weights;
    for ((((((((s, a), b), c), d), e), f), g), h) in sum.iter_mut().zip(a).zip(b).zip(c).zip(d).zip(e).zip(f).zip(g).zip(h) {
        *s += *a as i32 * *e as i32 + *b as i32 * *f as i32 + *c as i32 * *g as i32 + *d as i32 * *h as i32;
    }
}

/// Fills `out` with the picture, `w` x `h` points of blue, green, red and alpha (what a screen's shared memory holds), row by row.
/// False when `stop` said so before it was done: it is asked at each row.
pub fn cover(pic: &Picture, out: &mut [u8], w: usize, h: usize, stop: impl Fn() -> bool) -> bool {
    if pic.alpha {
        fill::<4>(pic, out, w, h, stop)
    } else {
        fill::<3>(pic, out, w, h, stop)
    }
}

/// `N` numbers for each point of the picture.
fn fill<const N: usize>(pic: &Picture, out: &mut [u8], w: usize, h: usize, stop: impl Fn() -> bool) -> bool {
    // the side of the picture that just fits: the other one is cut
    let (n, q) = if w * pic.h >= h * pic.w { (pic.w, w) } else { (pic.h, h) };
    let (columns, rows) = (Parts::new(pic.w, w, n, q), Parts::new(pic.h, h, n, q));
    let from = columns.first[0];
    let to = (columns.first[w - 1] + 4 * columns.fours).min(pic.w);
    let row = |y: usize| &pic.data[y * pic.w * N..][from * N..to * N];
    // the weights along a row, again for each number, block by block; a solid picture's alpha is not worked out
    let numbers = |x: usize, w: i16| [w, w, w, if N == 4 { w } else { 0 }].into_iter().enumerate().map(move |(i, w)| (x * 4 + i, w));
    let mut wide = vec![[[0i16; NUMBERS]; 4]; w.div_ceil(BLOCK) * columns.fours];
    for x in 0..w {
        for (g, weights) in columns.of(x).1.iter().enumerate() {
            for (into, weight) in wide[x / BLOCK * columns.fours + g].iter_mut().zip(weights) {
                numbers(x % BLOCK, *weight).for_each(|(i, w)| into[i] = w);
            }
        }
    }
    let begin: [i32; NUMBERS] = std::array::from_fn(|i| (1 << 19) + if N == 3 && i % 4 == 3 { 255 << 20 } else { 0 });

    // one row of the screen, still with the picture's columns (and some more that weigh nothing, for the last points)
    let mut narrow = vec![0i16; (to - from + 4 * columns.fours + 1) * N];
    for (y, out) in out.chunks_exact_mut(w * 4).enumerate() {
        if stop() {
            return false;
        }
        let (first, weights) = rows.of(y);
        let sum = &mut narrow[..(to - from) * N];
        sum.fill(0);
        for (g, weights) in weights.iter().enumerate() {
            let four = std::array::from_fn(|i| row((first + 4 * g + i).min(pic.h - 1)));
            // (another place to round at for each four, or a hundred of them would all lose, or win, the same)
            down(four, *weights, (32 + 37 * g as u16) % 64, sum);
        }
        for ((out, first), wide) in out.chunks_mut(NUMBERS).zip(columns.first.chunks(BLOCK)).zip(wide.chunks_exact(columns.fours)) {
            let mut sum = begin;
            for (g, weights) in wide.iter().enumerate() {
                let mut four = [[[0i16; 4]; BLOCK]; 4];
                let [a, b, c, d] = &mut four;
                for ((((first, a), b), c), d) in first.iter().zip(a).zip(b).zip(c).zip(d) {
                    let at = (first - from + 4 * g) * N;
                    let p = &narrow[at..at + 3 * N + 4];
                    for (i, into) in [a, b, c, d].into_iter().enumerate() {
                        into.copy_from_slice(&p[i * N..i * N + 4]);
                    }
                }
                across(&four, weights, &mut sum);
            }
            for (o, s) in out.iter_mut().zip(&sum) {
                *o = (s >> 20).clamp(0, 255) as u8;
            }
        }
        for p in out.as_chunks_mut::<4>().0 {
            let [r, g, b, a] = *p;
            // (the filter can make a colour stronger than its alpha)
            *p = if N == 4 { [b.min(a), g.min(a), r.min(a), a] } else { [b, g, r, a] };
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same worked out the plain way, point by point and in both directions at once: each point of the screen is the
    /// average of what lies under it where the picture gets smaller, and today's bicubic filter (Mitchell and Netravali's, a
    /// third and a third) where it gets larger.
    fn slowly(pic: &Picture, w: usize, h: usize) -> Vec<f64> {
        let n = if pic.alpha { 4 } else { 3 };
        let k = (w as f64 / pic.w as f64).max(h as f64 / pic.h as f64);
        let spread = |s: usize, d: usize, x: usize| -> Vec<(usize, f64)> {
            let at = |x: f64| s as f64 / 2.0 + (x - d as f64 / 2.0) / k;
            let (from, to) = (at(x as f64), at(x as f64 + 1.0));
            let inside = |i: i64| i.clamp(0, s as i64 - 1) as usize;
            if k == 1.0 {
                return vec![((from + 0.5) as usize, 1.0)];
            }
            if k < 1.0 {
                let part = |i: i64| (to.min(i as f64 + 1.0) - from.max(i as f64)).max(0.0) * k;
                return (from.floor() as i64..=to.floor() as i64).map(|i| (inside(i), part(i))).collect();
            }
            let filter = |t: f64| match t.abs() {
                t if t < 1.0 => (7.0 * t * t * t - 12.0 * t * t + 16.0 / 3.0) / 6.0,
                t if t < 2.0 => (-7.0 / 3.0 * t * t * t + 12.0 * t * t - 20.0 * t + 32.0 / 3.0) / 6.0,
                _ => 0.0,
            };
            let mid = (from + to) / 2.0 - 0.5;
            (mid.floor() as i64 - 1..=mid.floor() as i64 + 2).map(|i| (inside(i), filter(mid - i as f64))).collect()
        };
        let mut out = vec![];
        for y in 0..h {
            let rows = spread(pic.h, h, y);
            for x in 0..w {
                let mut sum = [0.0; 4];
                for (i, u) in spread(pic.w, w, x) {
                    for (j, v) in &rows {
                        for c in 0..n {
                            sum[c] += pic.data[(j * pic.w + i) * n + c] as f64 * u * v;
                        }
                    }
                }
                let a = if pic.alpha { sum[3].clamp(0.0, 255.0) } else { 255.0 };
                out.extend([sum[2], sum[1], sum[0]].map(|v| v.clamp(0.0, a)).into_iter().chain([a]));
            }
        }
        out
    }

    fn scaled(pic: &Picture, w: usize, h: usize) -> Vec<u8> {
        let mut out = vec![1; w * h * 4];
        assert!(cover(pic, &mut out, w, h, || false));
        out
    }

    /// A made-up picture: colours that change slowly, hard edges and points of any colour, by turns.
    fn made_up(w: usize, h: usize, alpha: bool) -> Picture {
        let mut data = vec![];
        let mut seed = (w * 31 + h) as u32;
        for y in 0..h {
            for x in 0..w {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let any = seed.to_le_bytes();
                let p = match (x / 5 + y / 7) % 3 {
                    0 => [(x * 3) as u8, (y * 5) as u8, (x + y) as u8],
                    1 => [255 * (x as u8 & 1), 255 * (y as u8 & 1), 255],
                    _ => [any[1], any[2], any[3]],
                };
                let a = [255, 0, any[2], 128][(x / 3 + y / 2) % 4];
                data.extend(p.map(|c| if alpha { (c as u32 * a as u32 / 255) as u8 } else { c }));
                data.extend(alpha.then_some(a));
            }
        }
        Picture { w, h, alpha, data }
    }

    /// Upright, wide, tiny, one point, odd sizes; on the screens below: twice, three times, half and a third as large, and much
    /// between.
    const PICTURES: [(usize, usize); 10] = [(40, 30), (31, 57), (90, 11), (7, 64), (3, 2), (2, 3), (1, 5), (1, 1), (64, 36), (129, 73)];
    const SCREENS: [(usize, usize); 10] =
        [(80, 60), (20, 15), (64, 36), (120, 90), (43, 24), (7, 7), (160, 9), (193, 77), (1, 1), (65, 37)];

    /// The biggest difference.
    fn apart(a: impl IntoIterator<Item = f64>, b: impl IntoIterator<Item = f64>) -> f64 {
        a.into_iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)
    }

    fn numbers(out: &[u8]) -> impl Iterator<Item = f64> + '_ {
        out.iter().map(|v| *v as f64)
    }

    #[test]
    fn every_size_comes_out_as_worked_out_slowly() {
        for ((pw, ph), (w, h)) in PICTURES.iter().flat_map(|p| SCREENS.map(|s| (*p, s))) {
            for alpha in [false, true] {
                let pic = made_up(pw, ph, alpha);
                let most = apart(numbers(&scaled(&pic, w, h)), slowly(&pic, w, h));
                // a step of colour is the smallest there is: rounding to whole ones is half a step off at the worst
                assert!(most < 0.54, "{pw}x{ph} on {w}x{h}, alpha {alpha}: up to {most:.2} steps away");
            }
        }
    }

    #[test]
    fn one_colour_stays_that_colour() {
        // also where hundreds of rows go into one: their roundings do not add up
        for colour in [0, 1, 50, 85, 130, 201, 254, 255] {
            for (size, screen) in [(700, 1), (90, 60), (60, 90)] {
                let pic = Picture { w: size, h: size, alpha: true, data: vec![colour; size * size * 4] };
                assert_eq!(scaled(&pic, screen, screen), vec![colour; screen * screen * 4], "{size} points on {screen}");
            }
        }
    }

    #[test]
    fn at_its_own_size_a_picture_is_copied_and_cut_from_the_middle() {
        let pic = made_up(64, 36, true);
        let points = pic.data.as_chunks::<4>().0;
        for (w, h, left, top) in [(64, 36, 0, 0), (40, 36, 12, 0), (64, 10, 0, 13)] {
            let out = scaled(&pic, w, h);
            for (i, [b, g, r, a]) in out.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!([*r, *g, *b, *a], points[(i / w + top) * 64 + i % w + left], "{w}x{h}: point {i}");
            }
        }
    }

    #[test]
    fn nothing_moves_to_a_side() {
        // the picture turned round comes out as the screen turned round
        let turned = |points: &[u8], n: usize| -> Vec<u8> { points.chunks(n).rev().flatten().copied().collect() };
        for ((pw, ph), (w, h)) in PICTURES.iter().flat_map(|p| SCREENS.map(|s| (*p, s))) {
            // (at its own size it is copied, and one row too many has to go on one side)
            if (w * ph).max(h * pw) == pw * ph {
                continue;
            }
            let pic = made_up(pw, ph, false);
            let round = Picture { data: turned(&pic.data, 3), ..pic };
            let (one, other) = (scaled(&pic, w, h), turned(&scaled(&round, w, h), 4));
            assert!(apart(numbers(&one), numbers(&other)) <= 1.0, "{pw}x{ph} on {w}x{h}");
        }
    }

    #[test]
    fn a_small_picture_made_larger_has_no_seam() {
        // from dark to light in even steps of twelve: four times as large it goes in steps of three, all the way
        let data = (0..20 * 20).flat_map(|i| [(i % 20) as u8 * 12, (i / 20) as u8 * 12, 77]).collect();
        let out = scaled(&Picture { w: 20, h: 20, alpha: false, data }, 80, 80);
        for (i, [b, g, r, a]) in out.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!((*b, *a), (77, 255));
            // (the picture's outer points have no neighbour to change into)
            for (v, at) in [(r, i % 80), (g, i / 80)].into_iter().filter(|(_, at)| (8..72).contains(at)) {
                assert!((*v as f64 - (at as f64 * 3.0 - 4.5)).abs() < 0.6, "{v} at {at}");
            }
        }
    }

    #[test]
    fn it_is_cut_and_placed_as_resvg_draws_it() {
        // (the kinds of picture that are still drawn by resvg must not sit elsewhere than the same picture as a PNG)
        let dir = std::env::temp_dir().join(format!("panel-scaler-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (pw, ph, w, h) in [(60, 40, 120, 80), (60, 40, 200, 90), (40, 60, 130, 90), (61, 41, 100, 77)] {
            let mut pic = made_up(pw, ph, false);
            pic.data = pic.data.iter().enumerate().map(|(i, v)| if i / 3 % pw % 9 < 4 { 20 } else { *v }).collect();
            let mut png = resvg::tiny_skia::Pixmap::new(pw as u32, ph as u32).unwrap();
            for (to, from) in png.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(pic.data.as_chunks::<3>().0) {
                *to = [from[0], from[1], from[2], 255];
            }
            let file = dir.join("p.png");
            png.save_png(&file).unwrap();
            let drawn = crate::fylgja::load_cover(file.to_str().unwrap(), w as u32, h as u32).unwrap();
            let drawn = drawn.data().as_chunks::<4>().0.iter().flat_map(|[r, g, b, a]| [*b, *g, *r, *a]);
            let most = apart(numbers(&scaled(&pic, w, h)), drawn.map(|v| v as f64));
            assert!(most <= 2.0, "{pw}x{ph} on {w}x{h}: up to {most} steps away");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn it_stops_at_the_next_row() {
        let (pic, asked) = (made_up(40, 30, false), std::cell::Cell::new(0));
        let mut out = vec![1; 80 * 60 * 4];
        let stop = || asked.replace(asked.get() + 1) == 7;
        assert!(!cover(&pic, &mut out, 80, 60, stop));
        assert_eq!(out[7 * 80 * 4..], vec![1; 53 * 80 * 4]);
        assert_ne!(out[6 * 80 * 4..7 * 80 * 4], vec![1; 80 * 4]);
    }
}
