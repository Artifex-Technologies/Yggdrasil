//! Text in every script (YGG-621). The system's font (paint.rs) has the letters of a few scripts only. What it lacks is drawn with
//! an installed font that has it, found through fontconfig the first time a letter of that script comes; letters that join (Arabic)
//! or stand on each other are placed by HarfBuzz' rules (harfrust), and what is read from right to left stands that way.
//!
//! Text that needs none of this, which is nearly all of it, takes the short way: letter by letter, as the font has them (`plain`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ab_glyph::{Font, FontRef, FontVec, GlyphId, PxScale, PxScaleFont, ScaleFont, VariableFont};
use harfrust::{unicode, Direction, Script};

/// Where an installed font with the letter is, in bold or not: its file, and which one in it.
type Find = fn(char, bool) -> Option<(PathBuf, u32)>;

/// The system's font in one weight, with what helps out where it lacks a letter.
pub struct Face {
    font: FontVec,
    file: PathBuf,
    bold: bool,
    find: Find,
    others: RefCell<Others>,
}

#[derive(Default)]
struct Others {
    /// The fonts for a script (`group`), and whether another may still be looked for.
    found: HashMap<u32, (Vec<Other>, bool)>,
    /// How often one was looked for.
    asked: usize,
    /// This font once more, for the letters of its own that join.
    own: Option<Option<Other>>,
    /// Texts as they were set last.
    set: HashMap<String, Rc<Vec<Piece>>>,
}

/// The most that is looked for: somebody's text with a letter of every script there is does not hold the panel up for long.
const MOST_ASKED: usize = 40;
/// The most fonts for one script (signs are in many of them).
const MOST_FONTS: usize = 3;
/// The most texts that are kept as they were set.
const MOST_SET: usize = 512;

impl Deref for Face {
    type Target = FontVec;
    fn deref(&self) -> &FontVec {
        &self.font
    }
}

/// A font that is not the system's own choice. Its file is mapped into memory, so that only what is drawn is read from it.
#[derive(Clone, Copy)]
struct Other(&'static Opened);

struct Opened {
    font: FontRef<'static>,
    shapes: harfrust::Font,
    /// The units of the em square.
    em: f32,
}

/// A letter as it is drawn: where it stands, and how far it goes on, in em.
#[derive(Clone, Copy)]
struct Letter {
    id: GlyphId,
    at: (f32, f32),
    on: f32,
}

/// Letters of one font that stand beside each other, from left to right.
enum Piece {
    Plain(String),
    Set(Other, Vec<Letter>),
}

/// What draws a letter.
#[derive(Clone, Copy)]
enum By {
    Plain,
    /// the system's own font, by the rules of the letter's script
    Own(u32),
    Other(Other),
}

impl PartialEq for By {
    fn eq(&self, other: &By) -> bool {
        match (self, other) {
            (By::Plain, By::Plain) => true,
            (By::Own(a), By::Own(b)) => a == b,
            (By::Other(a), By::Other(b)) => std::ptr::eq(a.0, b.0),
            _ => false,
        }
    }
}

/// Whether letters of this kind stand beside each other from left to right, each as the font has it.
fn simple(c: char) -> bool {
    matches!(c as u32, 0..=0x2FF | 0x370..=0x58F | 0x1E00..=0x200A | 0x2010..=0x2029 | 0x202F..=0x205F | 0x2070..=0xA48F | 0xAC00..=0xD7A3 | 0xE000..=0xFAFF
        | 0xFE10..=0xFE1F | 0xFE30..=0xFE6F | 0xFF00..=0xFFEF | 0x1F000..=0x3FFFF)
}

/// What is not drawn: signs that only say how others are to stand.
fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(c as u32, 0xAD | 0x61C | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0xE0000..=0xE0FFF)
}

