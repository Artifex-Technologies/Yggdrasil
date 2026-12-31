//! `yggdrasil-shot --text`: the words in the chosen part of the frozen picture, read by tesseract and copied.
//!
//! The picture never becomes a file: its part goes to tesseract through a pipe, and tesseract runs in a box (bubblewrap) that has
//! the system's programs to read, no network, no home and nothing to write to. What is on a screen can come from anyone.
//!
//! Letters on a screen are small for tesseract, which was made for scanned paper. Measured on pictures of our own programs, dark
//! and light: three times the size reads nearly everything (at the plain size it lost whole lines), more brings nothing.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

use image::{imageops, GrayImage, Luma};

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
/// A whole 3440x1440 screen took 4 s with one language and 7 s with three.
const LONGEST: Duration = Duration::from_secs(90);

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
    let out = Command::new("tesseract").arg("--list-langs").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty());
    languages(&String::from_utf8_lossy(&out.stdout), &locale.unwrap_or_default())
}

/// A part of a screen (`bgra`, `w` x `h` pixels, on a screen that shows `scale` pixels for each unit) as tesseract reads it best:
/// gray, dark letters on a light ground, enlarged, with some room around it.
pub fn prepared(bgra: &[u8], w: u32, h: u32, scale: f64) -> GrayImage {
    let gray = |p: &[u8; 4]| ((p[2] as u32 * 299 + p[1] as u32 * 587 + p[0] as u32 * 114) / 1000) as u8;
    let mut img = GrayImage::from_raw(w, h, bgra.as_chunks::<4>().0.iter().map(gray).collect()).unwrap_or_default();
    let mut count = [0usize; 256];
    img.pixels().for_each(|p| count[p.0[0] as usize] += 1);
    let half = img.len() / 2;
    let mut ground = count
        .iter()
        .scan(0, |sum, n| {
            *sum += n;
            Some(*sum)
        })
        .position(|sum| sum > half)
        .unwrap_or(255) as u8;
    if ground < 128 {
        imageops::invert(&mut img);
        ground = 255 - ground;
    }
    let (fw, fh) = (w.max(1) as f64, h.max(1) as f64);
    let by = (LARGER / scale.max(1.0)).max(1.0).min((MOST_PIXELS / (fw * fh)).sqrt()).min(LONGEST_SIDE / fw.max(fh));
    let size = |v: f64| ((v * by).round() as u32).max(1);
    let img = imageops::resize(&img, size(fw), size(fh), imageops::FilterType::Lanczos3);
    let mut out = GrayImage::from_pixel(img.width() + 2 * MARGIN, img.height() + 2 * MARGIN, Luma([ground]));
    imageops::replace(&mut out, &img, MARGIN as i64, MARGIN as i64);
    out
}

/// tesseract in its box, reading a picture from its input and writing the text to its output.
fn boxed(languages: &str) -> Command {
    let mut c = Command::new("bwrap");
    c.args(["--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib"]);
    c.args(["--symlink", "usr/lib", "/lib64", "--ro-bind-try", "/etc/ld.so.cache", "/etc/ld.so.cache", "--dev", "/dev"]);
    c.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--setenv", "PATH", "/usr/bin"]);
    // (one thread: more made nothing faster)
    c.args(["--setenv", "OMP_THREAD_LIMIT", "1", "--"]);
    c.args(["tesseract", "stdin", "stdout", "--dpi", "300", "--psm", "3", "-l", languages]);
    c
}

/// The text in the picture. `slow` is called once when it takes a moment.
pub fn read(img: &GrayImage, languages: &str, slow: &mut dyn FnMut()) -> Result<String, String> {
    let mut c = boxed(languages);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("bwrap could not be started: {e}"))?;
    let (mut to, mut from, mut err) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let mut pgm = format!("P5\n{} {}\n255\n", img.width(), img.height()).into_bytes();
    pgm.extend_from_slice(img);
    std::thread::spawn(move || to.write_all(&pgm));
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let mut text = vec![];
        let _ = from.read_to_end(&mut text);
        let _ = tell.send(text);
    });
    let said = std::thread::spawn(move || {
        let mut text = vec![];
        let _ = err.read_to_end(&mut text);
        String::from_utf8_lossy(&text).trim().lines().last().unwrap_or_default().to_string()
    });
    let mut text = told.recv_timeout(SOON);
    if text == Err(RecvTimeoutError::Timeout) {
        slow();
        text = told.recv_timeout(LONGEST);
    }
    let Ok(text) = text else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("it took too long".into());
    };
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(said.join().ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("tesseract ended with {status}")));
    }
    Ok(tidy(&String::from_utf8_lossy(&text)))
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

/// The text's beginning for the notification, whose body is markup.
pub fn beginning(text: &str) -> String {
    const MOST: usize = 140;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = line.chars().take(MOST).collect();
    if short.len() < line.len() {
        short = format!("{}…", short.trim_end());
    }
    short.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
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
            let img = prepared(&part(60, 30, ground, bar), 60, 30, 1.0);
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
            let img = prepared(&vec![255; (w * h * 4) as usize], w, h, scale);
            (img.width() - 60, img.height() - 60)
        };
        assert_eq!(size(100, 40, 1.0), (300, 120));
        assert_eq!(size(100, 40, 1.5), (200, 80), "on a screen at 150 %");
        assert_eq!(size(100, 40, 4.0), (100, 40), "never smaller than it is");
        assert_eq!(size(16_000, 2, 1.0), (32_000, 4), "tesseract refuses a longer side");
        assert_eq!(size(1, 1, 1.0), (3, 3));
    }

    #[test]
    fn the_text_is_tidied_but_nothing_is_left_out() {
        assert_eq!(tidy("fn main() { \n}\n\n\n\nEnd  \n\x0c"), "fn main() {\n}\n\nEnd");
        assert_eq!(tidy(" \n\n\x0c"), "");
    }

    #[test]
    fn the_notification_shows_the_beginning_as_plain_text() {
        assert_eq!(beginning("a <b>\nc & d"), "a &lt;b&gt; c &amp; d");
        let long = beginning(&"word ".repeat(60));
        assert!(long.ends_with("word…") || long.ends_with("wor…"), "{long}");
        assert!(long.chars().count() <= 141);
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
        let bgra: Vec<u8> = img.pixels().flat_map(|p| [p.0[2], p.0[1], p.0[0], 255]).collect();
        let text = read(&prepared(&bgra, img.width(), img.height(), 1.0), &langs, &mut || ()).unwrap();
        for words in ["Processor", "Memory", "Graphics", "Kernel", "Report a problem"] {
            assert!(text.contains(words), "{words} in:\n{text}");
        }
    }
}
