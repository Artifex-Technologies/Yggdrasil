//! The installer with the keyboard alone (YGG-283): where the keyboard goes when a page or a question opens, when Enter leaves a
//! field and when what had it is gone. A control `take`s the keyboard as it is drawn, when it is the one meant. (The ring around
//! what has it is yggdrasil-ui's, `focus`.)

use eframe::egui::{self, Id, Key, Response, UiBuilder};

use super::{updates, App, CloseAsk, Field, Page};

/// What the keyboard is meant for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stop {
    /// What a person types in or chooses first on the page (Next when the page has nothing of the kind).
    First,
    Field(Field),
    Next,
    /// The chosen line of the page's list (Enter in the search over it).
    Line,
    /// Next, which is pressed too (Enter in the Account page's last field).
    PressNext,
    /// A question's answer that changes nothing.
    Answer,
    /// What had it before a question.
    Before(Id),
}

#[derive(Default)]
pub struct Keyboard(Option<Stop>);

impl Keyboard {
    /// A window just opened: its first control has the keyboard.
    pub fn opened() -> Keyboard {
        Keyboard(Some(Stop::First))
    }

    pub fn to(&mut self, stop: Stop) {
        self.0 = Some(stop);
    }

    pub fn wanted(&self, stop: Stop) -> bool {
        self.0 == Some(stop)
    }

    /// `r` is `stop`: it has the keyboard from now on, when that is where it goes. Not taken away from what a person has gone to
    /// meanwhile.
    pub fn take(&mut self, stop: Stop, r: &Response) {
        if self.wanted(stop) {
            self.0 = None;
            if r.ctx.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
        }
    }

    /// What had the keyboard before a question that was put away has it again. Called after everything is drawn: in this frame
    /// egui still keeps what was under the question from taking it.
    pub fn give_back(&mut self, ctx: &egui::Context) {
        if let Some(Stop::Before(id)) = self.0 {
            self.0 = None;
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    /// `r` goes away with what it was pressed for: `stop` has the keyboard after it.
    pub fn leave(&mut self, r: &Response, stop: Stop) {
        r.surrender_focus();
        self.to(stop);
    }
}

/// What the window shows, as far as the keyboard moves with it.
#[derive(Clone, Copy, PartialEq)]
pub struct View {
    page: Page,
    failed: bool,
    erase: bool,
    close: Option<CloseAsk>,
    updates: Option<updates::Ask>,
    checking: bool,
}

impl App {
    /// The keyboard after a change of what is shown: a page opened has it at its first control, a question at the answer that
    /// changes nothing, and once that is put away it is back where it was.
    pub fn move_keyboard(&mut self, ctx: &egui::Context) {
        let now = View {
            page: self.page,
            failed: self.failed.is_some(),
            erase: self.confirm_erase,
            close: self.close_ask,
            updates: self.updates.ask,
            checking: self.disk_check.is_some(),
        };
        let was = self.view.replace(now).unwrap_or(View { failed: !now.failed, ..now });
        if was == now {
            return;
        }
        let held = ctx.memory(|m| m.focused());
        let asks = |v: &View| v.erase || v.close.is_some() || v.updates.is_some();
        let stop = if asks(&now) {
            if !asks(&was) {
                self.before_question = held;
            }
            Stop::Answer
        } else if (was.page, was.failed) != (now.page, now.failed) {
            Stop::First
        } else if let Some(id) = self.before_question.take().filter(|_| was.close.is_some() || was.updates.is_some()) {
            Stop::Before(id)
        } else if was.erase {
            Stop::Next
        } else if was.checking && held.is_none() {
            // the disk check ended without the question: what it found is over the disks
            if self.disk_problem.is_some() {
                Stop::First
            } else {
                Stop::Next
            }
        } else {
            return;
        };
        // (egui tells controls apart by their place: another page's may be in the same)
        if let Some(id) = held {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        self.keyboard.to(stop);
    }
}

/// Whether Enter was pressed in the text field `r` (it gives the keyboard up with it).
pub fn entered(r: &Response) -> bool {
    r.lost_focus() && r.ctx.input(|i| i.key_pressed(Key::Enter))
}

/// A key held down counts once: Enter held on Next would run through the pages, and press what comes under it.
pub fn no_repeats(ctx: &egui::Context) {
    let again = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Enter | Key::Space, repeat: true, .. });
    ctx.input_mut(|i| i.events.retain(|e| !again(e)));
}

/// Controls with ids of their own (`name`), not after their place on the page: what comes and goes above them while the page is
/// open does not hand the keyboard to another control.
pub fn steady<R>(ui: &mut egui::Ui, name: impl egui::AsIdSalt, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id: Id = ui.scope_id().with(name);
    ui.scope_builder(UiBuilder::new().scope_id(id), add).inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;
    use egui::{Event, Modifiers, Rect};

    /// The window's size in pixels, the text's size, and the colours.
    #[derive(Clone, Copy, Debug)]
    struct Look {
        size: egui::Vec2,
        text: f32,
        dark: bool,
        contrast: bool,
    }

    /// The window as it opens.
    const DARK: Look = Look { size: vec2(1100.0, 620.0), text: 1.0, dark: true, contrast: false };

    /// The installer's window drawn frame by frame, with a screen reader listening.
    struct Window {
        app: App,
        pal: Palette,
        /// In pixels.
        size: egui::Vec2,
        ctx: egui::Context,
        time: f64,
        /// The last frame asked for another at once: something moves.
        moving: bool,
        nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>,
    }

    impl Window {
        fn open(app: App, look: Look) -> Window {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::apply(&ctx, look.dark, None);
            // (one setting for the whole program, which starts at the right: as a program that has read a new user's settings)
            yggdrasil_ui::chrome::follow(&yggdrasil_conf::PanelConf::default());
            let pal = theme::palette_with(look.dark, None, look.contrast);
            let mut w = Window { app, pal, size: look.size, ctx, time: 0.0, moving: false, nodes: vec![] };
            // (the text's size is read in the first frame, and changes the ones after it)
            w.frame(vec![]);
            w.ctx.set_zoom_factor(look.text);
            // (a form opened with the page is scrolled to in its first frames)
            w.settle();
            w.settle();
            w
        }

        /// A sample page (`App::demo`) in the dark look.
        fn page(what: &str) -> Window {
            Window::open(sample(what), DARK)
        }

        /// One frame, and what it shows.
        fn frame(&mut self, events: Vec<Event>) -> Vec<egui::epaint::ClippedShape> {
            self.time += 0.2;
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, self.size / self.ctx.zoom_factor()));
            let input = egui::RawInput { screen_rect, time: Some(self.time), focused: true, events, ..Default::default() };
            let (app, pal) = (&mut self.app, self.pal);
            let mut out = self.ctx.run_ui(input, |ui| {
                app.poll();
                app.poll_checks();
                app.window(ui, pal);
            });
            out.textures_delta.clear();
            self.moving = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.is_zero();
            self.nodes = readers::tests::in_order(out.platform_output.accesskit_update.expect("AccessKit is on"));
            out.shapes
        }

