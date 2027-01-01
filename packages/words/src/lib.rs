//! The words in a picture, read by tesseract on this computer: `read` gives the text of a part of a screen (`yggdrasil-shot --text`),
//! `find` every word of any picture with its place (the Picture Viewer).
//!
//! The picture never becomes a file: it goes to tesseract through a pipe, and tesseract runs in a box (bubblewrap) that has the
//! system's programs to read, no network, no home, nothing to write to and limits for memory and time. A picture can come from anyone.
//!
//! Letters on a screen are small for tesseract, which was made for scanned paper. Measured on pictures of our own programs, dark
//! and light: three times the size reads nearly everything (at the plain size it lost whole lines), more brings nothing.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

pub use image::{imageops as turn, GrayImage};
use image::{imageops::invert, Luma};

/// How many times its size a part of a screen at 100 % is read at.
const LARGER: f64 = 3.0;
/// Room around the part, in the enlarged picture: letters at the very edge are read better with it.
const MARGIN: u32 = 30;
/// The largest picture tesseract is given (a 4K screen at 100 % is read at 2.7 times its size), and its own limit for a side.
const MOST_PIXELS: f64 = 60e6;
const LONGEST_SIDE: f64 = 32_000.0;
/// At most this many languages at once: each makes the reading slower and a little less sure.
const MOST_LANGUAGES: usize = 4;
/// After this long the person is told that it is being read.
const SOON: Duration = Duration::from_millis(700);
/// How often it is asked whether the text is still wanted.
const OFTEN: Duration = Duration::from_millis(50);
/// A whole 3440x1440 screen took 4 s with one language and 7 s with three.
const LONGEST: Duration = Duration::from_secs(90);
/// More than the words of any picture need, in bytes: one that takes tesseract over shall not fill this program's memory with its output.
const MOST_SAID: u64 = 8 << 20;
/// The same for what tesseract complains about.
const MOST_ERRORS: u64 = 64 << 10;
/// What tesseract may use in its box: memory (bytes), processor time (seconds), files it writes (none), and threads.
const LIMITS: [&str; 5] = ["--as=4294967296", "--cpu=100", "--fsize=0", "--core=0", "--nproc=32"];

/// The languages of the desktop by tesseract's names for them (`tesseract-data-NAME`).
const NAMES: [(&str, &str); 38] = [
    ("ar", "ara"),
    ("bg", "bul"),
    ("ca", "cat"),
    ("cs", "ces"),
    ("da", "dan"),
    ("de", "deu"),
    ("el", "ell"),
    ("en", "eng"),
    ("es", "spa"),
    ("et", "est"),
    ("fa", "fas"),
    ("fi", "fin"),
    ("fr", "fra"),
    ("he", "heb"),
    ("hi", "hin"),
    ("hr", "hrv"),
    ("hu", "hun"),
    ("id", "ind"),
    ("it", "ita"),
    ("ja", "jpn"),
    ("ko", "kor"),
    ("lt", "lit"),
    ("lv", "lav"),
    ("nb", "nor"),
    ("nl", "nld"),
    ("nn", "nor"),
    ("pl", "pol"),
    ("pt", "por"),
    ("ro", "ron"),
    ("ru", "rus"),
    ("sk", "slk"),
    ("sl", "slv"),
    ("sv", "swe"),
    ("th", "tha"),
    ("tr", "tur"),
    ("uk", "ukr"),
    ("vi", "vie"),
    ("zh", "chi_sim"),
];

/// tesseract's name for the desktop's language, from a locale such as `de_AT.UTF-8`.
fn own_language(locale: &str) -> &'static str {
    if ["zh_TW", "zh_HK", "zh_MO"].iter().any(|l| locale.starts_with(l)) {
        return "chi_tra";
    }
    let short = locale.split(['_', '.', '@']).next().unwrap_or_default();
    NAMES.iter().find(|n| n.0 == short).map_or("eng", |n| n.1)
}

/// The languages to read with, as tesseract wants them (`deu+eng`): the desktop's own, English, then the others that are
/// installed. `list` is what `tesseract --list-langs` says. None: no language is installed.
fn languages(list: &str, locale: &str) -> Option<String> {
    let own = own_language(locale);
    // (the first line is a heading; osd and equ are no languages, and the _vert ones are used by their own language)
    let mut all: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .filter(|l| !matches!(*l, "osd" | "equ") && !l.ends_with("_vert"))
        .collect();
    all.sort_by_key(|l| (*l != own, *l != "eng", *l));
    all.dedup();
    all.truncate(MOST_LANGUAGES);
    (!all.is_empty()).then(|| all.join("+"))
}

