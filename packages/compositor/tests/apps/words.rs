//! Text from the screen (YGG-61): `yggdrasil-shot --text` on the frozen screen, from the choice to the clipboard. grim is the real
//! one; bwrap (which would run tesseract in its box), tesseract, wl-copy, notify-send and agora are stand-ins that write down what
//! they were given. What tesseract makes of a picture is tested in packages/lock/src/words.rs, where it is installed.

use super::*;

/// What tesseract "read": to be tidied, and with letters that are markup in a notification.
const READ: &str = "Fish & <b>chips</b>  \n\n\n\nMenu\n\x0c";

/// A screen of 800x600 with one of the tools that freeze it, and stand-ins for what it runs.
pub struct Desk {
    pub comp: Compositor,
    tool: PathBuf,
    way: &'static str,
    dir: PathBuf,
    path: String,
}

impl Desk {
    /// `languages` as tesseract lists them, and `text` as what it reads.
    fn new(languages: &str, text: &str) -> Option<Desk> {
        Desk::with("YGGDRASIL_TEST_SHOT_TOOL", "--text", languages, text)
    }

    /// The tool that `variable` names, started with `way`.
    pub fn with(variable: &str, way: &'static str, languages: &str, text: &str) -> Option<Desk> {
        let tool = program(variable)?;
        let comp = Compositor::start(&["--size", "800x600"]);
        let dir = comp.dir.join("tools");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("text"), text).unwrap();
        let d = dir.display();
        for (name, script) in [
            ("tesseract", format!("printf 'List of available languages (9):\\n{languages}'")),
            ("bwrap", format!("printf '%s\\n' \"$*\" > {d}/box; cat > {d}/picture; cat {d}/text")),
            // (the text comes as an argument after `--` or through its input)
            (
                "wl-copy",
                format!("if [ \"$1\" = -- ]; then printf %s \"$2\"; else cat; fi > {d}/copied.part; mv {d}/copied.part {d}/copied"),
            ),
            ("notify-send", format!("printf '%s|' \"$@\" >> {d}/said; echo >> {d}/said; [ -f {d}/answer ] && cat {d}/answer || echo 7")),
            ("agora", format!("echo \"$AGORA_PAGE\" > {d}/agora.part; mv {d}/agora.part {d}/shown")),
        ] {
            write_script(&dir.join(name), &format!("#!/bin/sh\n{script}\n"));
        }
        let path = format!("{d}:/usr/bin");
        Some(Desk { comp, tool, way, dir, path })
    }

    fn start(&self, env: &[(&str, &str)]) -> App {
        App::start_with(&self.comp, &self.tool, None, &[&[("PATH", self.path.as_str())], env].concat(), &[self.way])
    }

    /// The tool with the frozen screen in sight.
    pub fn choosing(&self) -> App {
        self.choosing_on(&[])
    }

    /// The same, with more variables for the tool.
    pub fn choosing_on(&self, env: &[(&str, &str)]) -> App {
        let name = self.tool.file_name().unwrap().to_str().unwrap();
        let mut app = self.start(env);
        wait_for(&self.comp, &mut app, 20, "the frozen screen", |c| layer(&c.layers(), name).is_some_and(|l| l.size.0 > 0));
        app
    }

    fn file(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(name)).ok()
    }

    /// Waits for what a stand-in writes down, and takes it away.
    pub fn given(&self, name: &str) -> String {
        self.comp.wait(10, name, |_| self.dir.join(name).exists());
        let text = self.words(name);
        std::fs::remove_file(self.dir.join(name)).unwrap();
        text
    }

    pub fn words(&self, name: &str) -> String {
        self.file(name).map(|b| String::from_utf8(b).unwrap()).unwrap_or_default()
    }

    /// The size of the picture tesseract was given, and a point of it.
    pub fn picture(&self) -> ((usize, usize), impl Fn(usize, usize) -> u8) {
        let data = self.file("picture").expect("a picture for tesseract");
        let head: Vec<&[u8]> = data.splitn(4, |b| *b == b'\n').collect();
        assert_eq!((head[0], head[2]), (&b"P5"[..], &b"255"[..]), "a gray picture");
        let size: Vec<usize> = std::str::from_utf8(head[1]).unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
        let (w, gray) = (size[0], head[3].to_vec());
        assert_eq!(gray.len(), w * size[1]);
        ((w, size[1]), move |x, y| gray[y * w + x])
    }
}

