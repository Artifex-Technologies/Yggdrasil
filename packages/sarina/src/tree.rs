//! The tree that Sarina's notes make. Nothing in it is drawn for its own sake: each main folder is a bough, the notes stand on its
//! twigs, and every note has a fibre of its own that runs from it along the bough and down the trunk into a root. So the trunk is as
//! thick as there are notes, and the tree grows with them. A note's place comes from its path and its age among those of its folder (the
//! newest stand outermost, where a tree grows), so the tree looks the same every time, and a new note moves the others very little. Only
//! places are worked out here, in a space where the trunk begins at (0, -1, 0) and y goes up; `map.rs` draws them.

use std::collections::BTreeMap;

use crate::proto::Note;

pub type P = [f32; 3];

pub struct Star {
    pub at: P,
    /// the notes it is linked with, each once, by their place in `Tree::stars`; both directions
    pub with: Vec<u32>,
    /// the main folder it is in (`Tree::topics`); None at the top
    pub topic: Option<u16>,
    /// the note of its folder that it grows on; None: the bough itself, or the trunk
    pub on: Option<u32>,
    /// its folder (`Tree::boughs`)
    bough: Option<u32>,
    /// a number of its own (from its path)
    own: u64,
}

/// A point of a fibre: where it is, which way it looks from the middle of the bundle, and how far up it is: -1 to 0 in a root, to 1 on
/// the trunk, to 2 on the bough, to 3 among the notes.
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub at: P,
    pub out: P,
    pub up: f32,
}

/// The way of a folder's fibres from its notes to the trunk: points in its middle and how thick the bundle is there.
struct Bough {
    way: Vec<(P, f32)>,
}

pub struct Topic {
    /// the folder's name
    pub name: String,
    /// notes in it, also in the folders in it
    pub notes: usize,
    /// where its name is drawn: above its crown
    pub top: P,
}

#[derive(Default)]
pub struct Tree {
    /// in the notes' order
    pub stars: Vec<Star>,
    /// each pair of linked notes once
    pub threads: Vec<[u32; 2]>,
    boughs: Vec<Bough>,
    /// by name
    pub topics: Vec<Topic>,
    /// how far it goes to the sides, and its highest place
    pub side: f32,
    pub top: f32,
}

/// The golden angle: what is turned by it again and again never stands in rows.
const GOLDEN: f32 = 2.399_963;
/// Where the trunk ends and the boughs begin.
pub const FORK: P = [0.0, -0.4, 0.0];
/// A twig looks for its beginning among this many of those before it, so that a folder of many thousand notes takes no longer.
const LOOKED_AT: usize = 1500;

