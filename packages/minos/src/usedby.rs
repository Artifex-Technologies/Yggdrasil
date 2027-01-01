//! The pop-up that says which programs use a file, a folder or a drive (YGG-61), and lets them be shown or ended. It comes from the
//! right-click menu, and by itself when a drive is not taken out because something still uses it.

use crate::theme::Palette;
use eframe::egui::{self, vec2, Align, Align2, Layout, RichText};
use minos_core::inuse::{self, Found, Proc, User, Win};
use minos_core::{devices, places};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// How often it looks again while it is open.
const AGAIN: Duration = Duration::from_secs(2);

/// The drive it is about. Another one can get its name once it is pulled out.
pub struct Drive {
    name: String,
    /// One of its partitions, and what tells that from the one that gets its name later.
    part: PathBuf,
    identity: Option<String>,
    /// It was to be taken out.
    eject: bool,
}

impl Drive {
    pub fn new(d: &places::Disk, eject: bool) -> Self {
        let part = Path::new("/dev").join(d.parts.iter().find(|p| !p.mounts.is_empty()).map_or(&d.name, |p| &p.name));
        Drive { name: d.name.clone(), identity: devices::identity(&part), part, eject }
    }

    fn there(&self) -> bool {
        self.identity.is_none() || devices::identity(&self.part) == self.identity
    }
}

pub struct UsedBy {
    /// What it is about, as it is called.
    name: String,
    paths: Vec<PathBuf>,
    drive: Option<Drive>,
    found: Option<Found>,
    looking: Option<Receiver<Found>>,
    looked: Instant,
    /// The one that is about to be ended: a second click does it. (Its helpers may come and go meanwhile.)
    sure: Option<Proc>,
    ending: Option<Receiver<Result<(), String>>>,
    said: Option<String>,
    /// How often a window was shown: of a program with several, the next one comes each time.
    shown: usize,
    fresh: bool,
}

pub enum Answer {
    Close,
    Eject(String),
    /// The drive is not there any more: what it was called.
    Gone(String),
}

/// The windows on the desktop, with whose they are; none on another one than ours.
fn windows() -> Vec<Win> {
    let all = yggdrasil_wm::Desk::detect().map(|d| d.windows()).unwrap_or_default();
    all.into_iter().filter_map(|w| Some(Win { id: w.id, pid: w.pid?, app: w.class, title: w.title })).collect()
}

impl UsedBy {
    pub fn new(ctx: &egui::Context, name: String, paths: Vec<PathBuf>, drive: Option<Drive>) -> Self {
        let mut u = UsedBy {
            name,
            paths,
            drive,
            found: None,
            looking: None,
            looked: Instant::now(),
            sure: None,
            ending: None,
            said: None,
            shown: 0,
            fresh: true,
        };
        u.look(ctx);
        u
    }

    fn look(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let (ctx, paths) = (ctx.clone(), self.paths.clone());
        std::thread::spawn(move || {
            let _ = tx.send(inuse::look(&paths, &windows()));
            ctx.request_repaint();
        });
        self.looking = Some(rx);
    }

