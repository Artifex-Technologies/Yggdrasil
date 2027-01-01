//! The list of the files that are not in a cloud drive yet (YGG-330): since when each one waits, what the drive has against it, Retry,
//! and "Stop uploading". It opens from the line under the drive in the sidebar and from the bottom bar. What it shows is asked of the
//! drive's rclone only while it is open.

use crate::theme::Palette;
use eframe::egui::{self, vec2, Align, Align2, Layout, RichText, Sense};
use minos_core::drives::CloudDrive;
use minos_core::uploads::{self, At, List, State, Upload};
use minos_core::{cloud, fmt, held, listing};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use yggdrasil_clouddrives::Drive;

/// So many are shown, the failed ones first.
const MOST: usize = 200;

/// Around what the window has.
const MARGIN: i8 = 16;

pub struct WaitList {
    drive: Drive,
    /// False of a Proton Drive that was not added: what waits for it is all there is.
    added: bool,
    list: Option<List>,
    looking: Option<Receiver<(List, Duration)>>,
    /// When it looks again.
    next: Instant,
    /// The one whose upload is about to be stopped: a second button does it.
    sure: Option<(PathBuf, At)>,
    /// That was asked just now: the keyboard goes to the answer that changes nothing.
    asked: bool,
    doing: Option<Receiver<Result<String, String>>>,
    said: Option<Result<String, String>>,
    keeps_drafts: bool,
    fresh: bool,
}

pub enum Answer {
    Close,
    /// The folder of this file is to be opened.
    Open(PathBuf),
    /// Settings > Cloud Storage.
    Manage,
}

enum Do {
    Retry(Vec<PathBuf>),
    Ask(PathBuf, At),
    Keep(Box<Upload>),
    Cancel,
}

/// "3 files".
pub fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

impl WaitList {
    pub fn new(ctx: &egui::Context, drive: Drive, added: bool) -> Self {
        let keeps_drafts = drive.is_proton() && cloud::keeps_drafts();
        let mut w = WaitList::with(drive, added, keeps_drafts);
        w.look(ctx);
        w
    }

    fn with(drive: Drive, added: bool, keeps_drafts: bool) -> Self {
        WaitList {
            drive,
            added,
            list: None,
            looking: None,
            next: Instant::now(),
            sure: None,
            asked: false,
            doing: None,
            said: None,
            keeps_drafts,
            fresh: true,
        }
    }

    fn look(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let (ctx, drive, added) = (ctx.clone(), self.drive.clone(), self.added);
        std::thread::spawn(move || {
            let start = Instant::now();
            let list = CloudDrive::new(drive).map(|d| uploads::list(&d, added)).unwrap_or_default();
            let _ = tx.send((list, start.elapsed()));
            ctx.request_repaint();
        });
        self.looking = Some(rx);
    }

    /// Does something that may take its time, and looks again after it.
    fn start(&mut self, ctx: &egui::Context, job: impl FnOnce(CloudDrive) -> Result<String, String> + Send + 'static) {
        let (tx, rx) = channel();
        let (ctx, drive) = (ctx.clone(), self.drive.clone());
        std::thread::spawn(move || {
            let _ = tx.send(CloudDrive::new(drive).ok_or_else(|| "There is no home folder.".into()).and_then(job));
            ctx.request_repaint();
        });
        (self.doing, self.said) = (Some(rx), None);
    }

    fn act(&mut self, ctx: &egui::Context, what: Do) {
        match what {
            Do::Cancel => self.sure = None,
            Do::Ask(name, at) => (self.sure, self.asked) = (Some((name, at)), true),
            Do::Retry(names) => self.start(ctx, move |drive| match uploads::retry(&drive, &names)? {
                1 => Ok("Sending it again...".into()),
                n => Ok(format!("Sending {n} files again...")),
            }),
            Do::Keep(upload) => {
                self.sure = None;
                self.start(ctx, move |drive| uploads::keep_here(&drive, &upload).map(|at| format!("It is in {} now.", held::short(&at))));
            }
        }
    }

