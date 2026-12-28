//! `view KIND WIDTH HEIGHT SECONDS...`: how long a picture takes on a screen of this size and how much of it changes; to standard output each
//! cell as seven bytes (character, colour, ground).
use std::io::Write;
use yggdrasil_scenes::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (w, h): (usize, usize) = (a[2].parse().unwrap(), a[3].parse().unwrap());
    let ch = (h as f32 / 128.0).round().max(9.0);
    let cw = (ch * 0.62).round();
    let (c, r) = ((w as f32 / cw).ceil() as usize, (h as f32 / ch).ceil() as usize);
    let mut s = Scene::new(Kind::from_id(&a[1]).unwrap(), (c, r), (cw, ch), 7);
    let mut cells = vec![Cell::default(); c * r];
    let mut out = std::io::stdout().lock();
    for t in &a[4..] {
        let t: f64 = t.parse().unwrap();
        let t0 = std::time::Instant::now();
        (0..20).for_each(|i| s.fill(t + i as f64 / 30.0, &mut cells));
        let took = t0.elapsed().as_secs_f32() * 50.0;
        let old = cells.clone();
        s.fill(t + 20.0 / 30.0, &mut cells);
        let changed = old.iter().zip(&cells).filter(|(a, b)| a != b).count();
        eprintln!("{} {c}x{r} t {t}: {took:.2} ms, {:.0} % changed", a[1], changed as f32 * 100.0 / cells.len() as f32);
        for cell in &cells {
            out.write_all(&[cell.glyph]).unwrap();
            out.write_all(&cell.ink).unwrap();
            out.write_all(&cell.ground).unwrap();
        }
    }
}