    fn end(&mut self, ctx: &egui::Context, user: User) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(inuse::end(&user.procs).map_err(|e| format!("Could not end {}: {e}", user.name)));
            ctx.request_repaint();
        });
        (self.ending, self.said) = (Some(rx), None);
    }

    /// What the threads found out, and the next look.
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(f) = self.looking.as_ref().and_then(|rx| rx.try_recv().ok()) {
            // the one that was asked about has gone by itself
            self.sure = self.sure.filter(|s| f.users.iter().any(|u| u.first == *s));
            (self.found, self.looking, self.looked) = (Some(f), None, Instant::now());
        }
        if let Some(r) = self.ending.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.ending, self.said) = (None, r.err());
            self.look(ctx);
        }
        if self.looking.is_none() {
            match AGAIN.checked_sub(self.looked.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.look(ctx),
            }
        }
    }

    /// Shows it in the middle of the window, which waits behind it. Returns the answer once there is one.
    pub fn show(&mut self, ctx: &egui::Context, pal: &Palette) -> Option<Answer> {
        if self.drive.as_ref().is_some_and(|d| !d.there()) {
            return Some(Answer::Gone(std::mem::take(&mut self.name)));
        }
        self.poll(ctx);
        let eject = self.drive.as_ref().filter(|d| d.eject).map(|d| d.name.clone());
        let mut answer = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)).then_some(Answer::Close);
        let room = ctx.content_rect().size() - vec2(40.0, 190.0);
        let width = room.x.min(460.0);
        let title = if eject.is_some() { "Still in use" } else { "Programs using it" };
        let window = egui::Window::new(title)
            .id(egui::Id::unique("minos-used-by"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_width(width)
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                ui.set_width(width);
                ui.add(egui::Label::new(RichText::new(&self.name).strong()).truncate());
                ui.add_space(6.0);
                match self.found.clone() {
                    None => {
                        ui.label("Looking...");
                    }
                    Some(f) => {
                        egui::ScrollArea::vertical().max_height(room.y).min_scrolled_height(room.y).show(ui, |ui| {
                            for u in &f.users {
                                ui.push_id(u.first, |ui| self.user(ui, pal, u));
                            }
                            for o in &f.others {
                                ui.label(o);
                                ui.add_space(6.0);
                            }
                            if f.users.is_empty() && f.others.is_empty() {
                                ui.label(match (f.closed.is_empty(), &eject) {
                                    (false, _) => "None of the programs that can be looked into uses it.",
                                    (true, Some(_)) => "None of your programs uses it any more.",
                                    (true, None) => "None of your programs uses it.",
                                });
                                ui.add_space(4.0);
                            }
                            yggdrasil_ui::focus::follow(ui);
                        });
                    }
                }
                if let Some(e) = &self.said {
                    ui.add(egui::Label::new(RichText::new(e).color(pal.red)).wrap());
                }
                let mut note: String =
                    "Programs of the system and of other accounts are not listed: Linux does not show what they have open.".into();
                if let Some(f) = self.found.as_ref().filter(|f| !f.closed.is_empty()) {
                    note += &format!(" Nor does it for these of yours: {}.", f.closed.join(", "));
                }
                ui.add(egui::Label::new(RichText::new(note).color(pal.dim).size(11.5)).wrap());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let close = crate::stop::button(ui, true, "Close");
                    if std::mem::take(&mut self.fresh) || crate::stop::free(ctx) {
                        close.request_focus();
                    }
                    if close.clicked() {
                        answer = Some(Answer::Close);
                    }
                    if let Some(d) = eject {
                        if crate::stop::button(ui, true, "Eject again").clicked() {
                            answer = Some(Answer::Eject(d));
                        }
                    }
                });
            });
        if let Some(w) = window {
            // nothing behind it can be clicked, and Tab stays in it
            ctx.memory_mut(|m| m.set_modal_layer(w.response.layer_id));
        }
        answer
    }

    fn user(&mut self, ui: &mut egui::Ui, pal: &Palette, u: &User) {
        let sure = self.sure == Some(u.first);
        let named = |r: &egui::Response, does: &str| {
            let name = format!("{does} {}", u.name);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        };
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), Layout::right_to_left(Align::Center), |ui| {
            if sure {
                // where "End" was: a double click there ends nothing
                let keep = ui.button("Keep it");
                let end = ui.button(RichText::new("End it").color(pal.red));
                named(&end, "End for good:");
                if end.clicked() {
                    self.sure = None;
                    self.end(ui.ctx(), u.clone());
                } else if keep.clicked() {
                    self.sure = None;
                }
            } else {
                if u.can_end {
                    let end = ui.add_enabled(self.ending.is_none(), egui::Button::new("End"));
                    named(&end, "End");
                    if end.clicked() {
                        self.sure = Some(u.first);
                    }
                }
                if !u.windows.is_empty() {
                    let show = ui.button("Show");
                    named(&show, "Show");
                    if show.clicked() {
                        let id = u.windows[self.shown % u.windows.len()].id.clone();
                        self.shown += 1;
                        std::thread::spawn(move || yggdrasil_wm::Desk::detect().is_some_and(|d| d.focus_window(&id)));
                    }
                }
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(&u.name).truncate());
                let does = match (sure, u.procs.len(), &u.windows[..]) {
                    (true, 1, _) => "What is not saved in it is lost".into(),
                    (true, n, _) => format!("What is not saved in it is lost ({n} processes)"),
                    (_, _, [w]) if !w.title.is_empty() && w.title != u.name => format!("{}. Window: {}", u.does(), w.title),
                    // which of them it is about cannot be told
                    (_, _, w) if w.len() > 1 => format!("{}. In one of {} windows", u.does(), w.len()),
                    _ => u.does(),
                };
                ui.add(egui::Label::new(RichText::new(does).color(pal.dim).size(12.0)).truncate()).on_hover_text(u.all());
            });
        });
        ui.add_space(6.0);
    }
}
