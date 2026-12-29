//! Moving scenes made only of characters: Shore, Moon in the rain and Northern lights. Each is computed for the moment it is asked for,
//! from nothing but the time and a seed: there is no video, no loop and so no seam, and a frame that is left out costs nothing.
//!
//! A scene fills a grid of cells (`Scene::fill`); each cell is a character of `RAMP`, its colour, and how much of that colour lies on the
//! ground behind it. Whoever shows it draws the cells that changed (packages/lock/src/scenes.rs).
#![forbid(unsafe_code)]

mod aurora;
mod moon;
mod noise;
mod shore;

/// The characters, from nothing to the fullest.
pub const RAMP: &[u8] = b" .,:;~+=ox*O%8#@";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Shore,
    Moon,
    Aurora,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Shore, Kind::Moon, Kind::Aurora];

    /// Its word in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Kind::Shore => "shore",
            Kind::Moon => "moon",
            Kind::Aurora => "aurora",
        }
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == id)
    }

    /// The one chosen for the screensaver in the text of idle.conf (`scene = shore`); None: the falling characters.
    pub fn chosen(idle_conf: &str) -> Option<Kind> {
        let lines = idle_conf.lines().rev().filter_map(|l| l.split('#').next()?.split_once('='));
        lines.into_iter().find(|(k, _)| k.trim() == "scene").and_then(|(_, v)| Kind::from_id(v.trim()))
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Shore => "Shore",
            Kind::Moon => "Moon in the rain",
            Kind::Aurora => "Northern lights",
        }
    }
}

/// One place of the grid. Two that are equal look the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// Which character of `RAMP`.
    pub glyph: u8,
    /// Its colour: red, green, blue.
    pub ink: [u8; 3],
    /// The ground behind it, a faint light of the same colour.
    pub ground: [u8; 3],
}

impl Cell {
    /// `light` 0 to 1 chooses the character, and `rgb` (0 to 1 each) its colour; `glow` is the part of it that lies behind.
    /// Colours go in small steps: a cell whose light hardly moves stays as it is, and need not be drawn again.
    fn new(light: f32, rgb: [f32; 3], glow: f32) -> Cell {
        let light = light.clamp(0.0, 1.0);
        let glyph = (light * (RAMP.len() - 1) as f32 + 0.5) as u8;
        // (as light adds up on a screen: the colour fades with the character, but not to black before it is gone)
        let k = if glyph == 0 { 0.0 } else { 0.42 + 0.58 * light };
        let step = |v: f32, by: f32| ((v.clamp(0.0, 1.0) * 255.0 / by).round() * by).min(255.0) as u8;
        Cell { glyph, ink: rgb.map(|c| step(c * k, 12.0)), ground: rgb.map(|c| step(c * light * glow, 6.0)) }
    }
}

/// A place on the screen's plane: `u` to the right and `v` down, the screen's height being 1 (so a round thing is round).
#[derive(Clone, Copy)]
struct Grid {
    cols: usize,
    rows: usize,
    /// The width of a cell, its height, and the width of the screen, in screen heights.
    du: f32,
    dv: f32,
    wide: f32,
}

/// A scene for one screen.
pub struct Scene {
    kind: Kind,
    grid: Grid,
    seed: u32,
    /// Room for what a frame is worked out in, kept from one to the next.
    work: Vec<f32>,
}

impl Scene {
    /// For a grid of `cols` by `rows` cells, each `cell` (width, height) large in any unit. The same seed gives the same scene.
    pub fn new(kind: Kind, (cols, rows): (usize, usize), cell: (f32, f32), seed: u64) -> Scene {
        let dv = 1.0 / rows.max(1) as f32;
        let du = dv * cell.0 / cell.1;
        let grid = Grid { cols, rows, du, dv, wide: du * cols as f32 };
        Scene { kind, grid, seed: (seed ^ seed >> 32) as u32, work: vec![] }
    }