/// The languages to read with here. None: tesseract or a language for it is not installed.
pub fn ready() -> Option<String> {
    // (the box has the system's own languages only, whatever the person's settings name)
    let list =
        Command::new("tesseract").arg("--list-langs").env_remove("TESSDATA_PREFIX").stdin(Stdio::null()).stderr(Stdio::null()).output();
    let out = list.ok()?;
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty());
    languages(&String::from_utf8_lossy(&out.stdout), &locale.unwrap_or_default())
}

/// The pixels of a screen (blue, green, red and one more byte) as gray ones.
pub fn gray_of_bgra(bgra: &[u8], w: u32, h: u32) -> GrayImage {
    let gray = |p: &[u8; 4]| shade(p[2], p[1], p[0]);
    GrayImage::from_raw(w, h, bgra.as_chunks::<4>().0.iter().map(gray).collect()).unwrap_or_default()
}

/// The pixels of a picture (red, green, blue, and how solid: the colors are already multiplied by it) as gray ones. What is see-through
/// becomes white, or black where what is solid is mostly light: a logo's white letters would be gone on white. Of a picture with more than
/// MOST pixels, several become one.
pub fn gray_of_rgba(rgba: &[u8], w: u32, h: u32, most: u64) -> GrayImage {
    let all = rgba.as_chunks::<4>().0;
    let (light, solid) = all.iter().fold((0u64, 0u64), |(light, solid), p| (light + shade(p[0], p[1], p[2]) as u64, solid + p[3] as u64));
    let behind = if light * 2 > solid && solid < all.len() as u64 * 250 { 0 } else { 255u32 };
    let gray = |p: &[u8; 4]| (shade(p[0], p[1], p[2]) as u32 + behind * (255 - p[3] as u32) / 255).min(255) as u8;
    let by = (1..).find(|by| w.div_ceil(*by) as u64 * h.div_ceil(*by) as u64 <= most.max(1)).unwrap_or(1);
    if by == 1 {
        return GrayImage::from_raw(w, h, all.iter().map(gray).collect()).unwrap_or_default();
    }
    let (wide, by) = (w as usize, by as usize);
    let (mut out, mut sum) = (Vec::with_capacity(all.len() / (by * by) + wide), vec![(0u32, 0u32); wide.div_ceil(by)]);
    for rows in all.chunks(wide * by) {
        sum.fill((0, 0));
        for row in rows.chunks(wide) {
            for (s, few) in sum.iter_mut().zip(row.chunks(by)) {
                *s = (s.0 + few.iter().map(|p| gray(p) as u32).sum::<u32>(), s.1 + few.len() as u32);
            }
        }
        out.extend(sum.iter().map(|(sum, n)| (sum / (*n).max(1)) as u8));
    }
    GrayImage::from_raw(w.div_ceil(by as u32), h.div_ceil(by as u32), out).unwrap_or_default()
}

fn shade(r: u8, g: u8, b: u8) -> u8 {
    ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8
}

/// Turns light letters on a dark ground into dark ones on a light ground, and says how light the ground is: the shade of the pixel in
/// the middle when all are sorted.
fn dark_on_light(img: &mut GrayImage) -> u8 {
    let mut count = [0usize; 256];
    img.pixels().for_each(|p| count[p.0[0] as usize] += 1);
    let half = img.len() / 2;
    let ground = count
        .iter()
        .scan(0, |sum, n| {
            *sum += n;
            Some(*sum)
        })
        .position(|sum| sum > half)
        .unwrap_or(255) as u8;
    if ground < 128 {
        invert(img);
        return 255 - ground;
    }
    ground
}

/// For each of TO places along a side of FROM pixels: the first pixel that counts for it, and how much that one and the next ones count
/// (Lanczos, three pixels to each side; of a picture that becomes smaller as many more as it is smaller).
fn shares(from: u32, to: u32) -> Vec<(usize, Vec<f32>)> {
    let step = from as f32 / to as f32;
    let wide = step.max(1.0);
    let sinc = |x: f32| if x == 0.0 { 1.0 } else { (x * std::f32::consts::PI).sin() / (x * std::f32::consts::PI) };
    let lanczos = |x: f32| if x.abs() < 3.0 { sinc(x) * sinc(x / 3.0) } else { 0.0 };
    let one = |i: u32| {
        let middle = (i as f32 + 0.5) * step;
        let first = ((middle - 3.0 * wide).floor().max(0.0) as u32).min(from - 1);
        let end = ((middle + 3.0 * wide).ceil() as u32).clamp(first + 1, from);
        let mut of: Vec<f32> = (first..end).map(|p| lanczos((p as f32 + 0.5 - middle) / wide)).collect();
        let sum: f32 = of.iter().sum();
        of.iter_mut().for_each(|v| *v /= sum);
        (first as usize, of)
    };
    (0..to).map(one).collect()
}