/// Whether `c` belongs to the letter before it: it stands on it, or says how it joins the next one.
fn on_the_last(c: char) -> bool {
    c as u32 >= 0x300 && (unicode::script(c as u32) == Script::INHERITED || unicode::combining_class(c as u32) != 0)
}

/// The letters for which one font is looked for: a script, Chinese, Japanese and Korean together, and signs by their places in
/// Unicode's table.
fn group(c: char) -> u32 {
    let n = c as u32;
    if matches!(n, 0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF
        | 0x20000..=0x3FFFF)
    {
        return CJK;
    }
    match unicode::script(n) {
        Script::COMMON | Script::INHERITED | Script::UNKNOWN => n >> 8,
        script => u32::from_be_bytes(script.tag().to_be_bytes()),
    }
}

const CJK: u32 = u32::from_be_bytes(*b"Hani");

impl Face {
    pub fn load(pattern: &str, bold: bool) -> Option<Face> {
        let file = crate::paint::fc_match(pattern)?;
        Face::open(file, bold, find)
    }

    fn open(file: PathBuf, bold: bool, find: Find) -> Option<Face> {
        let mut font = FontVec::try_from_vec(std::fs::read(&file).ok()?).ok()?;
        // a variable font (one file for every weight) at the weight asked for; its file's own default need not be regular
        font.set_variation(b"wght", weight(bold));
        Some(Face { font, file, bold, find, others: Default::default() })
    }

    /// Whether `c` is drawn as the font has it, beside the one before it.
    fn plain(&self, c: char) -> bool {
        c.is_ascii() || (simple(c) && self.font.glyph_id(c).0 != 0)
    }

    /// Whether every letter of `text` is there, in this font or in another.
    pub fn has(&self, text: &str) -> bool {
        text.chars().all(|c| unseen(c) || self.font.glyph_id(c).0 != 0 || self.other(c).is_some())
    }

    /// The installed font for a letter that this one lacks.
    fn other(&self, c: char) -> Option<Other> {
        let mut others = self.others.borrow_mut();
        let Others { found, asked, .. } = &mut *others;
        let (fonts, more) = found.entry(group(c)).or_insert((vec![], true));
        if let Some(there) = fonts.iter().find(|f| f.has(c)) {
            return Some(*there);
        }
        if !*more || *asked >= MOST_ASKED {
            return None;
        }
        *asked += 1;
        let new = (self.find)(c, self.bold).and_then(|(file, index)| Other::open(&file, index, self.bold)).filter(|f| f.has(c));
        fonts.extend(new);
        *more = new.is_some() && fonts.len() < MOST_FONTS;
        new
    }

    /// This font once more, for shaping.
    fn own(&self) -> Option<Other> {
        *self.others.borrow_mut().own.get_or_insert_with(|| Other::open(&self.file, 0, self.bold))
    }

    /// The size of the em square, in pixels, of a text of `size` (which is the height of a line).
    fn em(&self, size: f32) -> f32 {
        size * self.font.units_per_em().unwrap_or(1000.0) / self.font.height_unscaled()
    }

    fn by(&self, c: char, last: Option<By>, right_to_left: bool) -> Option<By> {
        if on_the_last(c) {
            match last {
                Some(By::Plain) if !self.plain(c) => return (!unseen(c)).then(|| By::Own(group(c))),
                Some(last) => return Some(last),
                None => {}
            }
        }
        let own = self.font.glyph_id(c).0 != 0;
        if unseen(c) && !self.plain(c) {
            return None;
        }
        if !own {
            // (a bracket or a dot of that script is in its font as well)
            if let Some(By::Other(font)) = last.filter(|_| unicode::script(c as u32) == Script::COMMON) {
                if font.has(c) {
                    return last;
                }
            }
            if let Some(font) = self.other(c) {
                return Some(By::Other(font));
            }
        }
        Some(if right_to_left || (own && !simple(c)) { By::Own(group(c)) } else { By::Plain })
    }

