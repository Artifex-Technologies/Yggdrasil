//! The window with real pictures in a folder of the test's own, read by the program itself: what is told to a screen reader, and what the
//! keys, the buttons and the pointer do.

use eframe::egui::{self, accesskit, pos2, vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use yggdrasil_pictures::window::App;

const EXE: &str = env!("CARGO_BIN_EXE_yggdrasil-pictures");

struct Window {
    dir: PathBuf,
    ctx: egui::Context,
    app: App,
    time: f64,
    size: egui::Vec2,
    tree: Vec<(accesskit::Role, String, Option<Rect>)>,
    title: String,
    /// After how long the last frame wants the next one.
    again: Duration,
    copied: Arc<Mutex<Vec<String>>>,
}

/// A folder with these pictures: a name, and how large.
fn folder(name: &str, pictures: &[(&str, u32, u32)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("yggdrasil-pictures-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (name, w, h) in pictures {
        image::RgbImage::from_pixel(*w, *h, image::Rgb([200, 30, 60])).save(d.join(name)).unwrap();
    }
    d
}

impl Window {
    fn open(dir: PathBuf, file: Option<&str>) -> Window {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let app = App::new(EXE.into(), file.map(|f| dir.join(f)), &ctx);
        Window {
            dir,
            ctx,
            app,
            time: 0.0,
            size: vec2(1000.0, 700.0),
            tree: vec![],
            title: String::new(),
            again: Duration::ZERO,
            copied: Arc::default(),
        }
    }

    fn draw(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.frame(ui));
        out.textures_delta.clear();
        for v in out.viewport_output.values() {
            self.again = v.repaint_delay;
            for c in &v.commands {
                if let egui::ViewportCommand::Title(t) = c {
                    self.title = t.clone();
                }
            }
        }
        if let Some(t) = out.platform_output.accesskit_update {
            let place = |n: &accesskit::Node| {
                n.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
            };
            let words = |n: &accesskit::Node| n.label().or(n.value()).unwrap_or_default().to_string();
            self.tree = t.nodes.iter().map(|(_, n)| (n.role(), words(n), place(n))).collect();
        }
    }

    /// Draws until WHAT is so.
    fn until(&mut self, what: impl Fn(&Window) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            self.draw(vec![]);
            if what(self) {
                return;
            }
            assert!(Instant::now() < end, "{:?}", self.words());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn words(&self) -> Vec<&str> {
        self.tree.iter().map(|(_, w, _)| w.as_str()).filter(|w| !w.is_empty()).collect()
    }

    fn says(&self, what: &str) -> bool {
        self.words().contains(&what)
    }

    fn shows(&mut self, what: &str) {
        self.until(|w| w.tree.iter().any(|(r, s, _)| *r == accesskit::Role::Image && s == what));
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) {
        let k = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.draw(vec![Event::ModifiersChanged(modifiers), k(true)]);
        self.draw(vec![k(false), Event::ModifiersChanged(Modifiers::NONE)]);
        self.draw(vec![]);
    }

    fn tap(&mut self, key: Key) {
        self.press(key, Modifiers::NONE);
    }

    fn click(&mut self, name: &str) {
        let at =
            self.tree.iter().find(|(_, w, _)| w == name).and_then(|n| n.2).unwrap_or_else(|| panic!("{name}: {:?}", self.words())).center();
        let b = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.draw(vec![Event::PointerMoved(at)]);
        self.draw(vec![b(true)]);
        self.draw(vec![b(false)]);
        self.draw(vec![]);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_pictures_of_a_folder_one_after_another() {
    let mut w = Window::open(folder("steps", &[("a.png", 40, 30), ("b.jpg", 2400, 1000), ("c.webp", 50, 50)]), Some("b.jpg"));
    w.shows("b.jpg, 2400 by 1000");
    w.until(|w| w.says("2 of 3"));
    assert_eq!(w.title, "b.jpg - Picture Viewer");
    w.tap(Key::ArrowRight);
    w.shows("c.webp, 50 by 50");
    w.tap(Key::ArrowRight);
    w.shows("a.png, 40 by 30");
    w.tap(Key::ArrowLeft);
    w.shows("c.webp, 50 by 50");
    w.click("Previous picture");
    w.shows("b.jpg, 2400 by 1000");
    w.tap(Key::Home);
    w.shows("a.png, 40 by 30");
    w.tap(Key::End);
    w.shows("c.webp, 50 by 50");
    // every button has a name
    assert!(w.tree.iter().all(|(r, name, _)| *r != accesskit::Role::Button || !name.is_empty()), "{:?}", w.tree);
}

#[test]
fn larger_smaller_and_turned() {
    let mut w = Window::open(folder("size", &[("a.png", 2000, 1000)]), Some("a.png"));
    w.shows("a.png, 2000 by 1000");
    w.draw(vec![]);
    assert!(w.says("50%"), "it is as wide as the window: {:?}", w.words());
    w.tap(Key::Num1);
    assert!(w.says("100%"));
    w.tap(Key::Plus);
    assert!(w.says("125%"));
    w.tap(Key::Num0);
    assert!(w.says("50%"));
    // turned it is as high as the window: 612 points between the bars
    w.click("Rotate right");
    assert!(w.says("31%"), "{:?}", w.words());
    w.press(Key::R, Modifiers::SHIFT);
    assert!(w.says("50%"));
    // the wheel
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 3.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    };
    w.draw(vec![Event::PointerMoved(pos2(300.0, 300.0))]);
    w.draw(vec![wheel]);
    w.until(|w| !w.says("50%"));
}

#[test]
fn one_that_cannot_be_shown_does_not_stop_the_way() {
    let d = folder("bad", &[("a.png", 40, 30), ("c.png", 50, 50)]);
    std::fs::write(d.join("b.png"), "no picture").unwrap();
    let mut w = Window::open(d, Some("a.png"));
    w.shows("a.png, 40 by 30");
    w.until(|w| w.says("1 of 3"));
    w.tap(Key::ArrowRight);
    w.until(|w| w.says("Couldn't open b.png"));
    assert!(w.says("Because this picture format isn't supported."), "{:?}", w.words());
    w.tap(Key::ArrowRight);
    w.shows("c.png, 50 by 50");
}

#[test]
fn nothing_open_says_what_to_do() {
    let mut w = Window::open(folder("none", &[]), None);
    w.draw(vec![]);
    w.draw(vec![]);
    assert!(w.says("No picture is open") && w.says("Open a picture"), "{:?}", w.words());
    // the keys have nothing to do, and do nothing
    for k in [Key::ArrowRight, Key::Home, Key::Plus, Key::R, Key::P, Key::Delete, Key::Num1] {
        w.tap(k);
    }
    assert!(w.says("No picture is open"));
}

#[test]
fn a_moving_one_plays_and_stops() {
    let d = folder("moving", &[]);
    {
        let mut e = image::codecs::gif::GifEncoder::new(std::fs::File::create(d.join("a.gif")).unwrap());
        for shade in [0u8, 120, 240] {
            let img = image::RgbaImage::from_pixel(60, 40, image::Rgba([shade, shade, shade, 255]));
            e.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(50, 1))).unwrap();
        }
    }
    let mut w = Window::open(d, Some("a.gif"));
    w.shows("a.gif, 60 by 40");
    w.draw(vec![]);
    let plays = w.says("Stop");
    w.tap(Key::P);
    assert!(w.says(if plays { "Play" } else { "Stop" }), "{:?}", w.words());
    w.tap(Key::I);
    w.until(|w| w.says("3 frames, 0.1 s") || w.says("3 frames, 0.2 s"));
}

/// To the trash and back, in a home of the test's own: this program is started once more with it.
#[test]
fn to_the_trash_and_back() {
    if std::env::var_os("PICTURES_TEST_HOME").is_none() {
        let home = folder("home", &[]);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "to_the_trash_and_back"])
            .env("PICTURES_TEST_HOME", &home)
            .env("HOME", &home)
            .env("XDG_DATA_HOME", home.join("data"))
            .status()
            .unwrap();
        let _ = std::fs::remove_dir_all(&home);
        assert!(status.success());
        return;
    }
    let home = PathBuf::from(std::env::var_os("PICTURES_TEST_HOME").unwrap());
    let d = home.join("Pictures");
    std::fs::create_dir(&d).unwrap();
    for n in ["a.png", "b.png"] {
        image::RgbImage::new(20, 20).save(d.join(n)).unwrap();
    }
    let mut w = Window::open(d.clone(), Some("a.png"));
    w.shows("a.png, 20 by 20");
    w.until(|w| w.says("1 of 2"));
    w.tap(Key::Delete);
    assert!(!d.join("a.png").exists() && home.join("data/Trash/files/a.png").exists());
    w.shows("b.png, 20 by 20");
    w.press(Key::Z, Modifiers::COMMAND);
    assert!(d.join("a.png").exists() && !home.join("data/Trash/files/a.png").exists());
    w.shows("a.png, 20 by 20");
    // another thing that has its name in the trash by now stays there
    w.tap(Key::Delete);
    let (files, info) = (home.join("data/Trash/files/a.png"), home.join("data/Trash/info/a.png.trashinfo"));
    std::fs::write(&files, "another").unwrap();
    std::fs::write(&info, "[Trash Info]\nPath=/etc/other\nDeletionDate=2026-12-30T01:02:03\n").unwrap();
    w.press(Key::Z, Modifiers::COMMAND);
    assert!(files.exists() && !d.join("a.png").exists());
    assert!(Path::new(&info).exists());
}