/// The picture BY times as large (or as much smaller), with some room around it. None: GO_ON said no. (Row by row, so that it needs no
/// memory but the new picture's, and ends at once when it is not wanted any more.)
fn sized(img: &GrayImage, by: f64, ground: u8, go_on: &dyn Fn() -> bool) -> Option<GrayImage> {
    let size = |v: u32| ((v as f64 * by).round() as u32).max(1);
    let (w, h) = (size(img.width()), size(img.height()));
    let mut out = GrayImage::from_pixel(w + 2 * MARGIN, h + 2 * MARGIN, Luma([ground]));
    if img.is_empty() {
        return Some(out);
    }
    let (from, to, room) = (img.width() as usize, out.width() as usize, MARGIN as usize);
    let across = shares(img.width(), w);
    let mut row = vec![0f32; from];
    for (y, (first, of)) in shares(img.height(), h).into_iter().enumerate() {
        if !go_on() {
            return None;
        }
        row.fill(0.0);
        for (k, share) in of.iter().enumerate() {
            let line = &img.as_raw()[(first + k) * from..][..from];
            row.iter_mut().zip(line).for_each(|(sum, p)| *sum += share * *p as f32);
        }
        let line = &mut out.as_mut()[(y + room) * to + room..][..w as usize];
        for (p, (first, of)) in line.iter_mut().zip(&across) {
            // (`as` keeps it within 0 to 255)
            *p = (row[*first..].iter().zip(of).map(|(v, share)| v * share).sum::<f32>() + 0.5) as u8;
        }
    }
    Some(out)
}

/// BY, but not more than what gives MOST pixels or a side that tesseract refuses.
fn at_most(by: f64, img: &GrayImage, most: f64) -> f64 {
    let (w, h) = (img.width().max(1) as f64, img.height().max(1) as f64);
    by.min((most / (w * h)).sqrt()).min(LONGEST_SIDE / w.max(h))
}

/// A part of a screen, on one that shows `scale` pixels for each unit, as tesseract reads it best: dark letters on a light ground,
/// enlarged, with some room around it.
pub fn prepared(mut img: GrayImage, scale: f64) -> GrayImage {
    let ground = dark_on_light(&mut img);
    let by = at_most((LARGER / scale.max(1.0)).max(1.0), &img, MOST_PIXELS);
    sized(&img, by, ground, &|| true).unwrap_or_default()
}

/// tesseract in its box, reading a picture from its input and writing the text to its output, or with PLACES a table of the words.
fn boxed(languages: &str, places: bool) -> Command {
    let mut c = Command::new("bwrap");
    c.args(["--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib"]);
    c.args(["--symlink", "usr/lib", "/lib64", "--ro-bind-try", "/etc/ld.so.cache", "/etc/ld.so.cache", "--dev", "/dev"]);
    c.args(["--remount-ro", "/dev", "--remount-ro", "/"]);
    c.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--setenv", "PATH", "/usr/bin"]);
    // (one thread: more made nothing faster)
    c.args(["--setenv", "OMP_THREAD_LIMIT", "1", "--", "prlimit"]).args(LIMITS);
    c.args(["tesseract", "stdin", "stdout", "--dpi", "300", "--psm", "3", "-l", languages]);
    if places {
        c.args(["-c", "tessedit_create_tsv=1"]);
    }
    c
}

const TOO_LONG: &str = "it took too long";

/// Runs C on the picture and gives what it writes. GO_ON is asked again and again, with how long it has been, and ends it with false.
fn run(mut c: Command, img: GrayImage, go_on: &mut dyn FnMut(Duration) -> bool) -> Result<String, String> {
    if !go_on(Duration::ZERO) {
        return Err(TOO_LONG.into());
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("bwrap could not be started: {e}"))?;
    let (mut to, from, err) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    std::thread::spawn(move || {
        let head = format!("P5\n{} {}\n255\n", img.width(), img.height());
        to.write_all(head.as_bytes()).and_then(|()| to.write_all(&img))
    });
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let mut text = vec![];
        let _ = from.take(MOST_SAID + 1).read_to_end(&mut text);
        let _ = tell.send(text);
    });
    let said = std::thread::spawn(move || {
        let (mut text, mut err) = (vec![], err);
        let _ = err.by_ref().take(MOST_ERRORS).read_to_end(&mut text);
        // (it would wait for ever if nobody took the rest)
        let _ = std::io::copy(&mut err, &mut std::io::sink());
        String::from_utf8_lossy(&text).trim().lines().last().unwrap_or_default().to_string()
    });
    let since = Instant::now();
    let mut wanted = || since.elapsed() < LONGEST && go_on(since.elapsed());
    let text = loop {
        match told.recv_timeout(OFTEN) {
            Ok(text) if text.len() as u64 > MOST_SAID => break Err("it returned more text than a picture can hold"),
            Ok(text) => break Ok(text),
            Err(RecvTimeoutError::Timeout) if wanted() => {}
            Err(_) => break Err(TOO_LONG),
        }
    };
    // (it can have closed its output and go on all the same)
    let text = text.and_then(|text| loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok((text, status)),
            Ok(None) if wanted() => std::thread::sleep(Duration::from_millis(2)),
            _ => break Err(TOO_LONG),
        }
    });
    let (text, status) = match text {
        Ok(done) => done,
        Err(why) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(why.into());
        }
    };
    if !status.success() {
        return Err(said.join().ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("tesseract ended with {status}")));
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// The text in the picture. `slow` is called once when it takes a moment.
pub fn read(img: GrayImage, languages: &str, slow: &mut dyn FnMut()) -> Result<String, String> {
    let mut told = false;
    let text = run(boxed(languages, false), img, &mut |since| {
        if since >= SOON && !std::mem::replace(&mut told, true) {
            slow();
        }
        true
    })?;
    Ok(tidy(&text))
}