    /// `text` as it is drawn: its pieces from left to right.
    fn set(&self, text: &str) -> Rc<Vec<Piece>> {
        if let Some(set) = self.others.borrow().set.get(text) {
            return set.clone();
        }
        let set = Rc::new(self.pieces(text));
        let mut others = self.others.borrow_mut();
        if others.set.len() >= MOST_SET {
            others.set.clear();
        }
        others.set.insert(text.into(), set.clone());
        set
    }

    fn pieces(&self, text: &str) -> Vec<Piece> {
        // (the signs that turn letters round whatever they are: a file's name could seem to end in something else)
        let text = text.replace(['\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}'], "\u{200b}");
        let info = unicode_bidi::BidiInfo::new(&text, None);
        let mut pieces = vec![];
        for part in &info.paragraphs {
            let (levels, runs) = info.visual_runs(part, part.range.clone());
            for run in runs {
                let right_to_left = levels[run.start].is_rtl();
                let mut set: Vec<Piece> = self
                    .runs(&text, run, right_to_left)
                    .into_iter()
                    .map(|(by, range)| {
                        let part = &text[range];
                        let font = match by {
                            By::Plain => None,
                            By::Own(_) => self.own(),
                            By::Other(font) => Some(font),
                        };
                        font.map_or_else(|| Piece::Plain(part.into()), |f| Piece::Set(f, f.shape(part, right_to_left)))
                    })
                    .collect();
                if right_to_left {
                    set.reverse();
                }
                pieces.append(&mut set);
            }
        }
        pieces
    }

    /// The letters of `text` in `range`, those that one font draws together.
    fn runs(&self, text: &str, range: Range<usize>, right_to_left: bool) -> Vec<(By, Range<usize>)> {
        let mut runs: Vec<(By, Range<usize>)> = vec![];
        for (i, c) in text[range.clone()].char_indices() {
            let (at, end) = (range.start + i, range.start + i + c.len_utf8());
            let Some(by) = self.by(c, runs.last().filter(|r| r.1.end == at).map(|r| r.0), right_to_left) else { continue };
            match runs.last_mut() {
                Some(last) if last.0 == by && last.1.end == at => last.1.end = end,
                // an accent that the font has only together with its letter
                Some(last) if last.0 == By::Plain && last.1.end == at && on_the_last(c) => {
                    let letter = text[last.1.clone()].char_indices().next_back().map_or(0, |(i, _)| i) + last.1.start;
                    last.1.end = letter;
                    if last.1.is_empty() {
                        runs.pop();
                    }
                    runs.push((by, letter..end));
                }
                _ => runs.push((by, at..end)),
            }
        }
        runs
    }

    /// How wide the pieces are for a text of `size`.
    fn width(&self, size: f32, pieces: &[Piece]) -> f32 {
        let em = self.em(size);
        pieces
            .iter()
            .map(|p| match p {
                Piece::Plain(text) => self.plain_width(size, text),
                Piece::Set(_, letters) => letters.iter().map(|l| l.on).sum::<f32>() * em,
            })
            .sum()
    }

    fn plain_width(&self, size: f32, text: &str) -> f32 {
        let mut w = Width::new(self, size);
        text.chars().fold(0.0, |_, c| w.plain(c))
    }
}

fn weight(bold: bool) -> f32 {
    if bold {
        700.0
    } else {
        400.0
    }
}

