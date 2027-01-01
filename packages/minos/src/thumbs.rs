//! The gallery's pictures on the screen (YGG-366): small ones, made beside the window (`minos_core::small`) and kept for a while. A
//! picture asked for in this frame is always kept; of the others the ones not seen for longest go first.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use eframe::egui;
use minos_core::small::{Key, Maker};

/// So many bytes of pictures are kept beside the ones asked for.
const KEPT: usize = 64 << 20;
/// What a picture counts at least, also one that cannot be read.
const LEAST: usize = 1 << 10;

struct Kept {
    /// None: it cannot be read.
    texture: Option<egui::TextureHandle>,
    bytes: usize,
    asked: u64,
}

pub struct Thumbs {
    maker: Maker,
    kept: HashMap<Key, Kept>,
    /// What this frame asks for and has not: what is in sight, and what comes next to it.
    seen: Vec<Key>,
    next: Vec<Key>,
    asked_before: Vec<Key>,
    frame: u64,
    most: usize,
}

type Shared = Arc<Mutex<Thumbs>>;

fn id() -> egui::Id {
    egui::Id::unique("minos-thumbs")
}

/// Does `f` with this window's pictures.
pub fn with<R>(ctx: &egui::Context, f: impl FnOnce(&mut Thumbs) -> R) -> R {
    let shared = ctx.data(|d| d.get_temp::<Shared>(id())).unwrap_or_else(|| {
        let again = ctx.clone();
        let new = Arc::new(Mutex::new(Thumbs::new(Maker::new(move || again.request_repaint()))));
        ctx.data_mut(|d| d.insert_temp(id(), new.clone()));
        new
    });
    let mut thumbs = shared.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut thumbs)
}

/// At the end of the frame: what is missing is made, and what was not seen for long goes. A window that never showed the gallery has
/// nothing to do here.
pub fn settle(ctx: &egui::Context) {
    if ctx.data(|d| d.get_temp::<Shared>(id())).is_some() {
        with(ctx, |t| t.settle(ctx));
    }
}

impl Thumbs {
    fn new(maker: Maker) -> Thumbs {
        Thumbs { maker, kept: HashMap::new(), seen: vec![], next: vec![], asked_before: vec![], frame: 0, most: KEPT }
    }

    /// The picture, once it is made: before those of `soon`, and only of a file that may be read.
    pub fn get(&mut self, key: Key, may_read: impl FnOnce() -> bool) -> Option<egui::TextureHandle> {
        match self.kept.get_mut(&key) {
            Some(k) => {
                k.asked = self.frame;
                k.texture.clone()
            }
            None => {
                if may_read() {
                    self.seen.push(key);
                }
                None
            }
        }
    }

    /// This one is not in sight yet, and probably soon.
    pub fn soon(&mut self, key: Key, may_read: impl FnOnce() -> bool) {
        match self.kept.get_mut(&key) {
            Some(k) => k.asked = self.frame,
            None if may_read() => self.next.push(key),
            None => {}
        }
    }

    fn settle(&mut self, ctx: &egui::Context) {
        for (key, small) in self.maker.made() {
            let texture = small.map(|s| {
                let image = egui::ColorImage::from_rgba_unmultiplied(s.size, &s.rgba);
                ctx.load_texture("small picture", image, egui::TextureOptions::LINEAR)
            });
            let bytes = texture.as_ref().map_or(0, |t| t.byte_size()).max(LEAST);
            self.kept.insert(key, Kept { texture, bytes, asked: self.frame });
        }
        let mut missing = std::mem::take(&mut self.seen);
        missing.append(&mut self.next);
        missing.retain(|k| !self.kept.contains_key(k));
        if missing != self.asked_before {
            self.maker.want(missing.clone());
            self.asked_before = missing;
        }
        self.forget();
        self.frame += 1;
    }

    fn forget(&mut self) {
        let mut all: usize = self.kept.values().map(|k| k.bytes).sum();
        if all <= self.most {
            return;
        }
        let mut old: Vec<(u64, usize, Key)> =
            self.kept.iter().filter(|(_, k)| k.asked < self.frame).map(|(key, k)| (k.asked, k.bytes, key.clone())).collect();
        old.sort_by_key(|(asked, ..)| *asked);
        for (_, bytes, key) in old {
            if all <= self.most {
                break;
            }
            self.kept.remove(&key);
            all -= bytes;
        }
    }

    #[cfg(test)]
    pub fn pictures(&self) -> Vec<(std::path::PathBuf, Option<[usize; 2]>)> {
        let mut all: Vec<_> = self.kept.iter().map(|(k, v)| (k.path.clone(), v.texture.as_ref().map(|t| t.resolution()))).collect();
        all.sort();
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_not_seen_for_longest_goes_and_what_is_in_sight_stays() {
        let ctx = egui::Context::default();
        let mut t = Thumbs::new(Maker::new(|| {}));
        t.most = 3 * LEAST;
        let key = |n: u32| Key { path: format!("/{n}").into(), modified: None, bytes: 0, px: 1 };
        for n in 0..5 {
            t.kept.insert(key(n), Kept { texture: None, bytes: LEAST, asked: 0 });
        }
        t.frame = 1;
        assert!(t.get(key(0), || true).is_none());
        t.soon(key(1), || true);
        t.settle(&ctx);
        assert_eq!(t.kept.len(), 3);
        assert!(t.kept.contains_key(&key(0)) && t.kept.contains_key(&key(1)));
        // more in sight than are kept: all of them stay, or they would be made again and again
        t.most = LEAST;
        let left: Vec<Key> = t.kept.keys().cloned().collect();
        for k in left {
            t.get(k, || true);
        }
        t.settle(&ctx);
        assert_eq!(t.kept.len(), 3);
        assert!(t.asked_before.is_empty());
    }
}