#[test]
fn full_screen_shows_the_picture_alone() {
    let mut w = Window::open(folder("full", &[("a.png", 400, 300)]), Some("a.png"));
    w.shows("a.png, 400 by 300");
    w.tap(Key::F);
    assert!(w.says("Leave full screen") && w.says("Next picture"), "{:?}", w.words());
    w.until(|w| !w.says("Next picture"));
    assert!(w.says("a.png, 400 by 300"));
    // the pointer brings the bars back, and they stay while it is on one of them
    w.draw(vec![Event::PointerMoved(pos2(500.0, 690.0))]);
    w.draw(vec![]);
    assert!(w.says("Next picture"));
    w.tap(Key::Escape);
    assert!(w.says("Full screen") && !w.says("Leave full screen"));
}

/// A stand-in for Tesseract: two lines on the left half of a picture that is twice as wide as high. (That the picture is given to it as
/// it is shown: one that stands upright has its words at other places.)
fn reads(img: yggdrasil_words::GrayImage, languages: &str, _: &(dyn Fn() -> bool + Sync)) -> Result<Vec<yggdrasil_words::Word>, String> {
    assert_eq!(languages, "eng");
    let word = |text: &str, x: f32, line: usize| {
        let (top, bottom) = (0.2 + 0.3 * line as f32, 0.4 + 0.3 * line as f32);
        yggdrasil_words::Word { text: text.into(), at: [x, top, x + 0.1, bottom], line, part: 0, sure: 90.0 }
    };
    match img.width().cmp(&img.height()) {
        std::cmp::Ordering::Greater => Ok(vec![word("Lake", 0.1, 0), word("Trail", 0.3, 0), word("2.4", 0.1, 1), word("miles", 0.3, 1)]),
        std::cmp::Ordering::Less => Ok(vec![word("upright", 0.4, 0)]),
        std::cmp::Ordering::Equal => Ok(vec![]),
    }
}