    /// What the threads found out, and the next look.
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some((list, took)) = self.looking.as_ref().and_then(|rx| rx.try_recv().ok()) {
            // the one that was asked about is gone: it is in the drive now
            self.sure = self.sure.take().filter(|(name, at)| list.uploads.iter().any(|u| u.name == *name && u.at == *at));
            (self.list, self.looking, self.next) = (Some(list), None, Instant::now() + uploads::again(took));
        }
        if let Some(said) = self.doing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.doing, self.said) = (None, Some(said));
            self.look(ctx);
        }
        if self.looking.is_none() {
            match self.next.checked_duration_since(Instant::now()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.look(ctx),
            }
        }
    }

    /// Shows it in the middle of the window, which waits behind it. Returns the answer once there is one.
    pub fn show(&mut self, ctx: &egui::Context, pal: &Palette) -> Option<Answer> {
        self.poll(ctx);
        let mut answer = None;
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) && self.sure.take().is_none() {
            answer = Some(Answer::Close);
        }
        let (label, list) = (self.drive.label().to_string(), self.list.clone());
        let room = ctx.content_rect().size() - vec2(40.0 + 2.0 * f32::from(MARGIN), 270.0);
        let width = room.x.min(560.0);
        let mut what = None;
        let window = egui::Window::new(format!("Not in {label} yet"))
            .id(egui::Id::unique("minos-wait-list"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_width(width)
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(MARGIN))
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                ui.spacing_mut().button_padding = vec2(10.0, 4.0);
                ui.set_width(width);
                let note = |ui: &mut egui::Ui, text: &str| {
                    ui.add(egui::Label::new(RichText::new(text).color(pal.dim).size(12.0)).wrap());
                };
                match &list {
                    None => {
                        ui.label("Looking...");
                    }
                    Some(l) => {
                        ui.add(egui::Label::new(summary(l, &label)).wrap());
                        ui.add_space(8.0);
                        egui::ScrollArea::vertical().max_height(room.y.max(80.0)).show(ui, |ui| {
                            for u in l.uploads.iter().take(MOST) {
                                ui.push_id((&u.name, &u.at), |ui| self.row(ui, pal, u, &label, &mut what, &mut answer));
                            }
                            if l.uploads.len() > MOST {
                                note(ui, &format!("And {} more.", files(l.uploads.len() - MOST)));
                            }
                            yggdrasil_ui::focus::follow(ui);
                        });
                        if l.uploads.iter().any(|u| matches!((&u.at, &u.state), (At::Queue(_), State::Failed(_)))) {
                            note(
                                ui,
                                &format!(
                                    "To stop an upload without losing the file, unmount {label} in Settings > Cloud Storage. Then you can \
                                     stop it here."
                                ),
                            );
                        }
                    }
                }
                match &self.said {
                    Some(Ok(text)) => _ = ui.add(egui::Label::new(text).wrap()),
                    Some(Err(e)) => _ = ui.add(egui::Label::new(RichText::new(e).color(pal.red)).wrap()),
                    None => {}
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let close = crate::stop::button(ui, true, "Close");
                    if std::mem::take(&mut self.fresh) || crate::stop::free(ctx) {
                        close.request_focus();
                    }
                    if close.clicked() {
                        answer = Some(Answer::Close);
                    }
                    let again: Vec<PathBuf> = list.iter().flat_map(|l| &l.uploads).filter(|u| u.retry).map(|u| u.name.clone()).collect();
                    if again.len() > 1 && crate::stop::button(ui, self.doing.is_none(), "Retry all").clicked() {
                        what = Some(Do::Retry(again));
                    }
                    if crate::stop::button(ui, true, "Cloud Storage settings").clicked() {
                        answer = Some(Answer::Manage);
                    }
                });
            });
        if let Some(w) = window {
            // nothing behind it can be clicked, and Tab stays in it
            ctx.memory_mut(|m| m.set_modal_layer(w.response.layer_id));
        }
        if let Some(what) = what {
            self.act(ctx, what);
        }
        answer
    }

    fn row(&mut self, ui: &mut egui::Ui, pal: &Palette, u: &Upload, label: &str, what: &mut Option<Do>, answer: &mut Option<Answer>) {
        let sure = self.sure.as_ref().is_some_and(|(name, at)| *name == u.name && *at == u.at);
        let name = u.name.file_name().unwrap_or(u.name.as_os_str()).to_string_lossy().into_owned();
        let (facts, state) = (facts(u), self.state(u, label));
        let free = self.doing.is_none();
        let button = |ui: &mut egui::Ui, text: &str, does: &str| {
            let r = crate::stop::button(ui, free, text);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, free, format!("{does} {name}")));
            r
        };
        let color = if matches!(u.state, State::Failed(_)) { pal.red } else { pal.dim };
        // (as high as its words were the last time)
        let high = ui.scope_id().with("high");
        let size = vec2(ui.available_width(), ui.data(|d| d.get_temp(high)).unwrap_or(40.0));
        let whole = ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Min), |ui| {
            // a stop for Tab before its buttons: a file that nothing can be done about is reached as well, and heard with all that is said
            let r = ui.interact(ui.max_rect(), ui.scope_id().with("file"), Sense::focusable_noninteractive());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{name}, {facts}. {state}")));
            if !sure {
                if u.retry && button(ui, "Retry", "Retry").clicked() {
                    *what = Some(Do::Retry(vec![u.name.clone()]));
                }
                if u.keep.is_some() && button(ui, "Stop uploading...", "Stop uploading").clicked() {
                    *what = Some(Do::Ask(u.name.clone(), u.at.clone()));
                }
                if let At::File(file) = &u.at {
                    if button(ui, "Open folder", "Open the folder of").clicked() {
                        *answer = Some(Answer::Open(file.clone()));
                    }
                }
                ui.add_space(8.0);
            }
            let words = ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(&name).strong()).truncate()).on_hover_text(u.name.to_string_lossy());
                ui.add(egui::Label::new(RichText::new(&facts).color(pal.dim).size(12.0)).truncate());
                ui.add(egui::Label::new(RichText::new(&state).color(color).size(12.5)).wrap());
                ui.min_rect().height()
            });
            words.inner
        });
        ui.data_mut(|d| d.insert_temp(high, whole.inner));
        if let Some(to) = u.keep.as_ref().filter(|_| sure) {
            let text = format!(
                "Stop uploading it? The file is moved to {} and stays on this computer only. What {label} has of it stays as it is. \
                 Nothing is deleted.",
                held::short(to)
            );
            ui.add_space(4.0);
            ui.add(egui::Label::new(text).wrap());
            ui.add_space(4.0);
            // in a line of its own: a double click on the button above hits neither
            ui.horizontal(|ui| {
                let cancel = button(ui, "Cancel", "Go on uploading");
                if std::mem::take(&mut self.asked) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    *what = Some(Do::Cancel);
                }
                if button(ui, "Move it and stop", "Move to this computer and stop uploading").clicked() {
                    *what = Some(Do::Keep(Box::new(u.clone())));
                }
            });
        }
        ui.add_space(12.0);
    }

    fn state(&self, u: &Upload, label: &str) -> String {
        match &u.state {
            State::Failed(cause) => cause.text(label, self.keeps_drafts),
            State::Uploading => "Uploading now".into(),
            State::Waiting if self.list.as_ref().is_some_and(|l| l.on) => match u.at {
                // the running rclone does not know of it
                At::Cache => "Waits for the drive's next start".into(),
                _ => "Waits for its turn".into(),
            },
            State::Waiting => "Waits for the drive".into(),
        }
    }

    /// Made-up files for the screenshots (`minos FOLDER --demo-uploads[=off]`, debug builds only): the drive is on, or it is off.
    #[cfg(debug_assertions)]
    pub fn demo(drive: Drive, mode: &str) -> Self {
        use uploads::Cause;
        let (on, home) = (mode != "off", dirs::home_dir().unwrap_or_default());
        let ago = |minutes: u64| Some(std::time::SystemTime::now() - Duration::from_secs(minutes * 60));
        let to = home.join("Cloud").join(format!("{} (not uploaded)", drive.label()));
        let upload = |name: &str, size, minutes, state: State| Upload {
            name: name.into(),
            size,
            since: ago(minutes),
            retry: on && matches!(state, State::Failed(_)),
            at: if on { At::Queue(size) } else { At::Cache },
            keep: (!on).then(|| to.clone()),
            state: if on { state } else { State::Waiting },
        };
        let uploads = vec![
            upload("Documents/Taxes 2025.pdf", 2_400_000, 190, State::Failed(Cause::Draft)),
            upload("Photos/Holiday/IMG_2041.jpg", 5_100_000, 42, State::Failed(Cause::Full)),
            upload("Music/Demo tape.flac", 48_000_000, 12, State::Failed(Cause::NoConnection)),
            upload("Videos/Birthday.mp4", 1_900_000_000, 9, State::Uploading),
            upload("Documents/Recipes.md", 14_000, 1, State::Waiting),
        ];
        let mut w = WaitList::with(drive, true, false);
        // it stays as it is
        (w.list, w.next) = (Some(List { on, silent: false, uploads }), Instant::now() + Duration::from_secs(3600));
        w.sure = (!on).then(|| ("Documents/Taxes 2025.pdf".into(), At::Cache));
        w
    }
}