#[test]
fn the_words_in_an_area_are_copied() {
    let _l = limit(90, "text from the screen");
    let Some(d) = Desk::new("osd\\ndeu\\neng\\n", READ) else { return };
    let mut app = d.choosing();
    for line in ["pointer 100 100", "press", "pointer 300 160", "release"] {
        d.comp.must(line);
    }
    assert_eq!(app.wait_exit(20), Some(0), "{}", app.log());
    assert_eq!(d.words("copied"), "Fish & <b>chips</b>\n\nMenu");
    let said = d.words("said");
    assert!(said.contains("|Text copied|Fish &amp; &lt;b&gt;chips&lt;/b&gt; Menu|"), "{said}");
    // three times its size with 30 around it, and light: the empty screen is dark
    let ((w, h), at) = d.picture();
    assert_eq!((w, h), (200 * 3 + 60, 60 * 3 + 60));
    assert!(at(w / 2, h / 2) > 127, "{}", at(w / 2, h / 2));
    // the box: no network, nothing of the person's, nothing to write to; English first (LANG is C.UTF-8), osd is no language
    let sealed = d.words("box");
    assert!(sealed.contains("--unshare-all") && sealed.contains("--clearenv") && sealed.trim_end().ends_with("-l eng+deu"), "{sealed}");
    assert!(!sealed.contains("--share-net") && !sealed.contains("--bind ") && !sealed.contains("home"), "{sealed}");
    // no picture is kept, as a screenshot would be
    assert!(!d.comp.dir.join("home/Pictures").exists());
}

#[test]
fn a_click_takes_the_window_and_a_picture_without_words_says_so() {
    let _l = limit(90, "text from a window");
    let Some(d) = Desk::new("eng\\n", " \n\x0c") else { return };
    let mut c = Client::connect(&d.comp.wayland);
    let w = c.window("letters", "Letters");
    c.draw(&w, (240, 100), 0xffffffff);
    d.comp.wait(10, "the window", |x| x.window("letters").is_some_and(|w| w.rect().2 > 0));
    let (x, y, ww, wh) = d.comp.window("letters").unwrap().rect();
    let mut app = d.choosing();
    d.comp.must(&format!("pointer {} {}", x + ww / 2, y + wh / 2));
    d.comp.must("click");
    assert_eq!(app.wait_exit(20), Some(0), "{}", app.log());
    let ((pw, ph), at) = d.picture();
    assert_eq!((pw as i32, ph as i32), (ww * 3 + 60, wh * 3 + 60), "the window alone");
    assert!(at(pw / 2, ph / 2) > 250, "white stays white");
    assert!(d.words("said").contains("|No text found|"), "{}", d.words("said"));
    assert!(d.file("copied").is_none(), "the clipboard keeps what it had");
}

#[test]
fn escape_reads_nothing_and_without_tesseract_agora_is_offered() {
    let _l = limit(90, "nothing read");
    let Some(d) = Desk::new("eng\\n", READ) else { return };
    let mut app = d.choosing();
    d.comp.must("key Escape");
    assert_eq!(app.wait_exit(20), Some(0), "{}", app.log());
    assert_eq!((d.file("picture"), d.file("copied"), d.file("said")), (None, None, None));
    // a tesseract without a language: nothing is frozen, and the notification's button opens Agora at its page
    write_script(&d.dir.join("tesseract"), "#!/bin/sh\necho 'List of available languages (1):'\necho osd\n");
    std::fs::write(d.dir.join("answer"), "get\n").unwrap();
    let mut app = d.start(&[]);
    assert_eq!(app.wait_exit(20), Some(1), "{}", app.log());
    assert!(d.words("said").contains("|get=Show in Agora|Text recognition is not installed|"), "{}", d.words("said"));
    d.comp.wait(10, "Agora", |_| d.file("shown").is_some());
    assert_eq!(d.words("shown"), "detail:text-recognition\n");
    assert_eq!((d.file("picture"), d.file("copied")), (None, None));
}