impl Other {
    /// The font `index` of `file`. One that was opened stays so: each is there once, however often the system's font changes.
    fn open(file: &Path, index: u32, bold: bool) -> Option<Other> {
        type All = std::sync::Mutex<HashMap<(PathBuf, u32, bool), Option<&'static Opened>>>;
        static ALL: std::sync::LazyLock<All> = std::sync::LazyLock::new(Default::default);
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        let opened = all.entry((file.into(), index, bold)).or_insert_with(|| {
            let file = std::fs::File::open(file).ok()?;
            // SAFETY: a font file mapped read only. A package update puts a new file under the name, which leaves this mapping as it
            // was; only a file cut short in place would make a read of it fault, as for every program that maps its fonts.
            let map: &'static memmap2::Mmap = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.ok()?));
            let mut font = FontRef::try_from_slice_and_index(map, index).ok()?;
            font.set_variation(b"wght", weight(bold));
            let shapes = harfrust::Font::new(harfrust::font::Blob::from(&map[..]), index)?;
            let shapes = shapes.instance_builder().variations([("wght", weight(bold))]).build();
            Some(Box::leak(Box::new(Opened { em: font.units_per_em()?, font, shapes })))
        });
        opened.map(Other)
    }

    /// Whether it can draw `c` (one with pictures for letters cannot).
    fn has(self, c: char) -> bool {
        let id = self.0.font.glyph_id(c);
        id.0 != 0 && (c.is_whitespace() || self.0.font.outline(id).is_some())
    }

    fn shape(self, text: &str, right_to_left: bool) -> Vec<Letter> {
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        buffer.set_direction(if right_to_left { Direction::RightToLeft } else { Direction::LeftToRight });
        if harfrust::shape(&harfrust::ShaperFont::new(&self.0.shapes), &mut buffer, harfrust::ShapeOptions::new()).is_err() {
            return vec![];
        }
        let em = |n: i32| n as f32 / self.0.em;
        let letters = buffer.glyph_infos().iter().zip(buffer.glyph_positions());
        letters.map(|(l, p)| Letter { id: GlyphId(l.glyph_id as u16), at: (em(p.x_offset), em(p.y_offset)), on: em(p.x_advance) }).collect()
    }
}

/// The width of a text in pixels as it grows, a character at a time.
pub struct Width<'a> {
    face: &'a Face,
    font: PxScaleFont<&'a FontVec>,
    size: f32,
    last: Option<(char, GlyphId, f32)>,
    sum: f32,
    /// What came since the last space, when it is not all plain: how wide a letter is depends on those beside it.
    word: String,
}

impl Width<'_> {
    pub fn new(face: &Face, size: f32) -> Width<'_> {
        Width { face, font: face.font.as_scaled(PxScale::from(size)), size, last: None, sum: 0.0, word: String::new() }
    }

    /// How wide it is with `c` after it, which is not added.
    pub fn with(&self, c: char) -> f32 {
        if self.word.is_empty() && self.face.plain(c) {
            return self.to(self.font.glyph_id(c));
        }
        let (sum, mut word) = self.word_with(c);
        word.push(c);
        sum + self.face.width(self.size, &self.face.pieces(&word))
    }

    /// Adds `c`: how wide it is with it.
    pub fn push(&mut self, c: char) -> f32 {
        if !self.word.is_empty() && c.is_whitespace() && self.face.plain(c) {
            self.sum += self.face.width(self.size, &self.face.pieces(&self.word));
            (self.word, self.last) = (String::new(), None);
        }
        if self.word.is_empty() && self.face.plain(c) {
            return self.plain(c);
        }
        (self.sum, self.word) = self.word_with(c);
        self.word.push(c);
        self.sum + self.face.width(self.size, &self.face.pieces(&self.word))
    }

    /// Where the word begins that `c` belongs to, and what it has: an accent takes the letter that it stands on.
    fn word_with(&self, c: char) -> (f32, String) {
        match self.last {
            Some((letter, _, before)) if self.word.is_empty() && on_the_last(c) => (before, letter.into()),
            _ => (self.sum, self.word.clone()),
        }
    }

    fn plain(&mut self, c: char) -> f32 {
        let g = self.font.glyph_id(c);
        let sum = self.to(g);
        self.last = Some((c, g, self.sum));
        self.sum = sum;
        sum
    }

    fn to(&self, g: GlyphId) -> f32 {
        self.sum + self.last.map_or(0.0, |l| self.font.kern(l.1, g)) + self.font.h_advance(g)
    }
}