/// A word of a picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// Its place: left, top, right, bottom, each from 0 to 1 of the picture. The words of a level line all have the line's top and bottom.
    pub at: [f32; 4],
    /// Which line of the picture it is in, and which paragraph, counted from 0.
    pub line: usize,
    pub part: usize,
    /// How sure tesseract is of it, from 0 to 100.
    pub sure: f32,
}

/// About how many pixels a photo is read best at, and one from this size on is not made larger than LARGE.
/// (Measured on photos of a page and of a sign and on our own screenshots. At its full 12 million pixels a page lost words, three times
/// enlarged whole lines, and it took 15 s; a screenshot at 3 million had a third of its letters wrong that three times its size has right.)
const PHOTO: f64 = 3e6;
const LARGE: f64 = 12e6;
/// From this many pixels on it is looked at whether it is a photo.
const MANY: f64 = 9e6;
const SCREEN_LARGE: f64 = 45e6;
/// When one of the two ways has found something, the other gets this much longer, or three times as long as the first one took.
const OTHER: Duration = Duration::from_secs(8);

/// Whether the picture was drawn by a computer, as a screenshot is: most pixels are exactly like the one beside them. Those of a photo
/// hardly ever are.
fn drawn(img: &GrayImage) -> bool {
    let wide = img.width().max(1) as usize;
    let (mut same, mut all) = (0, 0);
    for row in img.as_raw().chunks(wide).step_by(7) {
        same += row.windows(2).filter(|p| p[0] == p[1]).count();
        all += row.len() - 1;
    }
    same * 2 > all
}

/// Whether the reading of a picture at BY times its size may end the other one, which is at work still. Not when the picture is DRAWN and
/// was made smaller for it: the letters of a screenshot are as small as they can be read, so that one finds the headings at most.
/// (Measured on one of 5120x2880: 8 sure letters at 0.45 times its size after a second, 1528 at 1.75 times after half a minute.)
fn ends_the_other(by: f64, drawn: bool) -> bool {
    by >= 1.0 || !drawn
}

/// The two sizes a picture is read at, as how many times its own.
fn sizes(img: &GrayImage) -> Vec<f64> {
    let most = if img.len() as f64 > MANY && !drawn(img) { LARGE } else { SCREEN_LARGE };
    let (small, large) = (at_most(LARGER, img, PHOTO), at_most(LARGER, img, most));
    if large < small * 1.3 {
        return vec![large];
    }
    vec![small, large]
}

/// Every word in the picture, in the order of reading. GO_ON is asked again and again: false ends it.
pub fn find(mut img: GrayImage, languages: &str, go_on: &(dyn Fn() -> bool + Sync)) -> Result<Vec<Word>, String> {
    if !go_on() {
        return Err(TOO_LONG.into());
    }
    let ground = dark_on_light(&mut img);
    let drawn = drawn(&img);
    let since = Instant::now();
    // when the other one has to be done
    let end = std::sync::Mutex::new(None::<Instant>);
    let wanted = || go_on() && end.lock().unwrap().is_none_or(|end| Instant::now() < end);
    let one = |by: f64| {
        let ready = sized(&img, by, ground, &wanted).ok_or(TOO_LONG)?;
        let size = [ready.width() - 2 * MARGIN, ready.height() - 2 * MARGIN];
        let words = words_of(&run(boxed(languages, true), ready, &mut |_| wanted())?, size);
        // (one that found nothing sure says nothing about how long the better one may take)
        if worth(&words) > 0 && ends_the_other(by, drawn) {
            end.lock().unwrap().get_or_insert_with(|| Instant::now() + OTHER.max(since.elapsed() * 3));
        }
        Ok(words)
    };
    let all: Vec<Result<Vec<Word>, String>> = std::thread::scope(|s| {
        let one = &one;
        let running: Vec<_> = sizes(&img).into_iter().map(|by| s.spawn(move || one(by))).collect();
        running.into_iter().map(|r| r.join().unwrap_or_else(|_| Err("it stopped partway through".into()))).collect()
    });
    best(all)
}