    /// The scene `t` seconds after its beginning, row by row into `cells` (`cols` times `rows` of them).
    pub fn fill(&mut self, t: f64, cells: &mut [Cell]) {
        if self.grid.cols == 0 || cells.len() < self.grid.cols * self.grid.rows {
            return;
        }
        match self.kind {
            Kind::Shore => shore::fill(&self.grid, self.seed, t, &mut self.work, cells),
            Kind::Moon => moon::fill(&self.grid, self.seed, t, &mut self.work, cells),
            Kind::Aurora => aurora::fill(&self.grid, self.seed, t, &mut self.work, cells),
        }
    }
}

/// A small still picture of a scene, or of the falling characters in the colour `accent` (None): `w` by `h` points of red, green and
/// blue. At this size a character is a point as bright as it would look from afar.
pub fn small(kind: Option<Kind>, (w, h): (usize, usize), accent: [u8; 3]) -> Vec<[u8; 3]> {
    let Some(kind) = kind else { return falling((w, h), accent) };
    let mut cells = vec![Cell::default(); w * h];
    Scene::new(kind, (w, h), (1.0, 1.0), 7).fill(200.0, &mut cells);
    let full = (RAMP.len() - 1) as f32;
    let point = |c: &Cell| std::array::from_fn(|n| mix(c.ground[n] as f32, c.ink[n] as f32, 0.25 + 0.5 * c.glyph as f32 / full) as u8);
    cells.iter().map(point).collect()
}

fn falling((w, h): (usize, usize), accent: [u8; 3]) -> Vec<[u8; 3]> {
    let mut points = vec![[5, 3, 10]; w * h];
    for x in (0..w).step_by(3) {
        let (head, long) = (noise::chance(x as i32, 0, 5) * h as f32 * 1.4, h as f32 * (0.3 + 0.5 * noise::chance(x as i32, 1, 5)));
        for y in (0..h).step_by(2) {
            let k = 1.0 - (head - y as f32) / long;
            if (0.0..=1.0).contains(&k) {
                let white = if k > 0.94 { 0.8 } else { 0.0 };
                let light = 0.15 + 0.85 * k * k;
                points[y * w + x] = accent.map(|c| (mix(c as f32, 255.0, white) * light) as u8);
            }
        }
    }
    points
}