pub fn text_width(face: &Face, size: f32, s: &str) -> f32 {
    if s.chars().all(|c| face.plain(c)) {
        return face.plain_width(size, s);
    }
    face.width(size, &face.set(s))
}

/// Each letter of `s` as it is drawn for a text of `size` that begins at `x` on the line `baseline`, to `draw`. Returns the width.
pub fn outlines(face: &Face, size: f32, (x, baseline): (f32, f32), s: &str, draw: &mut dyn FnMut(ab_glyph::OutlinedGlyph)) -> f32 {
    let f = face.font.as_scaled(PxScale::from(size));
    let mut cursor = x;
    let plain = |cursor: &mut f32, text: &str, draw: &mut dyn FnMut(ab_glyph::OutlinedGlyph)| {
        let mut prev = None;
        for ch in text.chars() {
            let mut g = f.scaled_glyph(ch);
            if let Some(p) = prev {
                *cursor += f.kern(p, g.id);
            }
            g.position = ab_glyph::point(*cursor, baseline);
            prev = Some(g.id);
            let adv = f.h_advance(g.id);
            if let Some(o) = face.font.outline_glyph(g) {
                draw(o);
            }
            *cursor += adv;
        }
    };
    if s.chars().all(|c| face.plain(c)) {
        plain(&mut cursor, s, draw);
        return cursor - x;
    }
    let em = face.em(size);
    for piece in face.set(s).iter() {
        match piece {
            Piece::Plain(text) => plain(&mut cursor, text, draw),
            Piece::Set(Other(o), letters) => {
                // (ab_glyph's scale is the height of the font's lines)
                let scale = PxScale::from(em * o.font.height_unscaled() / o.em);
                for l in letters {
                    let at = ab_glyph::point(cursor + l.at.0 * em, baseline - l.at.1 * em);
                    if let Some(o) = o.font.outline_glyph(l.id.with_scale_and_position(scale, at)) {
                        draw(o);
                    }
                    cursor += l.on * em;
                }
            }
        }
    }
    cursor - x
}

/// The families that are asked for first for a letter, for scripts of which fontconfig's own first one is not the plainest.
fn families(c: char, language: &str) -> &'static str {
    match group(c) {
        CJK => {
            // every Noto CJK font has all of Chinese, Japanese and Korean; they differ in how some characters are written
            match language.split(['.', '@']).next().unwrap_or_default() {
                l if l.starts_with("ja") => "Noto Sans CJK JP",
                l if l.starts_with("ko") => "Noto Sans CJK KR",
                "zh_TW" | "zh_MO" => "Noto Sans CJK TC",
                "zh_HK" => "Noto Sans CJK HK",
                _ => "Noto Sans CJK SC",
            }
        }
        g => match &g.to_be_bytes() {
            b"Arab" => "Noto Sans Arabic,Noto Naskh Arabic",
            b"Hebr" => "Noto Sans Hebrew",
            b"Grek" | b"Cyrl" | b"Latn" => "Noto Sans",
            _ => "",
        },
    }
}