/// How good a reading is: its sure letters without the unsure ones.
fn worth(words: &[Word]) -> i64 {
    let letters = |w: &Word| w.text.chars().filter(|c| c.is_alphanumeric()).count() as i64;
    words.iter().map(|w| if w.sure >= 60.0 { letters(w) } else { -letters(w) }).sum()
}

/// Whether it has a word at all that is not just a speck taken for a letter.
fn has_words(words: &[Word]) -> bool {
    words.iter().any(|w| w.sure >= 40.0 && w.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2)
}

/// Of what was read in the two ways the one with more sure letters; of two alike the first. Unsure words are better than none.
fn best(all: Vec<Result<Vec<Word>, String>>) -> Result<Vec<Word>, String> {
    let mut kept: Result<Vec<Word>, String> = Err(String::new());
    for one in all {
        let better = match (&kept, &one) {
            (Ok(a), Ok(b)) => (has_words(b), worth(b)) > (has_words(a), worth(a)),
            (Err(_), _) => true,
            (Ok(_), Err(_)) => false,
        };
        if better {
            kept = one;
        }
    }
    kept
}

/// The words of tesseract's table for a picture of SIZE that has the margin around it.
fn words_of(table: &str, [w, h]: [u32; 2]) -> Vec<Word> {
    struct Row {
        line: [u32; 3],
        at: [f32; 4],
        sure: f32,
        text: String,
    }
    let row = |l: &str| {
        // level, page, block, paragraph, line, word, left, top, width, height, how sure, the word
        let c: Vec<&str> = l.splitn(12, '\t').collect();
        let n = |i: usize| c.get(i)?.parse::<f32>().ok();
        let text: String = c.get(11)?.trim().chars().filter(|c| !c.is_control()).collect();
        (c[0] == "5" && !text.is_empty()).then_some(())?;
        let (x, y) = (n(6)? - MARGIN as f32, n(7)? - MARGIN as f32);
        let at = [x / w as f32, y / h as f32, (x + n(8)?) / w as f32, (y + n(9)?) / h as f32].map(|v| v.clamp(0.0, 1.0));
        Some(Row { line: [n(2)? as u32, n(3)? as u32, n(4)? as u32], at, sure: n(10)?, text })
    };
    // (specks and patterns of a photo come out as single signs that it is not sure of)
    let real = |r: &Row| r.sure >= if r.text.chars().any(char::is_alphanumeric) { 20.0 } else { 60.0 };
    let rows: Vec<Row> = table.lines().filter_map(row).filter(real).collect();
    let mut out: Vec<Word> = vec![];
    let (mut line, mut part, mut before) = (0, 0, None::<[u32; 3]>);
    for of in rows.chunk_by(|a, b| a.line == b.line) {
        let here = of[0].line;
        if let Some(b) = before.replace(here) {
            line += 1;
            part += usize::from(b[..2] != here[..2]);
        }
        let (top, bottom) = (of.iter().map(|r| r.at[1]).fold(1.0, f32::min), of.iter().map(|r| r.at[3]).fold(0.0, f32::max));
        let highest = of.iter().map(|r| r.at[3] - r.at[1]).fold(0.0, f32::max);
        // (a line that runs up or down the picture is higher than any of its words)
        let level = bottom - top < highest * 1.4;
        for r in of {
            let at = if level { [r.at[0], top, r.at[2], bottom] } else { r.at };
            out.push(Word { text: r.text.clone(), at, line, part, sure: r.sure });
        }
    }
    out
}

/// The text of these words: a line for each line of the picture, an empty one between paragraphs.
pub fn text_of(words: &[Word]) -> String {
    let mut out = String::new();
    let mut last: Option<&Word> = None;
    for w in words {
        out.push_str(match last {
            None => "",
            Some(l) if l.part != w.part => "\n\n",
            Some(l) if l.line != w.line => "\n",
            // Chinese and Japanese are written without blanks
            Some(l) if l.text.ends_with(without_blanks) && w.text.starts_with(without_blanks) => "",
            Some(_) => " ",
        });
        out.push_str(&w.text);
        last = Some(w);
    }
    out
}

fn without_blanks(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}')
}

