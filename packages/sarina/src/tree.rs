//! The tree that Sarina's notes stand on: each main folder is a bough, a folder in it a smaller one, and the notes are the stars on their
//! twigs. A note's place comes from its path and its age among those of its folder (the newest stand outermost, where a tree grows), so
//! the tree looks the same every time, and a new note moves the others very little. Only places are worked out here, in a space where the
//! trunk begins at (0, -1, 0) and y goes up; `map.rs` draws them.

use std::collections::BTreeMap;

use crate::proto::Note;

pub type P = [f32; 3];

pub struct Star {
    pub at: P,
    /// the notes it is linked with, each once, by their place in `Tree::stars`; both directions
    pub with: Vec<u32>,
    /// the main folder it is in (`Tree::topics`); None at the top
    pub topic: Option<u16>,
}

/// A piece of wood from A to B with its thickness at both ends.
pub struct Wood {
    pub a: P,
    pub b: P,
    pub thick: [f32; 2],
    pub topic: Option<u16>,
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
    pub wood: Vec<Wood>,
    /// by name
    pub topics: Vec<Topic>,
    /// how far it goes to the sides, and its highest place
    pub side: f32,
    pub top: f32,
}

/// The golden angle: what is turned by it again and again never stands in rows.
const GOLDEN: f32 = 2.399_963;
/// Where the trunk ends and the boughs begin.
const FORK: P = [0.0, -0.22, 0.0];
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
fn way(a: P) -> P {
    let l = long(a);
    if l > 1e-6 {
        times(a, 1.0 / l)
    } else {
        [0.0, 1.0, 0.0]
    }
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
    tree.stars.extend(list.iter().map(|_| Star { at: FORK, with: Vec::new(), topic: None }));
    thread(&list, &mut tree);
    let (mut crowns, bare) = crowns(&list, &mut tree.topics);
    spread(&mut crowns);
    trunk(&list, bare, &mut tree);
    for c in 0..crowns.len() {
        bough(&crowns, c, list.len(), &mut tree);
        twigs(&list, &crowns[c], &mut tree);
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
fn spread(crowns: &mut [Crown]) {
    let mains = crowns.iter().filter(|c| c.parent.is_none()).count().max(1) as f32;
    let (mut main, mut child) = (0.0f32, 0.0f32);
    for c in 0..crowns.len() {
        let r = crowns[c].r;
        crowns[c].at = match crowns[c].parent {
            None => {
                let (turn, rise) = (main * GOLDEN, 0.12 + 1.2 * (main + 0.5) / mains);
                main += 1.0;
                add(FORK, times([rise.cos() * turn.cos(), rise.sin(), rise.cos() * turn.sin()], 0.45 + r))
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
            c.at[1] = c.at[1].max(c.r - 0.62);
        }
    }
}

/// The trunk, with the notes at the top (BARE) around it.
fn trunk(list: &[&Note], bare: Vec<usize>, tree: &mut Tree) {
    let at = |t: f32| [0.035 * (t * 5.0).sin(), -1.0 + t * (FORK[1] + 1.0), 0.03 * (t * 4.0 + 1.0).sin() * t];
    let thick = |t: f32| 0.036 + 0.05 * (1.0 - t).powi(4);
    for i in 0..16 {
        let (t, u) = (i as f32 / 16.0, (i + 1) as f32 / 16.0);
        tree.wood.push(Wood { a: at(t), b: if i == 15 { FORK } else { at(u) }, thick: [thick(t), thick(u)], topic: None });
    }
    for i in 0..5 {
        let turn = i as f32 * std::f32::consts::TAU / 5.0 + 0.4;
        let out = |r: f32, y: f32| add(at(0.0), [r * turn.cos(), y, r * turn.sin()]);
        let far = 0.15 + 0.05 * (i % 3) as f32;
        tree.wood.push(Wood { a: at(1.0 / 16.0), b: out(far * 0.5, -0.012), thick: [0.045, 0.02], topic: None });
        tree.wood.push(Wood { a: out(far * 0.5, -0.012), b: out(far, -0.05), thick: [0.02, 0.004], topic: None });
    }
    let n = bare.len() as f32;
    for (i, note) in bare.into_iter().enumerate() {
        // (where two pieces of the trunk meet: between them the wood is straight and does not touch the curve)
        let t = ((0.35 + 0.6 * (i as f32 + 0.5) / n) * 16.0).round() / 16.0;
        let turn = i as f32 * GOLDEN + (number(&list[note].path) % 100) as f32 / 100.0;
        let from = at(t);
        let to = add(from, [0.13 * turn.cos(), 0.05, 0.13 * turn.sin()]);
        tree.stars[note].at = to;
        tree.wood.push(Wood { a: from, b: to, thick: [0.008, 0.003], topic: None });
    }
}

/// The bough that leads to the crown C, of a tree with ALL notes: bent upwards, thicker the more notes it carries.
fn bough(crowns: &[Crown], c: usize, all: usize, tree: &mut Tree) {
    let crown = &crowns[c];
    let from = crown.parent.map_or(FORK, |p| crowns[p].at);
    let share = |n: usize| 0.012 + 0.03 * (n as f32 / all.max(1) as f32).sqrt();
    let (begin, end) = (share(crown.all), share(crown.own.len()) * 0.6);
    let bent =
        add(times(add(from, crown.at), 0.5), [0.0, -0.25 * long(less(crown.at, from)) * crown.at[0].hypot(crown.at[2]).min(1.0), 0.0]);
    let at = |t: f32| add(add(times(from, (1.0 - t) * (1.0 - t)), times(bent, 2.0 * t * (1.0 - t))), times(crown.at, t * t));
    let thick = |t: f32| begin + (end - begin) * t;
    for i in 0..8 {
        let (t, u) = (i as f32 / 8.0, (i + 1) as f32 / 8.0);
        tree.wood.push(Wood { a: at(t), b: at(u), thick: [thick(t), thick(u)], topic: Some(crown.topic) });
    }
}

/// The notes of one crown and their twigs. The oldest stand inside, and each hangs on the one from which the way to it is shortest, also
/// counted from the bough's end: that makes twigs that branch as wood does, and not a ball of spokes.
fn twigs(list: &[&Note], crown: &Crown, tree: &mut Tree) {
    let n = crown.own.len();
    let mut places: Vec<(P, f32)> = Vec::with_capacity(n);
    let mut on: Vec<Option<usize>> = Vec::with_capacity(n);
    for (i, note) in crown.own.iter().enumerate() {
        let h = number(&list[*note].path);
        let (turn, up) = ((h & 0xffff) as f32 / 65536.0 * std::f32::consts::TAU, (h >> 16 & 0xffff) as f32 / 32768.0 - 1.0);
        let flat = (1.0 - up * up).sqrt();
        let r = crown.r * ((i as f32 + 0.6) / n as f32).cbrt();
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
        on.push(best.1);
        let star = &mut tree.stars[*note];
        (star.at, star.topic) = (at, Some(crown.topic));
    }
    let mut carries = vec![1.0f32; n];
    for i in (0..n).rev() {
        if let Some(j) = on[i] {
            carries[j] += carries[i];
        }
    }
    let thick = |w: f32| (0.0022 * w.sqrt()).min(0.012);
    for i in 0..n {
        let from = on[i].map_or(crown.at, |j| places[j].0);
        tree.wood.push(Wood { a: from, b: places[i].0, thick: [thick(carries[i]), thick(carries[i]) * 0.7], topic: Some(crown.topic) });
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
            // some wood ends there, and what it begins at is the end of another, down to the ground
            let mut at = s.at;
            let mut steps = 0;
            while !near(at, [0.0, -1.0, 0.0]) {
                let w =
                    tree.wood.iter().find(|w| near(w.b, at) && !near(w.a, at)).unwrap_or_else(|| panic!("{path} hangs in the air: {at:?}"));
                at = w.a;
                steps += 1;
                assert!(steps < 400, "{path}: the wood goes in a ring");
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
            spread(&mut c);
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
    fn no_notes_are_a_bare_trunk() {
        let tree = grow(&BTreeMap::new());
        assert!(tree.stars.is_empty() && !tree.wood.is_empty() && tree.topics.is_empty());
        assert!(tree.side > 0.0 && tree.top > -1.0);
    }
}