/// The installed font for `c`: one fc-match (about 10 ms), which names some font or other also when none has it.
fn find(c: char, bold: bool) -> Option<(PathBuf, u32)> {
    let language = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty());
    let weight = if bold { "bold" } else { "regular" };
    let first = match families(c, &language.unwrap_or_default()) {
        // (named twice, the system's font would go before one that has the letter)
        "" => String::new(),
        some => format!("{some},"),
    };
    let pattern = format!("{first}sans-serif:weight={weight}:scalable=true:charset={:x}", c as u32);
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{file}\t%{index}", &pattern])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let out = String::from_utf8_lossy(&out.stdout);
    let (file, index) = out.trim().split_once('\t')?;
    // (the upper half of the number is a named weight of a variable font)
    Some((PathBuf::from(file), index.parse::<u32>().ok()? & 0xffff))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fylgja::{fit, wrap};
    use std::cell::Cell;

    thread_local! {
        static ASKED: Cell<usize> = const { Cell::new(0) };
    }

    fn made(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/letters").join(name)
    }

    /// The made-up fonts (tests/letters/make.py), of which the second is what fontconfig names whatever it is asked for.
    fn face() -> Face {
        ASKED.set(0);
        let more = |_: char, _: bool| {
            ASKED.set(ASKED.get() + 1);
            Some((made("more.ttf"), 0))
        };
        Face::open(made("system.ttf"), false, more).unwrap()
    }

    /// What is drawn, from left to right: the letters' names in their fonts, with a star when it is the system's.
    fn drawn(face: &Face, text: &str) -> Vec<String> {
        let mut at = vec![];
        let width = outlines(face, 20.0, (100.0, 50.0), text, &mut |o| at.push(o.glyph().position.x));
        assert!((width - text_width(face, 20.0, text)).abs() < 0.001, "{text}");
        // (what stands on a letter goes back a little)
        let sorted = at.is_sorted() || text.contains('\u{e4c}');
        assert!(sorted && at.iter().all(|x| (100.0..100.0 + width).contains(x)), "{text}: {at:?}");
        let name = |font: Other, id: GlyphId| {
            let shapes = harfrust::ShaperFont::new(&font.0.shapes);
            shapes.glyph_name(harfrust::GlyphId::new(id.0.into())).unwrap().to_string()
        };
        let own = face.own().unwrap();
        let pieces = if text.chars().all(|c| face.plain(c)) { vec![Piece::Plain(text.into())] } else { face.pieces(text) };
        let names: Vec<String> = pieces
            .iter()
            .flat_map(|p| match p {
                Piece::Plain(t) => t.chars().map(|c| name(own, face.glyph_id(c)) + "*").collect::<Vec<_>>(),
                Piece::Set(f, l) => l.iter().map(|l| name(*f, l.id) + if std::ptr::eq(f.0, own.0) { "*" } else { "" }).collect::<Vec<_>>(),
            })
            .collect();
        assert_eq!(names.iter().filter(|n| *n != "u0020*").count(), at.len(), "{text}: {names:?}");
        names
    }

    fn of(text: &str) -> Vec<String> {
        text.chars().map(|c| format!("u{:04X}", c as u32)).collect()
    }

    const NAMES: [&str; 8] = ["Почта", "Αρχεία", "מסמכים", "رسائل", "文档", "メール", "메일", "ไฟล์"];

    #[test]
    fn a_name_in_any_script_is_drawn_in_its_letters() {
        let face = face();
        for name in NAMES {
            assert!(face.has(name));
            let is = drawn(&face, name);
            assert!(is.len() == name.chars().count() && !is.iter().any(|n| n.contains(".notdef") || n.ends_with('*')), "{name}: {is:?}");
            // beside the system's own letters
            let is = drawn(&face, &format!("a {name}, b"));
            assert_eq!(is.iter().filter(|n| n.ends_with('*')).count(), 5, "{name}: {is:?}");
        }
        assert_eq!(drawn(&face, "文档"), of("文档"));
        // the brackets of a script come from its font too, also in front of it
        assert_eq!(drawn(&face, "「文档」、"), of("「文档」、"));
    }

    #[test]
    fn arabic_joins_and_runs_from_right_to_left() {
        let face = face();
        assert_eq!(drawn(&face, "رسائل"), ["u0644.fina", "u0626.init", "u0627.fina", "u0633.init", "u0631"]);
        assert_eq!(drawn(&face, "سسس"), ["u0633.fina", "u0633.medi", "u0633.init"]);
        // a sign that keeps two letters apart, and is not seen itself
        let apart = drawn(&face, "س\u{200c}س");
        assert_eq!(apart.iter().filter(|n| *n == "u0633").count(), 2, "{apart:?}");
        // Hebrew does not join; numbers in it stand as everywhere
        let is = drawn(&face, "מסמכים 12");
        assert_eq!((&is[..3], is.last().unwrap().as_str()), (&["u0031*".to_string(), "u0032*".into(), "u0020*".into()][..], "u05DE"));
        // in a sentence from left to right it stands in its place, and brackets turn with it
        let is = drawn(&face, "a (מס) b");
        let mut right = vec!["u0061*", "u0020*", "u0028*", "u05E1", "u05DE", "u0029*", "u0020*", "u0062*"];
        assert_eq!(is, right);
        right = vec!["u0028*", "u05E1", "u05DE", "u0029*"];
        assert_eq!(drawn(&face, "(מס)"), right);
    }

    #[test]
    fn a_text_is_cut_at_its_own_end() {
        let face = face();
        for name in NAMES {
            let right_to_left = matches!(name, "מסמכים" | "رسائل");
            let name = &name.repeat(2);
            let whole = text_width(&face, 20.0, name);
            assert_eq!(&fit(&face, 20.0, name, whole + 0.01), name);
            let cut = fit(&face, 20.0, name, whole * 0.75);
            assert!(cut.ends_with('…') && name.starts_with(cut.trim_end_matches('…')) && cut.chars().count() > 1, "{name}: {cut}");
            assert!(text_width(&face, 20.0, &cut) <= whole * 0.75, "{name}: {cut}");
            let is = drawn(&face, &cut);
            let dots = is.iter().position(|n| n == "u2026*").unwrap();
            assert_eq!(dots, if right_to_left { 0 } else { is.len() - 1 }, "{name}: {is:?}");
        }
        // and lines are no wider than their room, whatever is in them
        let text = NAMES.join(" ").repeat(3);
        let (lines, _) = wrap(&face, 20.0, &text, 90.0, 50);
        assert!(lines.len() > 5 && lines.iter().all(|l| text_width(&face, 20.0, l) <= 90.01), "{lines:?}");
    }

    /// The bars are 0.6 em high in both fonts, of which the second has higher lines; the Thai mark stands 0.7 em over the line.
    #[test]
    fn letters_of_both_fonts_have_one_size_and_marks_their_height() {
        let face = face();
        let mut at = vec![];
        outlines(&face, 100.0, (0.0, 200.0), "aПล\u{e4c}", &mut |o| at.push(o.px_bounds()));
        let heights: Vec<_> = at.iter().map(|b| (b.min.y.round(), b.max.y.round())).collect();
        assert_eq!(heights, [(140.0, 200.0), (140.0, 200.0), (140.0, 200.0), (70.0, 130.0)]);
    }

    #[test]
    fn a_text_grows_as_wide_as_it_is() {
        let face = face();
        for text in [
            "abc é…",
            "a Почта b",
            "رسائل",
            "x رسائل 12 文档 y",
            "ae\u{301}b",
            "ae\u{301}",
            "Vס\u{200d}ס",
            "\u{301}a",
            "a\nПочта\tb",
            "a\u{ad}文\u{ad}b",
            "bПочта b b",
        ] {
            let mut w = Width::new(&face, 20.0);
            let mut part = String::new();
            for c in text.chars() {
                part.push(c);
                let with = w.with(c);
                let is = w.push(c);
                assert_eq!(with, is, "{part:?}");
                assert!((is - text_width(&face, 20.0, &part)).abs() < 0.01, "{part:?}: {is} {}", text_width(&face, 20.0, &part));
            }
        }
    }

    #[test]
    fn accents_and_signs_that_are_not_seen() {
        let face = face();
        // the system's font has this letter only with its accent
        assert_eq!(drawn(&face, "cae\u{301}t"), ["u0063*", "u0061*", "u00E9*", "u0074*"]);
        // nothing turns the end of a file's name round
        assert_eq!(drawn(&face, "a\u{202e}gpj.exe\u{202c}"), drawn(&face, "agpj.exe"));
        assert_eq!(drawn(&face, "a\u{200b}b\u{feff}"), drawn(&face, "ab"));
        assert!(face.has("a\u{200b}b\u{202e}\n\u{85}"));
        // a coloured picture is no letter: a box, as there was
        assert!(!face.has("\u{1f600}"));
        assert_eq!(drawn(&face, "\u{1f600}"), [".notdef*"]);
    }

    #[test]
    fn a_font_is_looked_for_once_and_not_for_ever() {
        let face = face();
        drawn(&face, "Files, Café …");
        assert_eq!(ASKED.get(), 0, "it has all of these");
        for _ in 0..3 {
            NAMES.iter().for_each(|n| drop(drawn(&face, n)));
        }
        assert_eq!(ASKED.get(), 6, "Cyrillic, Greek, Hebrew, Arabic, Thai, and one for Chinese, Japanese and Korean");
        assert_eq!(drawn(&face, "س،"), ["u060C", "u0633"]);
        assert_eq!(ASKED.get(), 6, "a comma of that script is in its font");
        // no font has these
        for _ in 0..3 {
            assert!(!face.has("ⴰ"));
        }
        assert_eq!(ASKED.get(), 7);
        let all: String = (0x700..0x1_4000).filter_map(char::from_u32).collect();
        face.has(&all);
        text_width(&face, 20.0, &all);
        assert!(ASKED.get() <= MOST_ASKED, "{}", ASKED.get());
        // what was set is kept, but not all of it
        for i in 0..2000 {
            text_width(&face, 20.0, &format!("文{i}"));
        }
        assert!(face.others.borrow().set.len() <= MOST_SET);
    }

    /// With the fonts of this computer: no letter that one of them has is a box.
    #[test]
    fn the_installed_fonts_are_found() {
        let Some(fonts) = crate::paint::Fonts::load() else { return };
        for name in NAMES.into_iter().chain(["हिन्दी", "Հայ", "தமிழ்", "★", "☃"]) {
            let pattern = format!(":scalable=true:color=false:charset={:x}", name.chars().next().unwrap() as u32);
            let there = std::process::Command::new("fc-list").args([&pattern, "file"]).output().unwrap();
            if there.stdout.is_empty() {
                continue;
            }
            for face in [&fonts.regular, &fonts.bold] {
                assert!(face.has(name), "{name}: {}", String::from_utf8_lossy(&there.stdout));
                let (mut n, mut boxes) = (0, 0);
                outlines(face, 20.0, (0.0, 0.0), name, &mut |o| (n, boxes) = (n + 1, boxes + usize::from(o.glyph().id.0 == 0)));
                assert!(n > 0 && boxes == 0, "{name}");
            }
        }
    }

    /// What the bar's texts cost (`--ignored --nocapture`, best in release).
    #[test]
    #[ignore = "prints times"]
    fn what_text_costs() {
        let fonts = crate::paint::Fonts::load().unwrap();
        for text in ["Thu Dec 25  9:41 AM", "Files, Café and Überblick", "Почта", "رسائل جديدة", "文档和下载"] {
            let mut pix = resvg::tiny_skia::Pixmap::new(300, 40).unwrap();
            let time = |what: &str, f: &mut dyn FnMut()| {
                f();
                let t = std::time::Instant::now();
                (0..2000).for_each(|_| f());
                println!("{text}: {what} {:?}", t.elapsed() / 2000);
            };
            time("width", &mut || {
                std::hint::black_box(text_width(&fonts.regular, 15.0, text));
            });
            time("drawn", &mut || {
                crate::paint::draw_text(&mut pix, &fonts.regular, 15.0, 5.0, 20.0, (255, 255, 255, 255), text);
            });
        }
    }
}