        /// The frames until what a key set going (a view scrolled) is done.
        fn settle(&mut self) {
            for n in 0..20 {
                self.frame(vec![]);
                // (a spinner never stops)
                if n > 2 && !self.moving {
                    break;
                }
            }
        }

        fn press(&mut self, key: Key) {
            self.press_with(Modifiers::NONE, key);
        }

        fn press_with(&mut self, modifiers: Modifiers, key: Key) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
            self.settle();
        }

        /// Tab until `name` has the keyboard.
        fn go_to(&mut self, name: &str) {
            for _ in 0..60 {
                if self.at() == name {
                    return;
                }
                self.press(Key::Tab);
            }
            panic!("Tab does not come to {name}");
        }

        /// Enter, and the wait until the join it began is over.
        fn join(&mut self) {
            self.press(Key::Enter);
            while self.app.net.joining.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(5));
                self.frame(vec![]);
            }
            self.settle();
        }

        fn write(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.into())]);
            self.settle();
        }

        fn focused(&self) -> Option<Id> {
            self.ctx.memory(|m| m.focused())
        }

        /// What has the keyboard, as a screen reader names it ("" when nothing has).
        fn at(&self) -> String {
            let Some(id) = self.focused().map(|id| id.accesskit_id()) else { return String::new() };
            let node = self.nodes.iter().find(|(n, _)| *n == id).map(|(_, node)| node);
            node.and_then(|n| readers::tests::name(&self.nodes, n)).unwrap_or_else(|| "something without a name".into())
        }

        /// What is wrong with the field that has the keyboard.
        fn said_of_it(&self) -> String {
            let id = self.focused().map(|id| id.accesskit_id());
            let node = self.nodes.iter().find(|(n, _)| Some(*n) == id);
            node.and_then(|(_, n)| n.description()).unwrap_or_default().to_string()
        }

        /// What is seen in `r`, with a little room around it.
        fn picture(&mut self, r: Rect) -> Vec<egui::Shape> {
            let near = r.expand(6.0);
            let seen = |s: &egui::epaint::ClippedShape| s.clip_rect.intersect(s.shape.visual_bounding_rect()).intersect(near).is_positive();
            self.frame(vec![]).into_iter().filter(seen).map(|s| s.shape).collect()
        }

        /// Tab until it comes round: every element it stops at, by name, from the one that has the keyboard. What is wrong with
        /// one goes to `faults`: it looks the same with the keyboard as without it, it is not (wholly) in sight, it is greyed out.
        /// The first one is looked at again when Tab comes back to it, from below.
        fn walk(&mut self, faults: &mut Vec<String>) -> Vec<String> {
            let (mut ids, mut names) = (vec![], vec![]);
            let ring = focus::stroke(&self.pal);
            loop {
                if let Some(id) = self.focused() {
                    let name = self.at();
                    let r = self.ctx.read_response(id).expect("the element is drawn");
                    if !r.enabled() {
                        faults.push(format!("{name}: greyed out"));
                    }
                    // (a point: places are rounded to whole pixels)
                    if !r.interact_rect.expand(1.0).contains_rect(r.rect) && !["Minimize", "Maximize", "Close"].contains(&name.as_str()) {
                        faults.push(format!("{name}: cut off, or out of sight: {:?} of {:?}", r.interact_rect, r.rect));
                    }
                    let with = self.picture(r.rect);
                    self.ctx.memory_mut(|m| m.surrender_focus(id));
                    let without = self.picture(r.rect);
                    self.ctx.memory_mut(|m| m.request_focus(id));
                    self.frame(vec![]);
                    if with == without {
                        faults.push(format!("{name}: looks the same with the keyboard as without it"));
                    } else if !with.iter().any(|s| {
                        matches!(s, egui::Shape::Rect(s) if s.stroke == ring) || matches!(s, egui::Shape::Circle(s) if s.stroke == ring)
                    }) {
                        faults.push(format!("{name}: has no ring"));
                    }
                    if ids.first() == Some(&id) {
                        return names;
                    }
                    if ids.contains(&id) {
                        faults.push(format!("Tab goes back to {name} and never to {}", names[0]));
                        return names;
                    }
                    ids.push(id);
                    names.push(name);
                    assert!(ids.len() < 300, "Tab does not come round: {names:?}");
                } else if !ids.is_empty() {
                    faults.push(format!("nothing has the keyboard after {}", names.last().expect("a stop")));
                    return names;
                }
                self.press(Key::Tab);
                if ids.is_empty() && self.focused().is_none() {
                    return names;
                }
            }
        }
    }

    fn sample(what: &str) -> App {
        let mut app = App::new();
        app.account_exists = |_| false;
        app.command = None;
        app.demo(what);
        app
    }

    /// A state of a page, with made-up data (`App::demo`, `, ` and more that `set_up` does): what has the keyboard as it opens,
    /// and the buttons at its foot that can be pressed. A question has its two, and Tab goes to nothing else.
    type Sample = (&'static str, &'static str, &'static [&'static str]);

    macro_rules! samples {
        ($($page:ident: $states:expr,)+) => {
            const SAMPLES: &[(Page, &[Sample])] = &[$((Page::$page, &$states),)+];
            /// Every page is walked: one that is not in this list does not compile.
            const _: fn(Page) = |page| match page {
                $(Page::$page => (),)+
            };
        };
    }

    samples! {
        Welcome: [("welcome", "Search languages", &["Next"])],
        Appearance: [("appearance", "macOS-style", &["Back", "Next"])],
        Network: [
            ("network", "Example-5G", &["Back", "Skip"]),
            ("network-hidden", "Password", &["Back", "Skip"]),
            ("error-network-password-refused", "Password for “Example-5G”", &["Back", "Skip"]),
            ("error-network-password-short", "Password for “Example-5G”", &["Back", "Skip"]),
            ("network, Wi-Fi off", "Turn on Wi-Fi", &["Back", "Skip"]),
        ],
        Keyboard: [("keyboard", "QWERTY", &["Back", "Next"])],
        TimeZone: [
            ("timezone", "Search time zones", &["Back", "Next"]),
            ("timezone, zoomed in", "Search time zones", &["Back", "Next"]),
        ],
        Disk: [
            ("disk", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-beside", "Sample NVMe 1TB, 932 GB", &["Back", "Next"]),
            ("disk-beside-full", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-beside-shrink", "Sample NVMe 1TB, 932 GB", &["Back", "Next"]),
            ("disk-beside-shrink-ask", "Cancel", &["Cancel", "Shrink Windows and start copying"]),
            ("disk-beside-refused", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-manual", "Sample NVMe 1TB, 932 GB", &["Back", "Next"]),
            ("disk-two", "Sample SSD 512GB, 477 GB", &["Back", "Next"]),
            ("disk-two-ask", "Cancel", &["Cancel", "Change and start copying"]),
            ("disk-manual, 3 partitions", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-manual, 10 partitions", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-manual-full", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-manual-shrink", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-erase", "Cancel", &["Cancel", "Erase and start copying"]),
            ("disk-erase-battery", "Cancel", &["Cancel", "Erase and start copying"]),
            ("disk-erase, partitions chosen", "Cancel", &["Cancel", "Change and start copying"]),
            ("disk-erase, beside Windows", "Cancel", &["Cancel", "Install and start copying"]),
            ("disk-bitlocker-erase", "Cancel", &["Cancel", "Erase and start copying"]),
            ("disk-bitlocker-erase, on the battery", "Cancel", &["Cancel", "Erase and start copying"]),
            ("disk-bitlocker", "Sample NVMe 1TB, 932 GB", &["Back"]),
            ("disk-none", "Look again", &["Back"]),
        ],
        Account: [
            ("account", "Your name", &["Back", "Next"]),
            ("error-account-passwords-differ", "Your name", &["Back"]),
            ("account, a Wi-Fi adapter plugged in", "Your name", &["Back", "Next"]),
            ("close", "Keep installing", &["Keep installing", "Stop and close"]),
            ("close, too late", "Keep installing", &["Keep installing"]),
        ],
        Browsers: [("browsers", "Vivaldi", &["Back", "Next"])],
        Extras: [("extras", "Sarina", &["Back", "Next"])],
        // never Install, and never Restart now
        Summary: [
            ("summary", "Back", &["Back", "Install"]),
            ("summary-two", "Back", &["Back", "Install"]),
            ("summary-updates", "Wait for the updates", &["Wait for the updates", "Install now, update after the first start"]),
            ("summary-updates-waiting", "Back to the Summary", &["Back to the Summary", "Install now, update after the first start"]),
        ],
        Installing: [("installing", "", &[]), ("failed", "Save the log", &["Back"])],
        Done: [("done", "Save the log", &["Restart now"])],
    }

    /// The sample `state` of a page: `App::demo`'s, and what comes after its ", ".
    fn set_up(state: &str) -> App {
        let (demo, more) = state.split_once(", ").unwrap_or((state, ""));
        let mut app = sample(demo);
        match more {
            "Wi-Fi off" => {
                app.net.backend.read = || yggdrasil_netjoin::list::Snapshot { wifi_on: false, ..network::demo_snapshot() };
                app.net.snap = Some((app.net.backend.read)());
            }
            "a Wi-Fi adapter plugged in" => app.net.new_adapter = true,
            "partitions chosen" => app.way = Way::Manual,
            "beside Windows" => app.way = Way::Beside,
            "on the battery" => app.on_battery = true,
            "too late" => app.close_ask = Some(CloseAsk::CannotStop),
            _ => {}
        }
        if let Some(n) = more.strip_suffix(" partitions").and_then(|n| n.parse().ok()) {
            // so many, and the last but one chosen
            const GB: u64 = 1 << 30;
            let part = |n: u32| partitions::Part {
                path: format!("/dev/nvme0n1p{n}"),
                number: n,
                start: u64::from(n) * GB,
                size: GB,
                fstype: "ext4".into(),
                label: String::new(),
                efi: false,
                mounted: false,
                recovery: None,
                fs_free: None,
                ntfs: None,
                windows_boot: None,
                extended_end: None,
            };
            app.disks[0].parts = (1..=n).map(part).collect();
            app.manual = partitions::Layout::new(app.boot_loader, app.disk.as_deref().unwrap_or_default());
            app.manual.here().selected = Some(part(n - 1).path);
        }
        if demo == "appearance" {
            // all the fonts it can offer
            let fonts = yggdrasil_conf::fonts::SANS.iter().chain(yggdrasil_conf::fonts::MONO);
            let file = Some("/usr/share/fonts/x.ttf".into());
            app.font_found = fonts.map(|choice| yggdrasil_ui::fonts::Found { choice, file: file.clone() }).collect();
        }
        app
    }

    /// Tab goes round every page: in the dark, the light and the high-contrast looks, and in the dark one in windows from the
    /// smallest one on, also with larger text. Everything it stops at shows it, is in sight and can be used. A page opens with
    /// the keyboard where a person begins; its own controls come first, then Back, then Next, then the window buttons, and a
    /// screen reader finds Back before Next too.
    #[test]
    fn everything_the_keyboard_stops_at_shows_it() {
        assert!(SAMPLES.iter().all(|(_, states)| !states.is_empty()));
        let mut looks = vec![DARK];
        looks.extend([(false, false), (true, true), (false, true)].map(|(dark, contrast)| Look { dark, contrast, ..DARK }));
        for size in [vec2(620.0, 520.0), DARK.size, vec2(1366.0, 768.0), vec2(1920.0, 1080.0)] {
            looks.extend([1.0, 1.5].map(|text| Look { size, text, ..DARK }).into_iter().filter(|l| (l.size, l.text) != (DARK.size, 1.0)));
        }
        let samples = SAMPLES.iter().flat_map(|(page, states)| states.iter().map(|state| (*page, *state)));
        let walks: Vec<_> = samples.flat_map(|(page, state)| looks.iter().map(move |look| (*look, page, state))).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let faults = std::thread::scope(|s| {
            let walker = || {
                let mine = std::iter::from_fn(|| walks.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
                mine.flat_map(|(look, page, state)| faults_of(*look, *page, *state)).collect::<Vec<_>>()
            };
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
            let walkers: Vec<_> = (0..threads).map(|_| s.spawn(walker)).collect();
            walkers.into_iter().flat_map(|w| w.join().expect("the walks of a thread")).collect::<Vec<_>>()
        });
        assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
    }

    /// What is wrong with a sample of `page` for the keyboard, in one look.
    fn faults_of(look: Look, page: Page, (state, first, foot): Sample) -> Vec<String> {
        let mut w = Window::open(set_up(state), look);
        let mut wrong = vec![];
        if w.app.page != page {
            wrong.push(format!("is a sample of {:?}, not of {page:?}", w.app.page));
        }
        let opened = w.at();
        if opened != first {
            wrong.push(format!("opens with the keyboard at {opened:?}, not {first:?}"));
        }
        if state.ends_with("zoomed in") {
            // (both of the map's buttons can be pressed then)
            w.go_to("Zoom in");
            w.press(Key::Enter);
        }
        let mut stops = w.walk(&mut wrong);
        if w.app.confirm_erase || w.app.close_ask.is_some() || w.app.updates.ask.is_some() {
            if stops != foot {
                wrong.push(format!("Tab goes {stops:?}, not only {foot:?}"));
            }
            for key in [Key::ArrowDown, Key::ArrowRight, Key::ArrowUp, Key::ArrowLeft, Key::ArrowUp, Key::ArrowRight, Key::ArrowDown] {
                w.press(key);
                if !foot.contains(&w.at().as_str()) {
                    wrong.push(format!("{key:?} goes to {:?}, not only {foot:?}", w.at()));
                }
            }
        } else if state != "installing" {
            // the walk began in the middle: from the page's first control
            let after = stops.iter().position(|s| s == "Maximize").map_or(0, |i| i + 1);
            stops.rotate_left(after);
            // (an install that failed is still unmounting the disk: no window buttons)
            let buttons: &[&str] = if state == "failed" { &[] } else { &["Close", "Minimize", "Maximize"] };
            let end = [foot, buttons].concat();
            if !stops.ends_with(&end.iter().map(|s| s.to_string()).collect::<Vec<_>>()) {
                wrong.push(format!("Tab goes {stops:?}, not to {end:?} last"));
            }
            let place = |label: &&str| match *label {
                "Back" => Some(0),
                "Next" | "Skip" | "Install" => Some(1),
                "Minimize" | "Maximize" | "Close" => Some(2),
                _ => None,
            };
            let read: Vec<_> = w.nodes.iter().filter_map(|(_, n)| n.label()).filter(|l| place(l).is_some()).collect();
            if !read.is_sorted_by_key(place) {
                wrong.push(format!("a screen reader finds {read:?}"));
            }
        }
        let Look { size, text, dark, contrast } = look;
        let look = format!(
            "{}x{}, text {text}, {}{}",
            size.x,
            size.y,
            if dark { "dark" } else { "light" },
            if contrast { ", high contrast" } else { "" }
        );
        wrong.into_iter().map(|what| format!("{look}, {state}: {what}")).collect()
    }

    /// Enter goes from each of the Account page's fields to the next one, and in the last one it is Next: with something still
    /// missing it says what at every such field and goes to the first of them; with all of it there the next page opens.
    #[test]
    fn enter_goes_through_the_account_page_and_on_only_when_it_is_complete() {
        let mut app = sample("account");
        for text in [&mut app.name, &mut app.login, &mut app.hostname, &mut app.pw, &mut app.pw2] {
            text.clear();
        }
        app.login_touched = false;
        let mut w = Window::open(app, DARK);
        let fields = ["Your name", "Account name", "Computer's name", "Password", "Password, the same again"];
        for field in fields {
            assert_eq!((w.at().as_str(), w.said_of_it().as_str()), (field, ""), "nothing is said of a field not left yet");
            w.press(Key::Enter);
        }
        assert_eq!((w.app.page, w.at().as_str(), w.said_of_it().as_str()), (Page::Account, "Your name", "Type your name"));
        w.write("Ada Lovelace");
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.login.as_str()), ("Account name", "ada"));
        w.press(Key::Enter);
        w.write("ada-laptop");
        w.press(Key::Enter);
        w.write("sample-password");
        w.press(Key::Enter);
        w.write("sample");
        w.press(Key::Enter);
        assert_eq!((w.app.page, w.at().as_str(), w.said_of_it().as_str()), (Page::Account, fields[4], PASSWORDS_DIFFER));
        w.write("-password");
        w.press(Key::Enter);
        assert_eq!((w.app.page, w.at().as_str()), (Page::Browsers, "Vivaldi"));
    }

    /// Enter in the encryption's last field goes to Next and does not press it (or to the field that is wrong); the question
    /// before the disk work opens at Cancel, so another Enter puts it away and Next has the keyboard again.
    #[test]
    fn enter_erases_nothing_by_itself() {
        let mut app = sample("disk-erase");
        app.confirm_erase = false;
        app.crypt_pw2 = "sample".into();
        let mut w = Window::open(app, DARK);
        w.go_to("Encryption password");
        w.press(Key::Enter);
        assert_eq!(w.at(), "Encryption password, the same again");
        w.press(Key::Enter);
        assert_eq!(
            (w.at().as_str(), w.said_of_it().as_str()),
            ("Encryption password, the same again", "The two encryption passwords are not the same")
        );
        w.write("-passphrase");
        w.press(Key::Enter);
        assert_eq!((w.app.page, w.at().as_str()), (Page::Disk, "Next"));
        // (outside a sample page Next runs the checks first, and the question opens when they are done)
        w.app.confirm_erase = true;
        w.settle();
        assert_eq!(w.at(), "Cancel");
        w.press(Key::Enter);
        assert_eq!((w.app.confirm_erase, w.app.started, w.at().as_str()), (false, false, "Next"));
        w.app.confirm_erase = true;
        w.settle();
        w.press(Key::Escape);
        assert_eq!((w.app.confirm_erase, w.app.started, w.at().as_str()), (false, false, "Next"));
        // what the checks found is over the disks: the page goes back up to it
        let (_running, checks) = channel();
        w.app.disk_check = Some(checks);
        w.settle();
        w.app.disk_check = None;
        w.app.disk_problem = Some("the medium is damaged".into());
        w.settle();
        assert_eq!(w.at(), "Sample NVMe 1TB, 932 GB");
    }

    /// The question about missing updates: the keyboard is at the answer that skips nothing, before and while it is waited for;
    /// Escape and Back return to the Summary, and only "Install now" installs without them.
    #[test]
    fn enter_never_skips_the_updates() {
        let now = "Install now, update after the first start";
        let mut w = Window::page("summary-updates");
        assert_eq!(w.at(), "Wait for the updates");
        w.press(Key::Enter);
        assert_eq!((w.app.updates.ask, w.at().as_str()), (Some(updates::Ask::Waiting), "Back to the Summary"));
        w.press(Key::Enter);
        assert_eq!(w.app.updates.ask, None);
        for page in ["summary-updates", "summary-updates-waiting"] {
            let mut w = Window::page(page);
            w.press(Key::Escape);
            assert_eq!((w.app.updates.ask, w.app.updates.left_out), (None, false));
            assert!(w.app.plan().get("updates").is_none());
            let mut w = Window::page(page);
            // (nothing is sent to: the page says so)
            w.app.demo = false;
            w.go_to(now);
            w.press(Key::Enter);
            assert_eq!((w.app.updates.ask, w.app.updates.left_out, w.app.page == Page::Installing), (None, true, true));
            assert!(w.app.updates.done_line().is_some_and(|l| l.contains("not installed")));
            // the install program hears of it: a browser that cannot be had without the updates must not bring them
            assert_eq!(w.app.plan()["updates"], serde_json::json!(false));
        }
    }

    /// Enter held down is pressed once: held on Next it opens the next page and no more, and the Summary opens at Back, so
    /// Install is only ever pressed after it was gone to.
    #[test]
    fn enter_held_down_does_not_run_through_the_pages() {
        let mut w = Window::page("extras");
        w.go_to("Next");
        let enter = || Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        for _ in 0..20 {
            w.frame(vec![enter()]);
        }
        w.settle();
        assert_eq!((w.app.page, w.at().as_str()), (Page::Summary, "Back"));
    }

    /// A Wi-Fi network joined with the keyboard alone: its row, its password, a password too short (NetworkManager would take
    /// none like it: said at the field, which has the keyboard and what was typed), then a sound one, then Next. Cancel goes
    /// back to the row, and a look at the networks meanwhile leaves the keyboard with the network, not with its place.
    #[test]
    fn a_network_is_joined_and_a_password_too_short_is_put_right() {
        let mut w = Window::page("network");
        w.app.net.backend.join = |r| if r.password.len() < 8 { Err(TOO_SHORT.into()) } else { Ok(()) };
        let snap = w.app.net.snap.as_mut().expect("the sample networks");
        snap.networks.reverse();
        w.settle();
        assert_eq!(w.at(), "Example-5G", "listed last now");
        let password = "Password for “Example-5G”";
        w.press(Key::Enter);
        assert_eq!(w.at(), password);
        w.go_to("Cancel");
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.net.form.is_none()), ("Example-5G", true));
        w.press(Key::Enter);
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.said_of_it().as_str()), (password, "Type the network's password"));
        w.write("sample");
        w.join();
        assert_eq!((w.at().as_str(), w.said_of_it().as_str()), (password, TOO_SHORT));
        assert_eq!(w.app.net.form.as_ref().map(|f| f.password.as_str()), Some("sample"), "to be put right, not typed again");
        w.write("-password");
        assert_eq!((w.at().as_str(), w.said_of_it().as_str()), (password, ""));
        w.join();
        assert_eq!((w.at().as_str(), w.app.net.form.is_none()), ("Skip", true));
    }

    /// An open network that could not be joined hands the keyboard back, to where Enter tries again: a hidden one to its name,
    /// one in the list to Join, and one joined from its row (a system without private addresses) to the row.
    #[test]
    fn a_failed_join_without_a_password_gives_the_keyboard_back() {
        let failing = |state: &str| {
            let mut w = Window::page(state);
            // (as long as it takes, the form is away, and with it what had the keyboard)
            w.app.net.backend.join = |_| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                Err("It did not answer.".into())
            };
            w
        };
        let mut w = failing("network-hidden");
        w.go_to("None");
        w.press(Key::Space);
        assert_eq!(w.app.net.form.as_ref().map(|f| f.secured), Some(false));
        for _ in 0..2 {
            w.go_to("Join");
            w.join();
            assert_eq!((w.at().as_str(), w.app.net.message.is_some()), ("Network name", true));
        }
        for private in [true, false] {
            let mut w = failing("network");
            w.app.net.snap.as_mut().expect("the sample networks").private_wifi = private;
            w.go_to("Example-Guest");
            if private {
                w.press(Key::Enter);
                assert_eq!(w.at(), "Join");
            }
            w.join();
            assert_eq!((w.at().as_str(), w.app.net.message.is_some()), (if private { "Join" } else { "Example-Guest" }, true));
        }
    }

    /// Tab does not leave a drop-down open behind it, forwards or back: what it goes to then is not under the list.
    #[test]
    fn a_drop_down_closes_as_the_keyboard_leaves_it() {
        for (state, name) in
            [("disk-manual", "Use as"), ("disk-manual", "File system"), ("disk-manual, 3 partitions", "File system if formatted")]
        {
            for back in [Modifiers::NONE, Modifiers::SHIFT] {
                let mut w = Window::open(set_up(state), DARK);
                if name == "File system if formatted" {
                    // (of a partition that is there, to be the system's)
                    w.app.manual.here().uses =
                        vec![("/dev/nvme0n1p2".into(), partitions::Use { mount: "/".into(), format: Some("btrfs".into()) })];
                    w.settle();
                }
                w.go_to(name);
                w.press(Key::Enter);
                assert!(egui::Popup::is_any_open(&w.ctx), "{name}");
                for n in 0.. {
                    w.press_with(back, Key::Tab);
                    let r = w.ctx.read_response(w.focused().expect("something has the keyboard")).expect("it is drawn");
                    let in_it = w.at() == name || r.layer_id.order == egui::Order::Foreground;
                    if !egui::Popup::is_any_open(&w.ctx) {
                        assert!(!in_it, "{name}: at {} with the list closed", w.at());
                        break;
                    }
                    assert!(in_it && n < 20, "{name}: at {} with the list still open, {back:?}", w.at());
                }
            }
        }
    }

    /// The buttons that ask the network for something can be pressed at any time: a look of the page's own, every few seconds,
    /// does not grey them out, which would take the keyboard away from them.
    #[test]
    fn a_look_at_the_networks_takes_the_keyboard_from_nothing() {
        let mut w = Window::page("network");
        w.go_to("Scan again");
        w.app.net.backend.read = || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            network::demo_snapshot()
        };
        let ctx = w.ctx.clone();
        w.app.net.refresh(&ctx);
        assert!(w.app.net.busy());
        w.settle();
        assert_eq!(w.at(), "Scan again");
    }

    /// A network that is not heard any more: the row in its place has the keyboard, the last one is Hidden network. One whose
    /// password is being typed stays, and so does what was typed.
    #[test]
    fn a_network_that_goes_does_not_take_the_keyboard_along() {
        fn without(gone: &[&str]) -> yggdrasil_netjoin::list::Snapshot {
            let mut s = network::demo_snapshot();
            s.networks.retain(|w| !gone.contains(&w.ssid.as_str()));
            s
        }
        let mut w = Window::page("network");
        w.app.net.snap = Some(without(&[]));
        w.app.net.form = None;
        w.settle();
        let names: Vec<String> = w.app.net.snap.as_ref().unwrap().networks.iter().map(|n| n.ssid.clone()).collect();
        assert!(names.len() > 2, "{names:?}");
        w.go_to(&names[0]);
        w.app.net.heard(without(&[&names[0]]));
        w.settle();
        assert_eq!(w.at(), names[1]);
        // the last of them
        let last = names.last().unwrap();
        w.app.net.heard(without(&[]));
        w.go_to(last);
        w.app.net.heard(without(&[last]));
        w.settle();
        assert_eq!(w.at(), "Hidden network…");
        // a form that is open
        w.app.net.heard(without(&[]));
        w.app.net.open(yggdrasil_netjoin::join::Request::new(last, ""));
        w.settle();
        let field = w.at();
        w.write("abc");
        w.app.net.heard(without(&[last]));
        w.settle();
        assert_eq!((w.at(), w.app.net.form.as_ref().map(|f| f.password.as_str())), (field, Some("abc")));
    }

    /// Lists are one stop: in the languages, the keyboards and the time zones the arrow keys go from line to line, in sight, and
    /// Enter picks the one they are on; a search for a city and Enter picks it and goes to it.
    #[test]
    fn the_arrow_keys_go_through_a_list_and_enter_picks() {
        let mut w = Window::page("welcome");
        w.app.languages = languages::Languages::sample((0..60).map(|n| format!("sample-{n}")).collect());
        w.app.locale = "sample-3".into();
        w.settle();
        w.press(Key::Tab);
        w.go_to("sample-3");
        for (key, line) in
            [(Key::ArrowDown, "sample-4"), (Key::PageDown, "sample-14"), (Key::End, "sample-59"), (Key::ArrowUp, "sample-58")]
        {
            w.press(key);
            assert_eq!((w.at().as_str(), w.app.locale.as_str()), (line, "sample-3"), "{key:?}");
            let r = w.ctx.read_response(w.focused().expect("a line")).expect("it is drawn");
            assert!(r.interact_rect.contains_rect(r.rect), "{line} is in sight: {:?} {:?}", r.rect, r.interact_rect);
        }
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.locale.as_str()), ("sample-58", "sample-58"));
        w.press(Key::Tab);
        assert_eq!(w.at(), "Next");
        // the search over the languages: the first one found, by the arrow keys the next; what no language is called picks nothing
        let mut w = Window::page("welcome");
        w.app.languages = languages::Languages::sample((0..60).map(|n| format!("sample-{n}")).collect());
        w.settle();
        assert_eq!(w.at(), "Search languages");
        w.write("ple-4");
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.locale.as_str()), ("sample-4", "sample-4"));
        w.press(Key::ArrowDown);
        assert_eq!((w.at().as_str(), w.app.locale.as_str()), ("sample-40", "sample-4"));
        w.press_with(Modifiers::SHIFT, Key::Tab);
        w.write("x");
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.locale.as_str()), ("Search languages", "sample-4"));

        let mut w = Window::page("timezone");
        w.write("tokyo");
        w.press(Key::Enter);
        assert_eq!(w.app.zone, "Asia/Tokyo");
        let row = w.at();
        assert!(w.said_of_it().contains("Tokyo"), "{row}");
        w.press(Key::Tab);
        assert_eq!(w.at(), "Back");
    }

    /// A line that comes above the field with the keyboard (an adapter plugged in while a password is typed) leaves it in sight.
    #[test]
    fn a_page_that_grows_keeps_the_keyboard_in_sight() {
        let mut w = Window::open(sample("account"), Look { size: vec2(620.0, 520.0), ..DARK });
        w.go_to("Next");
        w.press_with(Modifiers::SHIFT, Key::Tab);
        w.press_with(Modifiers::SHIFT, Key::Tab);
        let place =
            |w: &Window| w.ctx.read_response(w.focused().expect("a field")).map(|r| (w.at(), r.rect, r.interact_rect)).expect("drawn");
        let (field, before, _) = place(&w);
        w.app.net.new_adapter = true;
        w.settle();
        let (at, all, seen) = place(&w);
        assert_eq!(at, field);
        assert!(seen.expand(1.0).contains_rect(all), "{field}, before at {before:?}: {seen:?} of {all:?}");
    }

    /// What a button takes away with it, or what comes and goes above, does not lose the keyboard: a new partition removed, a
    /// drop-down closed, a browser's "Default browser" line, the question when the window is closed.
    #[test]
    fn the_keyboard_is_not_lost_with_what_goes_away() {
        let mut w = Window::page("disk-manual");
        w.go_to("Use as");
        w.press(Key::Enter);
        w.press(Key::ArrowDown);
        assert_ne!(w.at(), "Use as", "in the list");
        w.press(Key::Enter);
        assert_eq!(w.at(), "Use as");
        w.press(Key::Enter);
        w.press(Key::Escape);
        assert_eq!(w.at(), "Use as");
        w.go_to("Remove this new partition");
        w.press(Key::Enter);
        assert!(w.at().starts_with("Free space, "), "{}", w.at());
        w.press(Key::Enter);
        w.go_to("Size");
        w.press(Key::Enter);
        assert_eq!(w.at(), "Use as");
        w.go_to("Add this partition");
        w.press(Key::Enter);
        assert!(w.at().starts_with("New partition, "), "{}", w.at());

        // Windows shrunk, and as large again (YGG-314)
        let mut w = Window::page("disk-manual-shrink");
        let windows = |w: &Window| w.at().starts_with("/dev/nvme0n1p3, ");
        w.go_to("Leave Windows as large as it is");
        w.press(Key::Enter);
        assert!(windows(&w) && w.app.manual.here().shrink.is_none(), "{}", w.at());
        w.go_to("Shrink Windows");
        w.press(Key::Enter);
        assert!(windows(&w) && w.app.manual.here().shrink.is_some(), "{}", w.at());
        w.go_to("Size of Windows");
        let size = |w: &mut Window| w.app.manual.here().shrink.as_ref().map(|(_, to)| to >> 30).unwrap();
        let before = size(&mut w);
        w.press(Key::PageDown);
        assert_eq!((size(&mut w), w.at().as_str()), (before - 10, "Size of Windows"));

        let mut w = Window::page("browsers");
        w.go_to("Firefox");
        w.press(Key::Space);
        assert_eq!((w.at().as_str(), w.app.chosen_browsers.len()), ("Firefox", 2));

        let mut w = Window::page("account");
        w.go_to("Computer's name");
        w.app.close_ask = Some(CloseAsk::Ask);
        w.settle();
        assert_eq!(w.at(), "Keep installing");
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.close_ask), ("Computer's name", None));

        let mut w = Window::page("failed");
        w.press(Key::Enter);
        assert!(w.app.save_log.is_some() && !w.at().is_empty(), "at the first place it can be saved to");
    }

    /// The two small windows a second installer opens: the first button has the keyboard, and each shows it.
    #[test]
    fn the_small_windows_show_the_keyboard_too() {
        let walk = |app: &mut dyn eframe::App| {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut frame = eframe::Frame::_new_kittest();
            let mut stops = vec![];
            for _ in 0..3 {
                let tab = Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
                let mut last = None;
                for events in [vec![], if stops.is_empty() { vec![] } else { vec![tab] }, vec![], vec![]] {
                    let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| app.ui(ui, &mut frame));
                    out.textures_delta.clear();
                    last = Some(out);
                }
                let out = last.expect("a frame");
                let rings = out.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.width == 2.0)).count();
                let nodes = out.platform_output.accesskit_update.expect("AccessKit is on");
                let name = nodes.nodes.iter().find(|(id, _)| *id == nodes.focus).and_then(|(_, n)| n.label()).unwrap_or_default();
                stops.push((name.to_string(), rings));
            }
            stops
        };
        let stops = |a: &str, b: &str| [a, b, a].map(|n| (n.to_string(), 1)).to_vec();
        let mut open = AlreadyRunning { pid: None, raise: |_| false, not_found: false, keyboard: Keyboard::opened() };
        assert_eq!(walk(&mut open), stops("Show it", "Close"));
        let mut running = StillInstalling { pid: None, look: || None, ended: false, keyboard: Keyboard::opened() };
        assert_eq!(walk(&mut running), stops("Look again", "Close"));
    }
}