impl Window {
    fn with_reader(mut self) -> Window {
        let to = self.copied.clone();
        let copy = move |text: &str| {
            to.lock().unwrap().push(text.into());
            Ok(())
        };
        self.app.reader = Some(yggdrasil_pictures::text::Reader { languages: "eng".into(), find: reads, copy: Arc::new(copy) });
        self
    }

    fn copied(&mut self) -> String {
        self.press(Key::C, Modifiers::COMMAND);
        self.came()
    }

    fn came(&mut self) -> String {
        self.until(|w| !w.copied.lock().unwrap().is_empty() && w.says("Text copied"));
        self.copied.lock().unwrap().pop().unwrap()
    }

    /// Presses at FROM, goes to TO in three steps, and lets go.
    fn pull(&mut self, from: Pos2, to: Pos2) {
        let b = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.draw(vec![Event::PointerMoved(from)]);
        self.draw(vec![b(from, true)]);
        for i in 1..=3 {
            self.draw(vec![Event::PointerMoved(from + (to - from) * (i as f32 / 3.0))]);
        }
        self.draw(vec![b(to, false)]);
        self.draw(vec![]);
    }

    fn said(&self, begins: &str) -> bool {
        self.words().iter().any(|w| w.starts_with(begins))
    }
}

#[test]
fn the_words_in_a_picture_are_chosen_and_copied() {
    let mut w = Window::open(folder("text", &[("a.png", 1000, 500), ("b.png", 50, 50)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.tap(Key::T);
    w.until(|w| w.says("4 words: Lake Trail\n2.4 miles"));
    assert_eq!(w.copied(), "Lake Trail\n2.4 miles", "nothing chosen: all of it");
    // the picture is 1000 points wide and 500 high, in the middle of the 612 between the bars
    let at = |x: f32, y: f32| pos2(x * 1000.0, 350.0 - 250.0 + y * 500.0);
    w.pull(at(0.35, 0.3), at(0.15, 0.6));
    assert_eq!(w.copied(), "Trail\n2.4");
    assert!(w.said("2 of 4 words"), "{:?}", w.words());
    // beside the words the picture is held, and a click there chooses nothing
    w.pull(at(0.15, 0.3), at(0.9, 0.31));
    assert_eq!(w.copied(), "Lake Trail", "the nearest word of the line, however far");
    w.pull(at(0.8, 0.3), at(0.8, 0.3));
    assert!(w.said("4 words"));
    w.click("Copy all");
    assert_eq!(w.came(), "Lake Trail\n2.4 miles");
    // Ctrl+A, and the way back: first the words go, then nothing is left to leave
    w.press(Key::A, Modifiers::COMMAND);
    assert!(w.said("4 of 4 words"));
    w.tap(Key::Escape);
    assert!(!w.said("4 of 4 words") && w.says("Find text"));
    // on the next picture there are none, and it says so
    w.tap(Key::ArrowRight);
    w.shows("b.png, 50 by 50");
    w.tap(Key::T);
    w.until(|w| w.says("No text was found in this picture"));
}

#[test]
fn words_are_chosen_with_the_keyboard_alone() {
    let mut w = Window::open(folder("keys", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.tap(Key::T);
    w.until(|w| w.said("4 words"));
    w.press(Key::ArrowRight, Modifiers::SHIFT);
    assert_eq!(w.copied(), "Lake");
    w.press(Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(w.copied(), "Lake Trail\n2.4");
    w.press(Key::ArrowRight, Modifiers::SHIFT);
    assert_eq!(w.copied(), "Lake Trail\n2.4 miles");
    w.press(Key::ArrowUp, Modifiers::SHIFT);
    assert_eq!(w.copied(), "Lake Trail");
    w.press(Key::ArrowUp, Modifiers::SHIFT);
    w.press(Key::ArrowLeft, Modifiers::SHIFT);
    assert_eq!(w.copied(), "Lake", "it ends at the first");
}

#[test]
fn a_turned_picture_is_read_as_it_is_shown() {
    let mut w = Window::open(folder("turned", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.click("Rotate right");
    w.tap(Key::T);
    w.until(|w| w.said("1 word: upright"));
    // it stands 612 points high and 306 wide in the middle; the word is at 0.4 to 0.5 across and 0.2 to 0.4 down
    let (x, y) = (500.0 - 153.0 + 0.45 * 306.0, 44.0 + 0.3 * 612.0);
    w.pull(pos2(x, y), pos2(x, y));
    assert!(w.said("1 of 1 words"), "{:?}", w.words());
    // turned back, the word is where it was in the picture: at the left, half way down
    w.press(Key::R, Modifiers::SHIFT);
    w.pull(pos2(900.0, 350.0), pos2(900.0, 350.0));
    assert!(w.said("1 word"));
    w.pull(pos2(300.0, 100.0 + 0.55 * 500.0), pos2(300.0, 100.0 + 0.55 * 500.0));
    assert!(w.said("1 of 1 words"), "{:?}", w.words());
}

#[test]
fn without_a_reader_nothing_offers_it() {
    let mut w = Window::open(folder("no-reader", &[("a.png", 1000, 500)]), Some("a.png"));
    w.shows("a.png, 1000 by 500");
    assert!(!w.says("Find text"));
    w.tap(Key::T);
    assert!(w.says("Text recognition isn't installed. You can get it in Agora."), "{:?}", w.words());
}

#[test]
fn nothing_lies_over_another_in_the_smallest_window() {
    let mut w = Window::open(folder("small", &[("a.png", 1000, 500), ("b.png", 50, 50)]), Some("a.png")).with_reader();
    w.size = yggdrasil_pictures::window::SIZES.least.into();
    w.shows("a.png, 1000 by 500");
    w.tap(Key::T);
    w.until(|w| w.said("4 words"));
    let buttons: Vec<_> = w.tree.iter().filter(|n| n.0 == accesskit::Role::Button).map(|n| (n.1.clone(), n.2.unwrap())).collect();
    assert!(buttons.len() > 12, "{buttons:?}");
    for (i, (name, at)) in buttons.iter().enumerate() {
        assert!(Rect::from_min_size(Pos2::ZERO, w.size).contains_rect(*at), "{name} {at:?}");
        for (other, there) in &buttons[i + 1..] {
            assert!(!at.shrink(1.0).intersects(there.shrink(1.0)), "{name} {at:?} lies over {other} {there:?}");
        }
    }
}

/// How many lines say that so many words are there, whatever is chosen.
fn with_words(w: &Window, n: usize) -> bool {
    w.said(&format!("{n} word")) || w.said(&format!("Text found: {n} word"))
}

#[test]
fn words_belong_to_the_picture_that_is_shown() {
    // (the third one is not read ahead; it is upright, and has one word)
    let all = [("a.png", 1000, 500), ("b.png", 50, 50), ("c.png", 3000, 4000)];
    let mut w = Window::open(folder("belong", &all), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.until(|w| w.says("1 of 3"));
    w.press(Key::End, Modifiers::NONE);
    w.press(Key::T, Modifiers::NONE);
    w.until(|w| {
        assert!(!with_words(w, 4), "those of the first picture: {:?}", w.words());
        w.said("1 word: upright")
    });
    assert!(w.says("c.png, 3000 by 4000"));
    // asked for and taken back before it is there
    w.tap(Key::Home);
    w.tap(Key::T);
    w.tap(Key::T);
    w.shows("a.png, 1000 by 500");
    for _ in 0..30 {
        w.draw(vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!with_words(&w, 4) && w.says("Find text"), "{:?}", w.words());
}

#[test]
fn asked_before_it_is_known_whether_it_can_be_read() {
    let mut w = Window::open(folder("early", &[("a.png", 300, 200)]), Some("a.png"));
    w.app.look_for_reader(&w.ctx);
    w.tap(Key::T);
    assert!(!w.said("Text recognition isn't") || yggdrasil_words::ready().is_none());
    // (on a computer with Tesseract the empty picture is read)
    w.until(|w| w.said("Text recognition isn't installed") || w.said("No text was found"));
}

#[test]
fn in_full_screen_the_words_rest_and_nothing_lies_under_a_bar() {
    let mut w = Window::open(folder("rest", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.tap(Key::F);
    w.draw(vec![Event::PointerMoved(pos2(500.0, 350.0))]);
    w.tap(Key::T);
    w.until(|w| w.said("4 words"));
    let at = |w: &Window, name: &str| w.tree.iter().find(|n| n.1.starts_with(name)).and_then(|n| n.2).unwrap();
    assert!(at(&w, "Copy all").top() >= 44.0 && at(&w, "Leave full screen").bottom() <= 44.0);
    assert_eq!(w.copied(), "Lake Trail\n2.4 miles");
    assert!(at(&w, "Text copied").bottom() <= 700.0 - 44.0);
    // (the line goes after 4 s; then no frame asks for another one)
    std::thread::sleep(Duration::from_millis(4100));
    (0..4).for_each(|_| w.draw(vec![]));
    assert!(w.again > Duration::from_secs(60), "{:?}", w.again);
    assert!(w.said("4 words") && w.says("Leave full screen"));
}

#[test]
fn two_fingers_leave_the_choice_alone() {
    let mut w = Window::open(folder("pinch", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.tap(Key::T);
    w.until(|w| w.said("4 words"));
    w.press(Key::A, Modifiers::COMMAND);
    let touch = |id: u64, phase, pos| Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(id), phase, pos, force: None };
    let b = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    // the first finger on "Trail" (it is the pointer too), and a little way with it alone
    let at = pos2(350.0, 250.0);
    w.draw(vec![touch(1, egui::TouchPhase::Start, at), Event::PointerMoved(at), b(at, true)]);
    let on = at - vec2(30.0, 0.0);
    w.draw(vec![touch(1, egui::TouchPhase::Move, on), Event::PointerMoved(on)]);
    w.draw(vec![touch(2, egui::TouchPhase::Start, at + vec2(200.0, 0.0))]);
    for i in 1..8 {
        let (one, two) = (on - vec2(12.0 * i as f32, 0.0), at + vec2(200.0 + 12.0 * i as f32, 0.0));
        w.draw(vec![touch(1, egui::TouchPhase::Move, one), Event::PointerMoved(one), touch(2, egui::TouchPhase::Move, two)]);
    }
    assert!(w.said("4 of 4 words"), "{:?}", w.words());
    let end = on - vec2(84.0, 0.0);
    w.draw(vec![touch(2, egui::TouchPhase::End, at + vec2(284.0, 0.0))]);
    w.draw(vec![touch(1, egui::TouchPhase::End, end), b(end, false), Event::PointerGone]);
    w.draw(vec![]);
    assert!(w.said("4 of 4 words"), "{:?}", w.words());
    assert!(!w.says("100%") && w.words().iter().any(|t| t.ends_with('%')), "it is larger now: {:?}", w.words());
}

#[test]
fn escape_closes_the_menu_and_keeps_the_words() {
    let mut w = Window::open(folder("menu", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.tap(Key::T);
    w.until(|w| w.said("4 words"));
    w.press(Key::ArrowRight, Modifiers::SHIFT);
    let pos = pos2(600.0, 400.0);
    let b = |pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    w.draw(vec![Event::PointerMoved(pos)]);
    w.draw(vec![b(true)]);
    w.draw(vec![b(false)]);
    w.draw(vec![]);
    assert!(w.said("Copy selected text"), "{:?}", w.words());
    w.tap(Key::Escape);
    assert!(!w.said("Copy selected text") && w.said("1 of 4 words: Lake"), "{:?}", w.words());
    w.tap(Key::Escape);
    assert!(!w.said("1 of 4 words"));
}

#[test]
fn a_held_key_does_not_switch_to_and_fro() {
    let mut w = Window::open(folder("held", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    let k = |repeat| Event::Key { key: Key::T, physical_key: None, pressed: true, repeat, modifiers: Modifiers::NONE };
    w.draw(vec![k(false)]);
    for _ in 0..5 {
        w.draw(vec![k(true)]);
        assert!(w.says("Hide text"), "{:?}", w.words());
    }
    w.until(|w| w.said("4 words"));
}

#[test]
fn enter_on_the_picture_keeps_what_is_chosen() {
    let mut w = Window::open(folder("enter", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.shows("a.png, 1000 by 500");
    w.tap(Key::T);
    w.until(|w| w.says("Text found: 4 words"));
    w.press(Key::ArrowRight, Modifiers::SHIFT);
    assert!(w.says("Lake, 1 of 4 words selected"), "what a screen reader says: {:?}", w.words());
    w.tap(Key::Tab);
    w.tap(Key::Enter);
    assert!(w.said("1 of 4 words: Lake"), "{:?}", w.words());
}

#[test]
fn a_clipboard_that_refuses_is_told() {
    let mut w = Window::open(folder("refused", &[("a.png", 1000, 500)]), Some("a.png")).with_reader();
    w.app.reader.as_mut().unwrap().copy = Arc::new(|_| Err("the clipboard didn't accept it".into()));
    w.shows("a.png, 1000 by 500");
    w.tap(Key::T);
    w.until(|w| w.said("4 words"));
    w.press(Key::C, Modifiers::COMMAND);
    w.until(|w| w.says("Couldn't copy: the clipboard didn't accept it"));
}