/// Without the page mark at the end, blanks at the ends of lines and more than one empty line in a row.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut empty = 0;
    for line in text.lines() {
        let line: String = line.chars().filter(|c| *c == '\t' || !c.is_control()).collect();
        let line = line.trim_end();
        if line.is_empty() {
            empty += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if empty > 0 { "\n\n" } else { "\n" });
        }
        empty = 0;
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "List of available languages in \"/usr/share/tessdata/\" (6):\ndeu\neng\nequ\njpn\njpn_vert\nosd\n";

    #[test]
    fn the_desktops_language_comes_first_then_english() {
        assert_eq!(languages(LIST, "en_US.UTF-8").as_deref(), Some("eng+deu+jpn"));
        assert_eq!(languages(LIST, "de_AT.UTF-8").as_deref(), Some("deu+eng+jpn"));
        assert_eq!(languages(LIST, "ja_JP.UTF-8").as_deref(), Some("jpn+eng+deu"));
        assert_eq!(languages(LIST, "fr_FR.UTF-8").as_deref(), Some("eng+deu+jpn"), "French is not installed");
        assert_eq!(languages(LIST, "C.UTF-8").as_deref(), Some("eng+deu+jpn"));
        assert_eq!(languages("Languages (1):\nosd\n", "en_US.UTF-8"), None, "no language at all");
        assert_eq!(languages("a\nb\nc\nd\ne\nf\n", "").as_deref(), Some("a+b+c+d"), "not more than four");
        assert_eq!((own_language("zh_CN.UTF-8"), own_language("zh_TW.UTF-8")), ("chi_sim", "chi_tra"));
    }

    /// A ground of one colour with a bar of another, as BGRA.
    fn part(w: u32, h: u32, ground: [u8; 3], bar: [u8; 3]) -> Vec<u8> {
        let px = |i: u32| if (h / 3..h / 2).contains(&(i / w)) { bar } else { ground };
        (0..w * h).flat_map(|i| [px(i)[2], px(i)[1], px(i)[0], 255]).collect()
    }

    #[test]
    fn light_letters_on_a_dark_ground_become_dark_on_light() {
        for (ground, bar) in [([16, 17, 22], [240, 240, 240]), ([250, 250, 252], [20, 20, 30])] {
            let img = prepared(gray_of_bgra(&part(60, 30, ground, bar), 60, 30), 1.0);
            assert_eq!((img.width(), img.height()), (60 * 3 + 60, 30 * 3 + 60));
            let at = |x, y| img.get_pixel(x, y).0[0];
            assert!(at(120, 40) > 225, "the ground is light: {}", at(120, 40));
            assert!(at(120, 30 + 36) < 40, "the bar is dark: {}", at(120, 66));
            assert_eq!(at(2, 2), at(120, 40), "the room around it has the ground's own shade");
        }
    }

    #[test]
    fn a_picture_that_is_large_already_is_enlarged_less() {
        let size = |w: u32, h: u32, scale| {
            let img = prepared(GrayImage::from_pixel(w, h, Luma([255])), scale);
            (img.width() - 60, img.height() - 60)
        };
        assert_eq!(size(100, 40, 1.0), (300, 120));
        assert_eq!(size(100, 40, 1.5), (200, 80), "on a screen at 150 %");
        assert_eq!(size(100, 40, 4.0), (100, 40), "never smaller than it is");
        assert_eq!(size(16_000, 2, 1.0), (32_000, 4), "tesseract refuses a longer side");
        assert_eq!(size(1, 1, 1.0), (3, 3));
    }

    fn row(line: [u32; 3], at: [u32; 4], sure: f32, text: &str) -> String {
        let [block, part, l] = line;
        let [x, y, w, h] = at;
        format!("5\t1\t{block}\t{part}\t{l}\t1\t{}\t{}\t{w}\t{h}\t{sure}\t{text}\n", x + MARGIN, y + MARGIN)
    }

    /// A table as tesseract writes it: two lines of a paragraph, a speck, and a word further down.
    fn table() -> String {
        let head = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n1\t1\t0\t0\t0\t0\t0\t0\t1060\t560\t-1\t\n";
        let words = [
            row([1, 1, 1], [100, 50, 80, 40], 96.0, "Lake"),
            row([1, 1, 1], [200, 60, 90, 20], 91.5, "Trail"),
            row([1, 1, 2], [100, 100, 60, 40], 88.0, "2.4"),
            row([2, 1, 1], [700, 100, 5, 5], 12.0, "a"),
            row([2, 1, 2], [710, 110, 5, 5], 45.0, "~"),
            row([3, 1, 1], [100, 300, 60, 40], 93.0, "No"),
        ];
        head.to_string() + &words.concat()
    }

    #[test]
    fn each_word_has_its_place_and_its_line() {
        let w = words_of(&table(), [1000, 500]);
        assert_eq!(
            w.iter().map(|w| (w.text.as_str(), w.line, w.part)).collect::<Vec<_>>(),
            [("Lake", 0, 0), ("Trail", 0, 0), ("2.4", 1, 0), ("No", 2, 1)]
        );
        assert_eq!(w[0].at, [0.1, 0.1, 0.18, 0.18], "without the margin");
        assert_eq!(w[1].at, [0.2, 0.1, 0.29, 0.18], "as high as its line");
        assert_eq!(text_of(&w), "Lake Trail\n2.4\n\nNo");
        assert_eq!(text_of(&w[1..3]), "Trail\n2.4");
        assert!(words_of("", [10, 10]).is_empty() && words_of("5\t1\tx\n5\n\n", [10, 10]).is_empty());
    }

    #[test]
    fn a_line_that_runs_uphill_keeps_the_words_own_places() {
        let t = row([1, 1, 1], [0, 100, 90, 20], 90.0, "up") + &row([1, 1, 1], [100, 60, 90, 20], 90.0, "hill");
        let w = words_of(&t, [200, 200]);
        assert_eq!((w[0].at[1], w[1].at[1]), (0.5, 0.3));
    }

    #[test]
    fn chinese_and_japanese_have_no_blanks() {
        let t = ["東京", "タワー", "is", "high"].map(|w| row([1, 1, 1], [0, 0, 9, 9], 90.0, w)).concat();
        assert_eq!(text_of(&words_of(&t, [100, 100])), "東京タワー is high");
    }

    #[test]
    fn a_picture_is_read_at_two_sizes() {
        let at = |w, h| sizes(&GrayImage::new(w, h)).into_iter().map(|by| (by * 100.0).round() / 100.0).collect::<Vec<_>>();
        assert_eq!(at(400, 300), [3.0], "a small one once, three times as large");
        assert_eq!(at(1920, 1080), [1.2, 3.0]);
        assert_eq!(at(3440, 1440), [0.78, 3.0]);
        assert_eq!(at(5120, 2880), [0.45, 1.75], "a large screen");
        let photo = |w, h| GrayImage::from_fn(w, h, |x, y| Luma([(x * 3 + y) as u8]));
        let by: Vec<_> = sizes(&photo(4000, 3000)).into_iter().map(|by| (by * 100.0).round() / 100.0).collect();
        assert_eq!(by, [0.5, 1.0], "a photo is not enlarged");
        // the quick one of a large screenshot does not end the good one
        assert!(drawn(&GrayImage::new(5120, 2880)) && !drawn(&photo(4000, 3000)));
        assert_eq!([(0.45, true), (1.2, true), (0.5, false)].map(|(by, drawn)| ends_the_other(by, drawn)), [false, true, true]);
    }

    /// Letters are what matters, so it is compared where there is something to see: bars of all widths.
    #[test]
    fn the_new_size_is_what_the_image_library_makes_of_it() {
        let img = GrayImage::from_fn(97, 61, |x, y| Luma([if (x * x / 40 + y / 5) % 3 == 0 { 20 } else { 235 }]));
        for by in [0.31, 0.78, 1.0, 1.7, 3.0] {
            let ours = sized(&img, by, 255, &|| true).unwrap();
            let (w, h) = (ours.width() - 2 * MARGIN, ours.height() - 2 * MARGIN);
            let theirs = image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3);
            for (x, y, p) in theirs.enumerate_pixels() {
                let off = p.0[0].abs_diff(ours.get_pixel(x + MARGIN, y + MARGIN).0[0]);
                assert!(off <= 2, "{by}: {off} at {x}, {y}");
            }
        }
        assert!(sized(&img, 3.0, 255, &|| false).is_none());
        assert_eq!(sized(&GrayImage::new(0, 0), 3.0, 255, &|| true).unwrap().width(), 1 + 2 * MARGIN);
    }

    #[test]
    fn of_a_very_large_picture_several_pixels_become_one() {
        let px = |v: u8| [v, v, v, 255];
        let all: Vec<u8> = (0..5 * 3).flat_map(|i| px(if i % 5 < 2 { 100 } else { 200 })).collect();
        let gray = gray_of_rgba(&all, 5, 3, 6);
        assert_eq!((gray.width(), gray.height(), gray.into_raw()), (3, 2, vec![100, 200, 200, 100, 200, 200]));
        assert_eq!(gray_of_rgba(&all, 5, 3, 15).width(), 5);
    }

    /// A stand-in for the box: SCRIPT runs in its place.
    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn what_goes_wrong_in_the_box_stays_there() {
        let img = || GrayImage::new(20, 20);
        let since = Instant::now();
        let err = run(sh("cat > /dev/null; exec yes"), img(), &mut |_| true).unwrap_err();
        assert!(err.contains("more text"), "{err}");
        // one that closes its output and stays, and one that says much about its errors
        let err = run(sh("cat > /dev/null; exec >&- ; exec sleep 60"), img(), &mut |t| t < Duration::from_millis(300)).unwrap_err();
        assert_eq!(err, TOO_LONG);
        let err = run(sh("cat > /dev/null; head -c 300000 /dev/zero | tr '\\0' 'x\\n' >&2; exit 3"), img(), &mut |_| true).unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(run(sh("cat > /dev/null; echo good"), img(), &mut |_| true).unwrap(), "good\n");
        assert!(since.elapsed() < Duration::from_secs(20), "{:?}", since.elapsed());
    }

    #[test]
    fn what_is_not_wanted_any_more_is_not_begun() {
        let begun = std::env::temp_dir().join(format!("yggdrasil-words-begun-{}", std::process::id()));
        assert!(run(sh(&format!("touch '{}'", begun.display())), GrayImage::new(2, 2), &mut |_| false).is_err());
        assert!(!begun.exists());
        let since = Instant::now();
        assert!(find(GrayImage::new(3440, 1440), "eng", &|| false).is_err());
        assert!(since.elapsed() < Duration::from_secs(1));
    }

    /// With the real box: nothing can be written in it, and its limits hold.
    #[test]
    fn the_box_has_nothing_to_write_to() {
        let real = boxed("eng", true);
        let args: Vec<_> = real.get_args().map(|a| a.to_owned()).collect();
        let until = args.iter().position(|a| a == "tesseract").unwrap();
        let mut c = Command::new("bwrap");
        let script =
            "for f in /x /dev/x /dev/shm/x /usr/x; do (echo a > $f) 2>/dev/null && echo $f; done; echo b > /dev/null; ulimit -v; ulimit -f";
        let out = c.args(&args[..until]).args(["sh", "-c", script]).output();
        match out {
            Ok(out) if out.status.success() => assert_eq!(String::from_utf8_lossy(&out.stdout), "4194304\n0\n"),
            other => eprintln!("skipped: no box can be made here: {other:?}"),
        }
    }

    #[test]
    fn what_has_more_sure_letters_is_kept() {
        let words = |sure: f32, text: &str| words_of(&row([1, 1, 1], [0, 0, 9, 9], sure, text), [100, 100]);
        let one = |all| best(all).map(|w| w[0].text.clone());
        assert_eq!(one(vec![Ok(words(90.0, "few")), Ok(words(90.0, "longer"))]).unwrap(), "longer");
        assert_eq!(one(vec![Ok(words(90.0, "few")), Ok(words(30.0, "longer"))]).unwrap(), "few");
        assert_eq!(one(vec![Err("no".into()), Ok(words(90.0, "few"))]).unwrap(), "few");
        assert_eq!(one(vec![Ok(words(90.0, "few")), Err("no".into())]).unwrap(), "few");
        assert_eq!(best(vec![Err("a".into()), Err("no".into())]), Err("no".into()));
        for all in [vec![Ok(vec![]), Ok(words(55.0, "Exit"))], vec![Ok(words(55.0, "Exit")), Ok(vec![])]] {
            assert_eq!(one(all).unwrap(), "Exit", "unsure is better than nothing");
        }
        assert_eq!(best(vec![Ok(vec![]), Ok(words(25.0, "a"))]), Ok(vec![]), "a speck is not");
    }

    #[test]
    fn what_is_see_through_does_not_hide_the_letters() {
        // black letters on nothing get a white ground, white ones a black one
        let (none, black, white) = ([0, 0, 0, 0], [0, 0, 0, 255], [255, 255, 255, 255]);
        let gray = |p: [[u8; 4]; 3]| gray_of_rgba(&p.concat(), 3, 1, u64::MAX).into_raw();
        assert_eq!(gray([none, black, none]), [255, 0, 255]);
        assert_eq!(gray([none, white, none]), [0, 255, 0]);
        assert_eq!(gray([white, black, white]), [255, 0, 255], "a solid one stays as it is");
    }

    #[test]
    fn the_text_is_tidied_but_nothing_is_left_out() {
        assert_eq!(tidy("fn main() { \n}\n\n\n\nEnd  \n\x0c"), "fn main() {\n}\n\nEnd");
        assert_eq!(tidy(" \n\n\x0c"), "");
    }

    /// With the real tesseract, where it is installed: words of one of our own screenshots.
    #[test]
    fn a_picture_of_a_program_is_read() {
        let Some(langs) = ready().filter(|_| Command::new("bwrap").arg("--version").output().is_ok()) else {
            eprintln!("skipped: tesseract or bubblewrap is not installed");
            return;
        };
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/screenshots/settings-about.png");
        let img = image::open(file).unwrap().crop_imm(720, 420, 760, 480).to_rgba8();
        let gray = gray_of_rgba(&img, img.width(), img.height(), u64::MAX);
        let text = read(prepared(gray.clone(), 1.0), &langs, &mut || ()).unwrap();
        let found = find(gray, &langs, &|| true).unwrap();
        let memory = found.iter().find(|w| w.text == "Memory").expect("with its place");
        assert!(memory.at[2] < 0.4 && memory.at[0] < memory.at[2] && memory.at[1] < memory.at[3], "{memory:?}");
        for words in ["Processor", "Memory", "Graphics", "Kernel", "Report a problem"] {
            assert!(text.contains(words), "{words} in:\n{text}");
        }
    }
}