pub fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn times(a: P, k: f32) -> P {
    [a[0] * k, a[1] * k, a[2] * k]
}
pub fn less(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn long(a: P) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
/// The direction of A; straight up when it has none.
pub fn way(a: P) -> P {
    let l = long(a);
    if l > 1e-6 {
        times(a, 1.0 / l)
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn mix(a: P, b: P, t: f32) -> P {
    add(times(a, 1.0 - t), times(b, t))
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
/// From 0 to 1 between FROM and TO, soft at both ends.
pub fn soft(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The middle of the trunk at the height T: 0 at the ground, 1 at the fork.
fn trunk_at(t: f32) -> P {
    let bend = 1.0 - t;
    [0.06 * (t * 4.2).sin() * bend, -1.0 + t * (FORK[1] + 1.0), 0.05 * (t * 3.4 + 1.0).sin() * bend * t]
}

/// A number for a text that is the same on every computer (FNV-1a, stirred).
fn number(text: &str) -> u64 {
    let mut h = text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    h = (h ^ (h >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^ (h >> 33)
}

/// A folder's crown: a ball around its bough's end.
struct Crown {
    parent: Option<usize>,
    topic: u16,
    /// its own notes, by their place in the list
    own: Vec<usize>,
    /// its notes and those of the folders in it
    all: usize,
    at: P,
    r: f32,
}

/// The tree of NOTES, in their order.
pub fn grow(notes: &BTreeMap<String, Note>) -> Tree {
    let list: Vec<&Note> = notes.values().collect();
    let mut tree = Tree { side: 0.4, top: 0.2, ..Tree::default() };
    tree.stars.extend(list.iter().map(|n| Star { at: FORK, with: Vec::new(), topic: None, on: None, bough: None, own: number(&n.path) }));
    thread(&list, &mut tree);
    let (mut crowns, bare) = crowns(&list, &mut tree.topics);
    spread(&mut crowns, list.len());
    trunk(&list, bare, &mut tree);
    for c in 0..crowns.len() {
        let way = bough(&crowns, c, &tree.boughs);
        tree.boughs.push(way);
        twigs(&list, &crowns[c], c as u32, &mut tree);
    }
    for c in &crowns {
        let t = &mut tree.topics[c.topic as usize];
        if c.parent.is_none() || c.at[1] + c.r > t.top[1] {
            t.top = add(c.at, [0.0, c.r, 0.0]);
        }
        tree.side = tree.side.max((c.at[0].powi(2) + c.at[2].powi(2)).sqrt() + c.r);
        tree.top = tree.top.max(c.at[1] + c.r);
    }
    tree
}

fn thread(list: &[&Note], tree: &mut Tree) {
    let place: std::collections::HashMap<&str, u32> = list.iter().enumerate().map(|(i, n)| (n.path.as_str(), i as u32)).collect();
    for (i, n) in list.iter().enumerate() {
        let i = i as u32;
        for to in n.links.iter().filter_map(|l| place.get(l.as_str()).copied()).filter(|to| *to != i) {
            tree.threads.push([i.min(to), i.max(to)]);
        }
    }
    tree.threads.sort_unstable();
    tree.threads.dedup();
    for [a, b] in &tree.threads {
        tree.stars[*a as usize].with.push(*b);
        tree.stars[*b as usize].with.push(*a);
    }
}

/// The crowns of all folders that have notes, or folders with notes, in the folders' order; and the notes at the top.
fn crowns(list: &[&Note], topics: &mut Vec<Topic>) -> (Vec<Crown>, Vec<usize>) {
    let mut own: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut bare = Vec::new();
    for (i, n) in list.iter().enumerate() {
        if n.folder.is_empty() {
            bare.push(i);
            continue;
        }
        for (at, _) in n.folder.match_indices('/') {
            own.entry(&n.folder[..at]).or_default();
        }
        own.entry(&n.folder).or_default().push(i);
    }
    // the oldest first
    let age = |i: &usize| (list[*i].modified, &list[*i].path);
    own.values_mut().chain([&mut bare]).for_each(|v| v.sort_by(|a, b| age(a).cmp(&age(b))));
    // (a folder's parent comes before it: "a" < "a/b")
    let mut place: BTreeMap<&str, usize> = BTreeMap::new();
    let mut crowns: Vec<Crown> = Vec::new();
    for (folder, own) in own {
        let parent = folder.rsplit_once('/').map(|(up, _)| place[up]);
        let topic = parent.map_or(topics.len() as u16, |p| crowns[p].topic);
        if parent.is_none() {
            topics.push(Topic { name: folder.to_owned(), notes: 0, top: FORK });
        }
        place.insert(folder, crowns.len());
        crowns.push(Crown { parent, topic, all: own.len(), own, at: FORK, r: 0.0 });
    }
    for c in (0..crowns.len()).rev() {
        match crowns[c].parent {
            Some(p) => crowns[p].all += crowns[c].all,
            None => topics[crowns[c].topic as usize].notes = crowns[c].all,
        }
    }
    // each note takes the same room, and all crowns together a share of the whole one
    let room = (0.16 / list.len().max(1) as f32).cbrt().min(0.12);
    for c in &mut crowns {
        c.r = (room * (c.own.len() as f32).cbrt()).clamp(0.05, 0.42);
    }
    (crowns, bare)
}

/// Gives each crown its place: the main ones around the trunk, the lower ones further out, the others beyond their parents; then they
/// push each other away until none stands in another.
fn spread(crowns: &mut [Crown], notes: usize) {
    let mains = crowns.iter().filter(|c| c.parent.is_none()).count().max(1) as f32;
    let (mut main, mut child) = (0.0f32, 0.0f32);
    // (a young tree is slim)
    let grown = (notes as f32 / 250.0).cbrt().clamp(0.45, 1.1);
    for c in 0..crowns.len() {
        let r = crowns[c].r;
        crowns[c].at = match crowns[c].parent {
            None => {
                // (a dome: wider than it is high)
                let (turn, rise) = (main * GOLDEN, 0.24 + 1.15 * (main + 0.5) / mains);
                main += 1.0;
                let wide = rise.cos() * (0.7 * grown + 0.6 * r);
                add(FORK, [wide * turn.cos(), 0.08 + rise.sin() * (0.66 * grown + 0.6 * r), wide * turn.sin()])
            }
            Some(p) => {
                child += 1.0;
                let (turn, up) = (child * GOLDEN, &crowns[p]);
                let out = way(add(way(less(up.at, FORK)), times([turn.cos(), 0.35, turn.sin()], 0.8)));
                add(up.at, times(out, up.r + r + 0.06))
            }
        };
    }
    let rounds = if crowns.len() > 300 { 12 } else { 60 };
    for _ in 0..rounds {
        for a in 0..crowns.len() {
            for b in a + 1..crowns.len() {
                let gap = less(crowns[b].at, crowns[a].at);
                let too_near = crowns[a].r + crowns[b].r + 0.03 - long(gap);
                if too_near > 0.0 {
                    let push = times(way(gap), too_near / 2.0);
                    crowns[a].at = less(crowns[a].at, push);
                    crowns[b].at = add(crowns[b].at, push);
                }
            }
        }
        // (none hangs to the ground)
        for c in crowns.iter_mut() {
            c.at[1] = c.at[1].max(c.r - 0.5);
        }
    }
}

/// The trunk's radius at the height T with so many NOTES: each takes the same room in it.
fn girth(t: f32, notes: usize) -> f32 {
    let thick = 0.0095 * (notes as f32).sqrt().clamp(1.5, 14.0);
    thick * (0.85 + 1.0 * (1.0 - t).max(0.0).powi(4) + 0.55 * t.max(0.0).powi(4))
}

/// Places the notes at the top (BARE) around the trunk.
fn trunk(list: &[&Note], bare: Vec<usize>, tree: &mut Tree) {
    let n = bare.len() as f32;
    for (i, note) in bare.into_iter().enumerate() {
        let t = 0.35 + 0.6 * (i as f32 + 0.5) / n;
        let turn = i as f32 * GOLDEN + (number(&list[note].path) % 100) as f32 / 100.0;
        let far = girth(t, list.len()) + 0.09;
        tree.stars[note].at = add(trunk_at(t), [far * turn.cos(), 0.05, far * turn.sin()]);
    }
}

/// The way from the crown C to the trunk, over the crowns it grows out of (BEFORE has theirs): bent upwards, gnarled a little, and
/// thicker the more notes hang on it.
fn bough(crowns: &[Crown], c: usize, before: &[Bough]) -> Bough {
    const PIECES: usize = 12;
    let crown = &crowns[c];
    let to = crown.parent.map_or(FORK, |p| crowns[p].at);
    let thick = 0.0088 * (crown.all as f32).sqrt().clamp(1.0, 9.0);
    let low = add(times(add(to, crown.at), 0.5), [0.0, -0.22 * long(less(crown.at, to)) * crown.at[0].hypot(crown.at[2]).min(1.0), 0.0]);
    let own = c as f32 * 1.7;
    let gnarl = |t: f32| times([(t * 11.0 + own).sin(), (t * 14.0 + 2.0 * own).sin(), (t * 9.0 + 3.0 * own).cos()], 0.1 * t * (1.0 - t));
    let mut way = Vec::new();
    for i in 0..PIECES {
        let t = i as f32 / PIECES as f32;
        way.push((add(mix(mix(crown.at, low, t), mix(low, to, t), t), gnarl(t)), thick));
    }
    match crown.parent {
        Some(p) => way.extend(before[p].way.iter().copied()),
        None => way.push((FORK, thick)),
    }
    Bough { way }
}

impl Tree {
    /// The fibre of the note N: from it over the notes it grows on, along its bough and down the trunk into a root.
    pub fn fibre(&self, n: u32) -> Vec<Point> {
        let star = &self.stars[n as usize];
        let part = |shift: u32| (star.own >> shift & 0xffff) as f32 / 65536.0;
        // (more of them near the bark: that is where they are seen)
        let (deep, wide, wave) = (0.45 + 0.55 * part(0).sqrt(), part(16) - 0.5, part(32));
        let up = |t: f32| Point { at: FORK, out: [0.0, 1.0, 0.0], up: t };
        let mut line: Vec<Point> = Vec::new();
        let mut at = Some(n);
        while let Some(i) = at.filter(|_| line.len() < 60) {
            line.push(Point { at: self.stars[i as usize].at, ..up(3.0) });
            at = self.stars[i as usize].on;
        }
        let notes = self.stars.len();
        // where it comes to the trunk, and on which side
        let mut side = star.at;
        let mut begin = 0.72 + 0.2 * part(48);
        if let Some(b) = star.bough {
            let way_down = &self.boughs[b as usize].way;
            let turn = part(24) * std::f32::consts::TAU;
            for (i, pair) in way_down.windows(2).enumerate() {
                let ((at, thick), (next, _)) = (pair[0], pair[1]);
                // (into the trunk from its side and not through its middle)
                if long(less(at, FORK)) < 0.14 && i > 2 {
                    break;
                }
                let along = way(less(next, at));
                let u = way(cross(along, [0.31, 0.2, 0.93]));
                let v = cross(along, u);
                let t = i as f32 / way_down.len() as f32;
                let out = add(times(u, (turn + 2.4 * t).cos()), times(v, (turn + 2.4 * t).sin()));
                // (wide where the notes begin, then together)
                let wide = thick * deep * (1.0 + 1.6 * soft(0.25, 0.0, t));
                line.push(Point { at: add(at, times(out, wide)), out, up: 2.0 - t });
                side = less(at, FORK);
            }
            begin = 0.94;
        }
        let turn = side[2].atan2(side[0]) + 1.5 * wide;
        const WIND: f32 = 2.1;
        // (not all leave the trunk at the same height)
        let foot_at = 0.16 * part(8);
        for i in 0..=11 {
            let t = foot_at + (begin - foot_at) * (1.0 - i as f32 / 11.0);
            let turn = turn - WIND * (begin - t) + 0.12 * (t * 8.0 + 6.0 * wave).sin();
            let out = [turn.cos(), 0.0, turn.sin()];
            line.push(Point { at: add(trunk_at(t), times(out, girth(t, notes) * deep)), out, up: t });
        }
        // the roots: a few directions, in which the fibres come together and part again
        let foot = turn - WIND * (begin - foot_at);
        let roots = (notes as f32).sqrt().clamp(3.0, 9.0).floor();
        let root = (foot / std::f32::consts::TAU * roots).round();
        let (own, far) = (root * 2.3, 0.35 + 0.5 * wave.sqrt());
        let base = girth(foot_at, notes) * deep;
        for i in 1..=9 {
            let t = i as f32 / 9.0;
            let r = base + (far - base).max(0.05) * t;
            let turn = mix([foot, 0.0, 0.0], [root * std::f32::consts::TAU / roots, 0.0, 0.0], soft(0.0, 0.4, t))[0]
                + 0.22 * (t * 5.0 + own).sin() * t
                + 0.55 * wide * t * t;
            let high = trunk_at(foot_at)[1] - (0.13 + foot_at * 0.6) * t.powf(0.7)
                + 0.045 * (t * 8.0 + own).sin() * soft(0.0, 0.3, t)
                + 0.05 * wide * t;
            line.push(Point { at: [r * turn.cos(), high, r * turn.sin()], out: [turn.cos() * 0.4, 0.9, turn.sin() * 0.4], up: -t });
        }
        sparse(smooth(smooth(line)))
    }

    /// The way of the link between the notes A and B: along their boughs, as far as they are apart in the tree.
    pub fn link(&self, a: u32, b: u32) -> [P; 5] {
        let (a, b) = (&self.stars[a as usize], &self.stars[b as usize]);
        if a.bough == b.bough {
            let by = mix(a.at, b.at, 0.5);
            let to = a.bough.map_or(FORK, |c| self.boughs[c as usize].way[0].0);
            return [a.at, mix(a.at, mix(by, to, 0.3), 0.6), mix(by, to, 0.3), mix(b.at, mix(by, to, 0.3), 0.6), b.at];
        }
        let near = |s: &Star| match s.bough {
            Some(c) => {
                let way = &self.boughs[c as usize].way;
                mix(s.at, way[way.len() / 3].0, 0.75)
            }
            None => s.at,
        };
        let middle = add(FORK, [0.0, 0.16, 0.0]);
        [a.at, near(a), mix(middle, mix(near(a), near(b), 0.5), 0.35), near(b), b.at]
    }
}

/// LINE without the points that nobody would miss: those that lie nearly on the way between the ones kept beside them.
fn sparse(line: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(line.len() / 2);
    for (i, p) in line.iter().enumerate() {
        if let (Some(last), Some(next)) = (out.last(), line.get(i + 1)) {
            let (all, to) = (less(next.at, last.at), less(p.at, last.at));
            let off = long(cross(all, to)) / long(all).max(1e-6);
            if off < 0.0012 && long(all) < 0.12 {
                continue;
            }
        }
        out.push(*p);
    }
    out
}

/// LINE with its corners cut (Chaikin): its ends stay.
fn smooth(line: Vec<Point>) -> Vec<Point> {
    let mut out = Vec::with_capacity(2 * line.len());
    out.extend(line.first().copied());
    for w in line.windows(2) {
        let part = |t: f32| Point { at: mix(w[0].at, w[1].at, t), out: mix(w[0].out, w[1].out, t), up: w[0].up + (w[1].up - w[0].up) * t };
        out.extend([part(0.25), part(0.75)]);
    }
    out.extend(line.last().copied());
    out
}

/// The notes of one crown. The oldest stand inside, and each grows on the one from which the way to it is shortest, also counted from
/// the bough's end: that makes twigs that branch as wood does, and not a ball of spokes.
fn twigs(list: &[&Note], crown: &Crown, bough: u32, tree: &mut Tree) {
    let n = crown.own.len();
    let mut places: Vec<(P, f32)> = Vec::with_capacity(n);
    for (i, note) in crown.own.iter().enumerate() {
        let h = number(&list[*note].path);
        let (turn, up) = ((h & 0xffff) as f32 / 65536.0 * std::f32::consts::TAU, (h >> 16 & 0xffff) as f32 / 32768.0 - 1.0);
        let flat = (1.0 - up * up).sqrt();
        // (no smooth ball: some reach further out than others)
        let r = crown.r * ((i as f32 + 0.6) / n as f32).cbrt() * (0.68 + 0.32 * (h >> 32 & 0xffff) as f32 / 65536.0);
        let at = add(crown.at, times([flat * turn.cos(), up, flat * turn.sin()], r));
        let mut best = (long(less(at, crown.at)), None, 0.0);
        for j in (0..i).step_by(i.div_ceil(LOOKED_AT).max(1)) {
            let (p, way) = places[j];
            let d = long(less(at, p));
            if d + 0.4 * way < best.0 {
                best = (d + 0.4 * way, Some(j), way + d);
            }
        }
        places.push((at, if best.1.is_some() { best.2 } else { best.0 }));
        let star = &mut tree.stars[*note];
        (star.at, star.topic, star.bough) = (at, Some(crown.topic), Some(bough));
        star.on = best.1.map(|j| crown.own[j] as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(path: &str, modified: i64, links: &[&str]) -> (String, Note) {
        let folder = path.rsplit_once('/').map_or("", |x| x.0).to_owned();
        let links = links.iter().map(|l| l.to_string()).collect();
        (path.to_owned(), Note { path: path.into(), folder, title: path.into(), modified, links, ..Note::default() })
    }

    fn many(n: usize) -> BTreeMap<String, Note> {
        let folders = ["Guides", "Lessons", "Lessons/Rust", "Projects/Desktop", "Talks", "Daily"];
        (0..n).map(|i| note(&format!("{}/note {i:05}.md", folders[[0, 0, 1, 1, 1, 2, 3, 4, 5, 5][i % 10]]), i as i64, &[])).collect()
    }

    fn near(a: P, b: P) -> bool {
        long(less(a, b)) < 1e-4
    }

    #[test]
    fn every_note_has_a_place_and_hangs_on_the_tree() {
        let mut notes = many(400);
        notes.extend([note("Home.md", 5, &[]), note("README.md", 6, &[])]);
        let tree = grow(&notes);
        assert_eq!(tree.stars.len(), 402);
        let names: Vec<(&str, usize)> = tree.topics.iter().map(|t| (t.name.as_str(), t.notes)).collect();
        assert_eq!(names.iter().map(|n| n.0).collect::<Vec<_>>(), ["Daily", "Guides", "Lessons", "Projects", "Talks"]);
        assert_eq!(names.iter().map(|n| n.1).sum::<usize>(), 400, "a folder counts what is in the folders in it");
        for ((path, n), s) in notes.iter().zip(&tree.stars) {
            assert!(s.at.iter().all(|x| x.is_finite()), "{path}");
            assert_eq!(s.topic.map(|t| tree.topics[t as usize].name.as_str()), path.split_once('/').map(|x| x.0), "{path}");
            // its fibre begins at it and ends in the ground, without a jump
            let i = notes.keys().position(|p| p == path).unwrap() as u32;
            let fibre = tree.fibre(i);
            assert!(near(fibre[0].at, s.at), "{path}");
            let end = fibre.last().unwrap();
            assert!(end.at[1] < -0.95 && end.up == -1.0, "{path} hangs in the air: {end:?}");
            for w in fibre.windows(2) {
                assert!(w[1].at.iter().all(|x| x.is_finite()) && long(less(w[0].at, w[1].at)) < 0.45, "{path}: {w:?}");
            }
            assert!(s.at[1] <= tree.top + 0.01 || n.folder.is_empty());
            assert!(s.at[0].hypot(s.at[2]) <= tree.side + 0.01, "{path}");
            assert!(s.at[1] > -0.75, "{path} lies on the ground");
        }
    }

    #[test]
    fn no_two_folders_grow_into_each_other() {
        for n in [1usize, 2, 9, 30] {
            let notes: BTreeMap<String, Note> = (0..n * 12).map(|i| note(&format!("Folder {}/{i}.md", i % n), i as i64, &[])).collect();
            let list: Vec<&Note> = notes.values().collect();
            let (mut c, _) = crowns(&list, &mut Vec::new());
            spread(&mut c, notes.len());
            for a in 0..c.len() {
                for b in a + 1..c.len() {
                    let gap = long(less(c[a].at, c[b].at)) - c[a].r - c[b].r;
                    assert!(gap > -0.02, "{n} folders: {gap}");
                }
            }
        }
    }

    /// The same notes give the same tree, and one more note at a folder's end moves the others only a little.
    #[test]
    fn a_new_note_leaves_the_others_nearly_where_they_are() {
        let mut notes = many(300);
        let before = grow(&notes);
        let again = grow(&notes);
        assert!(before.stars.iter().zip(&again.stars).all(|(a, b)| a.at == b.at));
        let places: BTreeMap<String, P> = notes.keys().cloned().zip(before.stars.iter().map(|s| s.at)).collect();
        notes.extend([note("Lessons/the newest.md", 10_000, &[])]);
        let after = grow(&notes);
        for ((path, _), s) in notes.iter().zip(&after.stars) {
            if let Some(old) = places.get(path) {
                assert!(long(less(*old, s.at)) < 0.05, "{path} moved by {}", long(less(*old, s.at)));
            }
        }
    }

    #[test]
    fn linked_notes_are_joined_once_whoever_names_the_other() {
        let notes: BTreeMap<String, Note> = [
            note("a/one.md", 1, &["a/two.md", "b/three.md", "gone.md", "a/one.md"]),
            note("a/two.md", 2, &["a/one.md"]),
            note("b/three.md", 3, &[]),
        ]
        .into();
        let tree = grow(&notes);
        assert_eq!(tree.threads, [[0, 1], [0, 2]]);
        assert_eq!(tree.stars.iter().map(|s| s.with.len()).collect::<Vec<_>>(), [2, 1, 1]);
    }

    #[test]
    fn the_tree_grows_with_the_notes() {
        let thick = |n: usize| {
            let tree = grow(&many(n));
            let waist =
                |i: u32| tree.fibre(i).iter().filter(|p| p.up > 0.4 && p.up < 0.6).map(|p| p.at[0].hypot(p.at[2])).fold(0.0, f32::max);
            (0..n as u32).map(waist).fold(0.0, f32::max)
        };
        let sizes = [5, 40, 150].map(thick);
        assert!(sizes[0] < sizes[1] && sizes[1] < sizes[2], "{sizes:?}");
        let tree = grow(&BTreeMap::new());
        assert!(tree.stars.is_empty() && tree.topics.is_empty());
        assert!(tree.side > 0.0 && tree.top > -1.0);
    }
}