/// How many there are, and what becomes of them.
fn summary(l: &List, label: &str) -> String {
    let (n, failed) = (l.uploads.len(), l.uploads.iter().filter(|u| matches!(u.state, State::Failed(_))).count());
    let mut out = match n {
        0 if l.silent => String::new(),
        0 => return format!("Nothing waits for {label}."),
        1 => "1 file is so far on this computer only.".into(),
        n => format!("{n} files are so far on this computer only."),
    };
    if failed > 0 {
        out += &format!(" {failed} failed.");
    }
    if l.silent {
        out += &format!(" {label} does not say what it still has to upload.");
    } else if !l.on {
        out += &format!(" {label} is off. They go in once it is on.");
    }
    out.trim_start().into()
}

/// "Documents, 2.4 MB, since 2026-12-31 14:05".
fn facts(u: &Upload) -> String {
    let folder = u.name.parent().filter(|p| *p != Path::new("")).map(|p| p.to_string_lossy().into_owned());
    let since = u.since.map(|at| format!("since {}", fmt::local(at)));
    folder.into_iter().chain([listing::human_size(u.size)]).chain(since).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui::{Event, Key};
    use uploads::Cause;
    use yggdrasil_clouddrives::Kind;

    struct Shown {
        ctx: egui::Context,
        list: WaitList,
        /// The roles and names of what was drawn last, and which one has the keyboard.
        parts: Vec<(Role, String)>,
        focus: String,
    }

    impl Shown {
        fn new(on: bool, uploads: Vec<Upload>) -> Shown {
            let drive = Drive { name: "Work".into(), kind: Kind::Remote { provider: "drive".into(), mount: "/nowhere/Work".into() } };
            let mut list = WaitList::with(drive, true, false);
            (list.list, list.next) = (Some(List { on, silent: false, uploads }), Instant::now() + Duration::from_secs(3600));
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut s = Shown { ctx, list, parts: vec![], focus: String::new() };
            s.draw(None);
            s.draw(None);
            s
        }

        fn draw(&mut self, key: Option<Key>) -> Option<Answer> {
            let press =
                |pressed| key.map(|key| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
            let mut answer = None;
            for events in [press(true), press(false), None] {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0)));
                let input = egui::RawInput { screen_rect, events: events.into_iter().collect(), focused: true, ..Default::default() };
                let pal = crate::theme::palette_for(true, None);
                let mut out = self.ctx.run_ui(input, |ui| answer = answer.take().or(self.list.show(ui.ctx(), &pal)));
                out.textures_delta.clear();
                let tree = out.platform_output.accesskit_update.unwrap();
                let name = |n: &egui::accesskit::Node| n.label().or(n.value()).unwrap_or_default().to_string();
                self.focus = tree.nodes.iter().find(|(id, _)| *id == tree.focus).map(|(_, n)| name(n)).unwrap_or_default();
                self.parts = tree.nodes.iter().map(|(_, n)| (n.role(), name(n))).collect();
            }
            answer
        }

        fn says(&self, text: &str) -> bool {
            self.parts.iter().any(|(_, name)| name.contains(text))
        }

        fn buttons(&self) -> Vec<&str> {
            self.parts.iter().filter(|(role, _)| *role == Role::Button).map(|(_, name)| &**name).collect()
        }

        /// Goes there with Tab.
        fn to(&mut self, name: &str) {
            let gone: Vec<String> = (0..40)
                .map_while(|_| {
                    (!self.focus.starts_with(name)).then(|| {
                        self.draw(Some(Key::Tab));
                        self.focus.clone()
                    })
                })
                .collect();
            assert!(self.focus.starts_with(name), "Tab does not get to {name}: {gone:?}");
        }
    }

    fn upload(name: &str, state: State, at: At) -> Upload {
        let keep = (!matches!(at, At::Queue(_))).then(|| "/nowhere/Cloud/Work (not uploaded)".into());
        let retry = matches!(state, State::Failed(_));
        Upload { name: name.into(), size: 2_000_000, since: Some(std::time::UNIX_EPOCH), state, retry, at, keep }
    }

    #[test]
    fn the_keyboard_and_a_screen_reader_get_to_each_file_and_all_that_can_be_done() {
        let mut s = Shown::new(
            true,
            vec![
                upload("Docs/a.txt", State::Failed(Cause::Full), At::Queue(1)),
                upload("b.txt", State::Failed(Cause::NoAnswer), At::File("/nowhere/b.txt".into())),
                upload("c.txt", State::Waiting, At::Queue(2)),
            ],
        );
        assert_eq!(s.focus, "Close");
        assert!(s.says("3 files are so far on this computer only. 2 failed."), "{:?}", s.parts);
        assert!(s.says("To stop an upload without losing the file, unmount Work"), "{:?}", s.parts);
        let mut buttons = s.buttons();
        buttons.sort();
        // what cannot be done is not there, and not there greyed out either
        let can = [
            "Close",
            "Cloud Storage settings",
            "Open the folder of b.txt",
            "Retry a.txt",
            "Retry all",
            "Retry b.txt",
            "Stop uploading b.txt",
        ];
        assert_eq!(buttons, can);
        let since = fmt::local(std::time::UNIX_EPOCH);
        let heard = format!("a.txt, Docs, {}, since {since}. ", listing::human_size(2_000_000));
        s.to(&heard);
        assert!(s.focus.ends_with("There is no room left in Work."), "{}", s.focus);
        s.to("c.txt, ");
        for button in can {
            s.to(button);
        }
        s.to("b.txt, ");
        s.draw(Some(Key::Tab));
        assert_eq!(s.focus, "Retry b.txt", "the file comes before what can be done with it");
        // it is asked first, and Escape is the way back from that
        s.to("Stop uploading b.txt");
        s.draw(Some(Key::Enter));
        assert!(s.says("Nothing is deleted") && s.says("/nowhere/Cloud/Work (not uploaded)"), "{:?}", s.parts);
        assert!(s.list.doing.is_none() && s.buttons().contains(&"Move to this computer and stop uploading b.txt"));
        assert_eq!(s.focus, "Go on uploading b.txt");
        assert!(s.draw(Some(Key::Escape)).is_none());
        assert!(!s.says("Nothing is deleted"));
        // the made-up drive has no rclone
        s.to("Retry a.txt");
        s.draw(Some(Key::Enter));
        let t = Instant::now();
        while !s.says("The drive's rclone does not answer.") {
            assert!(t.elapsed() < Duration::from_secs(20), "{:?}", s.parts);
            std::thread::sleep(Duration::from_millis(10));
            s.draw(None);
        }
        assert!(matches!(s.draw(Some(Key::Escape)), Some(Answer::Close)));
    }

    /// The list changes by itself while it is read: a file is in, another one waits no more.
    #[test]
    fn the_keyboard_stays_where_it_is_when_the_list_changes() {
        let file = |name: &str| upload(name, State::Failed(Cause::Full), At::File(format!("/nowhere/{name}").into()));
        let first = || upload("a.txt", State::Failed(Cause::Full), At::Queue(1));
        for at in ["Stop uploading c.txt", "c.txt, ", "Cloud Storage settings", "Close"] {
            let mut s = Shown::new(true, vec![first(), file("b.txt"), file("c.txt")]);
            s.to(at);
            // without the first file, the note about it, and "Retry" on the last one
            for uploads in
                [vec![file("b.txt"), file("c.txt")], vec![Upload { retry: false, ..file("c.txt") }], vec![first(), file("c.txt")]]
            {
                s.list.list = Some(List { on: true, silent: false, uploads });
                s.draw(None);
                assert!(s.focus.starts_with(at), "{at}: {}", s.focus);
            }
        }
    }

    #[test]
    fn what_becomes_of_the_files_is_told() {
        let waits = |n| vec![upload("a.txt", State::Waiting, At::Cache); n];
        for (on, silent, n, want) in [
            (true, false, 0, "Nothing waits for Work."),
            (true, true, 0, "Work does not say what it still has to upload."),
            (true, false, 1, "1 file is so far on this computer only."),
            (false, false, 2, "2 files are so far on this computer only. Work is off. They go in once it is on."),
        ] {
            assert_eq!(summary(&List { on, silent, uploads: waits(n) }, "Work"), want);
        }
        let s = Shown::new(false, waits(1));
        assert!(s.says("Waits for the drive") && !s.says("unmount Work") && !s.buttons().iter().any(|b| b.starts_with("Retry")));
    }
}