/// 0 below `a`, 1 above `b`, smooth between.
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let k = ((x - a) / (b - a)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

fn mix3(a: [f32; 3], b: [f32; 3], k: f32) -> [f32; 3] {
    [mix(a[0], b[0], k), mix(a[1], b[1], k), mix(a[2], b[2], k)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: (f32, f32) = (6.0, 10.0);
    /// 16:9, 21:9 and upright.
    const SCREENS: [(usize, usize); 3] = [(240, 81), (320, 80), (90, 120)];

    fn at(kind: Kind, grid: (usize, usize), t: f64) -> Vec<Cell> {
        let mut cells = vec![Cell::default(); grid.0 * grid.1];
        Scene::new(kind, grid, CELL, 7).fill(t, &mut cells);
        cells
    }

    fn light(c: &Cell) -> f32 {
        c.ink.iter().map(|&v| v as f32).sum::<f32>() * c.glyph as f32 / (765 * (RAMP.len() - 1)) as f32
    }

    /// Every scene fills every shape of screen: something is lit in each part of it, and it is neither empty nor all white.
    #[test]
    fn a_scene_fills_every_screen() {
        for kind in Kind::ALL {
            for (cols, rows) in SCREENS {
                for t in [0.0, 33.3, 4000.0] {
                    let cells = at(kind, (cols, rows), t);
                    let lit = cells.iter().filter(|c| c.glyph > 0).count() as f32 / cells.len() as f32;
                    assert!(lit > 0.35, "{kind:?} {cols}x{rows} at {t}: {lit}");
                    let mean = cells.iter().map(light).sum::<f32>() / cells.len() as f32;
                    assert!((0.01..0.5).contains(&mean), "{kind:?} {cols}x{rows} at {t}: {mean}");
                    for part in 0..3 {
                        let own = |n: usize| (n % cols) * 3 / cols == part;
                        assert!(cells.iter().enumerate().any(|(n, c)| own(n) && c.glyph > 2), "{kind:?} {cols}x{rows} at {t}, part {part}");
                    }
                }
            }
        }
    }

    /// Whatever the seed, the sky has lights at once.
    #[test]
    fn no_seed_leaves_the_sky_dark() {
        for seed in 0..200 {
            let mut cells = vec![Cell::default(); 160 * 54];
            Scene::new(Kind::Aurora, (160, 54), CELL, seed).fill(4.0, &mut cells);
            let coloured = |c: &&Cell| c.ink.iter().max() > c.ink.iter().min().map(|m| m + 40).as_ref();
            let part = cells.iter().filter(coloured).count() as f32 / cells.len() as f32;
            assert!(part > 0.15, "seed {seed}: {part}");
        }
    }

    /// The same moment is the same picture, whatever was asked for before; another seed is another scene.
    #[test]
    fn a_moment_is_the_same_each_time() {
        for kind in Kind::ALL {
            let grid = SCREENS[0];
            let mut scene = Scene::new(kind, grid, CELL, 7);
            let mut cells = vec![Cell::default(); grid.0 * grid.1];
            [90.0, 3.0, 50.0].iter().for_each(|&t| scene.fill(t, &mut cells));
            assert!(cells == at(kind, grid, 50.0), "{kind:?}");
            Scene::new(kind, grid, CELL, 8).fill(50.0, &mut cells);
            assert!(cells != at(kind, grid, 50.0), "{kind:?}, another seed");
        }
    }

    /// No seam: between two pictures a thirtieth of a second apart little changes, at every moment of the first minutes and after days.
    #[test]
    fn it_runs_on_without_a_jump() {
        for kind in Kind::ALL {
            let grid = (160, 54);
            for from in [0.0, 600.0, 86_400.0 * 9.0] {
                let mut before = at(kind, grid, from);
                for n in 1..400 {
                    let now = at(kind, grid, from + n as f64 * 0.37);
                    let near = at(kind, grid, from + n as f64 * 0.37 + 1.0 / 30.0);
                    let jump = now.iter().zip(&near).map(|(a, b)| (light(a) - light(b)).abs()).sum::<f32>() / now.len() as f32;
                    assert!(jump < 0.03, "{kind:?} at {from} + {}: {jump}", n as f64 * 0.37);
                    assert!(now != before, "{kind:?} at {from}: it stands still");
                    before = now;
                }
            }
        }
    }

    /// Nothing marks the screen: no place is bright for more than a few minutes on end.
    #[test]
    fn nothing_bright_stays_where_it_is() {
        for kind in Kind::ALL {
            for grid in [(160, 54), (54, 72)] {
                let mut since = vec![0u32; grid.0 * grid.1];
                let mut longest = 0;
                // (an hour, looked at every ten seconds)
                for n in 0..360 {
                    for (s, c) in since.iter_mut().zip(at(kind, grid, n as f64 * 10.0)) {
                        *s = if light(&c) > 0.45 { *s + 1 } else { 0 };
                        longest = longest.max(*s);
                    }
                }
                assert!(longest <= 42, "{kind:?} {grid:?}: {} s", longest * 10);
            }
        }
    }

    #[test]
    fn odd_sizes_do_no_harm() {
        for kind in Kind::ALL {
            for grid in [(0, 0), (1, 1), (0, 5), (5, 0), (1, 200), (900, 1), (3, 2)] {
                at(kind, grid, 12.0);
            }
            Scene::new(kind, (20, 20), CELL, 1).fill(1.0, &mut [Cell::default(); 10]);
            for t in [-5.0, 1e9, 1e15] {
                at(kind, (30, 20), t);
            }
        }
        assert_eq!(small(None, (40, 20), [200, 100, 250]).len(), 800);
        assert_eq!(small(Some(Kind::Moon), (40, 20), [0; 3]).len(), 800);
    }

    #[test]
    fn the_choice_is_read_from_the_settings_file() {
        assert_eq!(Kind::chosen("mode = act\nscene = moon # the rain\n"), Some(Kind::Moon));
        assert_eq!(Kind::chosen("scene = characters\n"), None);
        assert_eq!(Kind::chosen("screensaver = 60\n"), None);
        assert_eq!(Kind::chosen("scene = nothing we have\n"), None);
        Kind::ALL.iter().for_each(|k| assert_eq!(Kind::chosen(&format!("scene = {}", k.id())), Some(*k)));
    }
}
