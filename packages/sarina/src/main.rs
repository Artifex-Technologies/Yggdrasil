//! Sarina's own window on Yggdrasil: the conversation (streamed text, tool calls that fold open, checks and cautions),
//! approval cards, the conversations list, memory review and tiers. It talks only to Sarina's local interface,
//! the socket `$XDG_RUNTIME_DIR/labyrinth-sarina/app.sock`, never a port, and it cannot give Sarina more than the host
//! offers: a card shows the host's own answers, and nothing here asks for a password.
//!
//! Every text from the host is drawn through `visible::written_out`, so nothing it holds is hidden from me. A view or
//! control shows only when the host's hello lists its op; a missing one is not shown at all.
//!
//!   yggdrasil-sarina          the window (running it again closes it)
//!   yggdrasil-sarina --demo   with the `demo` feature only (tests, screenshots): the window on a stand-in host with a
//!                             made-up run waiting on a card

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, PointerButton, RichText, Sense, Stroke,
    StrokeKind,
};
use yggdrasil_sarina::client::{self, Client, Down};
use yggdrasil_sarina::model::{Card, Item, Link, Model, NoteKind};
use yggdrasil_sarina::proto::{self, Effect, Origin, SessionRow};
#[cfg(feature = "demo")]
use yggdrasil_sarina::standin;
use yggdrasil_sarina::visible;
use yggdrasil_ui::chrome;
use yggdrasil_ui::theme::{self, Palette};

mod map;
mod notes_page;

const APP_ID: &str = "yggdrasil-sarina";
/// How long a card's answers take no press after the card is first drawn, and after the window gains focus or is shown again
/// while a card is open: a run decides when a card comes, so a click or key meant for something else (Send, a tool row, a
/// conversation) must not land on "Allow once" in the moment it appears.
const ARM_SECONDS: f64 = 0.7;
/// The room for the access tier and the dot of the link, at the end of the title row.
const STATUS: f32 = 150.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Conversation,
    Memory,
    Tiers,
}

/// What a click asked for, done after the frame's drawing (the drawing only reads the model).
enum Act {
    Send,
    Stop,
    Answer(String, String),
    Continue(String),
    AskDelete(String),
    Delete(String),
    Search,
    Review(String, bool),
    Retry,
    /// Settings, at its Security page: where Sarina is released
    Security,
    /// one of Sarina's notes
    OpenNote(String),
    CloseNote,
    SaveNote,
    /// the file of the open note, in the desktop's own Notes
    InNotes(PathBuf),
}

struct App {
    model: Model,
    /// none when there is no socket of this account's to try (`proto::socket_path` said why)
    client: Option<Client>,
    pal: Palette,
    view: View,
    draft: String,
    search: String,
    /// the reason typed for a plan sent back, by card
    reasons: HashMap<String, String>,
    confirm_delete: Option<String>,
    /// this account's home folder
    home: PathBuf,
    /// the folder Sarina works in, and what is said about it ([`place_words`])
    place: (String, Option<(String, bool)>),
    /// when each card was first drawn, on the window's own clock (egui's input time), never the host's
    card_seen: HashMap<String, f64>,
    /// when the window last gained focus or was shown again while a card was open (the same clock)
    regained: f64,
    /// the window's focus and visibility in the last frame
    was_focused: bool,
    was_hidden: bool,
    /// the page with Sarina's notes
    notes: notes_page::Page,
    /// the demo's stand-in host, kept running while the window is open (it stops when dropped)
    #[cfg(feature = "demo")]
    _stand_in: Option<(standin::StandIn, PathBuf)>,
}

impl App {
    fn new(ctx: &egui::Context, socket: Result<PathBuf, String>) -> App {
        let mut model = Model::new();
        let client = match socket {
            Ok(path) => {
                let waker = ctx.clone();
                Some(client::start(path, yggdrasil_ui::contained::lock(), Arc::new(move || waker.request_repaint())))
            }
            Err(why) => {
                model.link = Link::Down(Down::Unsafe(why));
                None
            }
        };
        let dark = theme::system_dark();
        let accent = theme::system_accent();
        theme::apply(ctx, dark, accent);
        App {
            model,
            client,
            pal: theme::palette_for(dark, accent),
            view: View::Conversation,
            draft: String::new(),
            search: String::new(),
            reasons: HashMap::new(),
            confirm_delete: None,
            home: std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default(),
            place: (String::new(), None),
            card_seen: HashMap::new(),
            regained: f64::NEG_INFINITY,
            was_focused: false,
            was_hidden: false,
            notes: notes_page::Page::default(),
            #[cfg(feature = "demo")]
            _stand_in: None,
        }
    }

    /// The link's lines into the model, and the model's requests out to the link.
    fn pump(&mut self) {
        let Some(client) = &self.client else {
            self.model.take_outbox();
            return;
        };
        while let Ok(x) = client.rx.try_recv() {
            self.model.on_inbound(x);
        }
        for line in self.model.take_outbox() {
            client.send(line);
        }
    }

    /// Whether the host answers what `view` needs (the conversation is always there).
    fn offered(&self, view: View) -> bool {
        match view {
            View::Conversation => true,
            View::Memory => self.model.offers(proto::OP_MEMORY) || self.model.offers(proto::OP_NOTES),
            View::Tiers => self.model.offers(proto::OP_TIERS),
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Send => {
                if self.model.send(&self.draft) {
                    self.draft.clear();
                }
            }
            Act::Stop => self.model.stop(),
            Act::Answer(id, decision) => {
                let reason = self.reasons.get(&id).cloned().unwrap_or_default();
                self.model.answer(&id, &decision, &reason);
            }
            Act::Continue(id) => {
                self.view = View::Conversation;
                self.model.continue_session(&id);
            }
            Act::AskDelete(id) => self.confirm_delete = Some(id),
            Act::Delete(id) => {
                self.confirm_delete = None;
                self.model.delete_session(&id);
            }
            Act::Search => self.model.search(&self.search),
            Act::Review(id, keep) => self.model.review_memory(&id, keep),
            // (first the question what becomes of a draft with changes: `leave_note`)
            Act::OpenNote(path) => {
                if self.model.vault.draft.as_ref().is_none_or(|d| d.path != path) {
                    self.notes.leave = Some(notes_page::Leave::Open(path));
                }
            }
            Act::CloseNote => self.notes.leave = Some(notes_page::Leave::Close),
            Act::SaveNote => self.model.save_note(),
            Act::InNotes(file) => {
                if file.is_absolute() && file.extension().is_some_and(|e| e == "md") && file.is_file() {
                    start(std::process::Command::new("saga").arg(file));
                }
            }
            Act::Retry => {
                if let Some(c) = &self.client {
                    self.model.link = Link::Connecting;
                    c.retry();
                }
            }
            Act::Security => start(std::process::Command::new("yggdrasil-settings").arg("security")),
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let pal = self.pal;
        let mut acts: Vec<Act> = Vec::new();
        // focus gained, or shown again, while a card is open: its answers wait again
        let (focused, hidden) = ctx.input(|i| (i.focused, i.viewport().minimized == Some(true) || i.viewport().occluded == Some(true)));
        if ((focused && !self.was_focused) || (self.was_hidden && !hidden)) && self.model.waiting_cards() > 0 {
            self.regained = ctx.input(|i| i.time);
        }
        (self.was_focused, self.was_hidden) = (focused, hidden);
        // (a lost link offers nothing: the page stays for when it is back)
        if self.model.link == Link::Up && !self.offered(self.view) {
            self.view = View::Conversation;
        }

        egui::Panel::left("conversations")
            .default_size(250.0)
            .resizable(false)
            .frame(Frame::new().fill(pal.sidebar).inner_margin(Margin::symmetric(10, 12)))
            .show(ui, |ui| self.sidebar(ui, &pal, &mut acts));

        if self.model.link == Link::Up && (self.view == View::Conversation || self.model.notice.is_some()) {
            egui::Panel::bottom("composer")
                .frame(Frame::new().fill(pal.bg).inner_margin(Margin { left: 16, right: 12, top: 8, bottom: 12 }))
                .show(ui, |ui| {
                    if let Some(n) = &self.model.notice {
                        ui.label(RichText::new(vis(n)).color(pal.amber));
                        ui.add_space(4.0);
                    }
                    if self.view == View::Conversation {
                        self.composer(ui, &pal, &mut acts);
                    }
                });
        }

        egui::CentralPanel::default().frame(Frame::new().fill(pal.bg).inner_margin(Margin { left: 16, right: 8, top: 6, bottom: 4 })).show(
            ui,
            |ui| {
                self.title_row(ui, &pal);
                ui.add_space(4.0);
                ui.separator();
                match &self.model.link {
                    Link::Up => match self.view {
                        View::Conversation => self.conversation(ui, &pal, &mut acts),
                        View::Memory => self.memory(ui, &pal, &mut acts),
                        View::Tiers => self.tiers(ui, &pal),
                    },
                    Link::Connecting => {
                        ui.add_space(60.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new("Connecting to Sarina…").color(pal.dim)));
                    }
                    Link::Down(why) => down(ui, &pal, why, &mut acts),
                }
            },
        );

        self.leave_note(&ctx, &pal, &mut acts);
        if let Some(id) = self.confirm_delete.clone() {
            let preview = self.model.sessions.iter().find(|s| s.id == id).map(|s| vis(&s.preview)).unwrap_or_default();
            let r = egui::Modal::new(egui::Id::unique("confirm-delete")).show(&ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new("Delete this conversation?").size(16.0).strong());
                ui.add_space(6.0);
                ui.label(RichText::new(preview).color(pal.dim));
                ui.add_space(6.0);
                ui.label("Sarina's saved copy and its notes will be deleted. This can't be undone.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let delete = egui::Button::new(RichText::new("Delete").color(pal.on(pal.red_fill)))
                        .fill(pal.red_fill)
                        .min_size(vec2(90.0, 32.0));
                    if ui.add(delete).clicked() {
                        acts.push(Act::Delete(id.clone()));
                    }
                    if ui.add(framed(&pal, "Cancel").min_size(vec2(90.0, 32.0))).clicked() {
                        self.confirm_delete = None;
                    }
                });
            });
            if r.should_close() {
                self.confirm_delete = None;
            }
        }

        for a in acts {
            self.act(a);
        }
        // what need not wait for an answer is done in this frame
        if self.notes.leave.is_some() && !self.model.vault.unsaved() {
            self.leave_note(&ctx, &pal, &mut Vec::new());
        }
    }

    fn title_row(&self, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            // (as high as all of the row: the title stands in its middle)
            ui.set_min_height(30.0);
            let title = match self.view {
                View::Conversation => "Sarina",
                View::Memory => "Memory",
                View::Tiers => "Tiers",
            };
            ui.label(RichText::new(title).size(18.0).strong());
            if self.view == View::Conversation && self.model.origin == Origin::Voice {
                ui.label(RichText::new("(voice)").color(pal.dim));
            }
            let end = chrome::end_width(ui);
            let gaps = if end > 0.0 { 2.0 } else { 1.0 } * ui.spacing().item_spacing.x;
            chrome::drag_area(ui, ui.available_width() - end - STATUS - gaps);
            // the tier in force and a dot for the link: green ready, the accent while Sarina works, amber while a card waits
            let (dot, what) = match &self.model.link {
                Link::Up if self.model.waiting_cards() > 0 => (pal.amber, "Waiting for your answer"),
                Link::Up if self.model.run.is_some() || self.model.starting => (pal.accent, "Working"),
                Link::Up => (pal.green, "Connected"),
                _ => (pal.dim, "Not connected"),
            };
            ui.allocate_ui_with_layout(vec2(STATUS, 30.0), Layout::right_to_left(Align::Center), |ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 5.0, dot);
                resp.on_hover_text(what);
                if let Some(t) = self.model.access_tier {
                    ui.label(RichText::new(format!("Access tier {t}")).color(pal.dim)).on_hover_text("Current access tier");
                }
            });
            chrome::window_controls(ui, pal);
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>) {
        chrome::sidebar_start(ui, pal);
        ui.label(RichText::new("Conversations").size(17.0).strong());
        ui.add_space(8.0);
        let up = self.model.link == Link::Up;
        let r = ui.add_enabled(
            up,
            egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)),
        );
        let r = r.accessible_name("Search conversations");
        if r.changed() {
            acts.push(Act::Search);
        }
        ui.add_space(6.0);
        // what the host answers, top to bottom
        let memory = match self.model.memory.len() {
            0 => "Memory".to_owned(),
            n => format!("Memory ({n})"),
        };
        let entries: Vec<(View, String)> =
            [(View::Memory, memory), (View::Tiers, "Tiers".into())].into_iter().filter(|(v, _)| self.offered(*v)).collect();
        let back = self.view != View::Conversation;
        let nav_h = (entries.len() + usize::from(back)) as f32 * 34.0 + 12.0;
        let delete = self.model.offers(proto::OP_SESSION_DELETE);
        egui::ScrollArea::vertical().max_height((ui.available_height() - nav_h).max(60.0)).auto_shrink([false, false]).show(ui, |ui| {
            if up && self.model.sessions.is_empty() {
                ui.label(
                    RichText::new(if self.search.trim().is_empty() { "No conversations yet." } else { "No matching conversations." })
                        .color(pal.dim),
                );
            }
            // the open conversation on top, under Now; the rest under Earlier
            let open = &self.model.session_id;
            let now = self.model.sessions.iter().find(|s| !open.is_empty() && &s.id == open);
            if let Some(s) = now {
                group(ui, pal, "Now");
                session_row(ui, pal, s, self.view == View::Conversation, delete, acts);
            }
            let mut earlier = self.model.sessions.iter().filter(|s| open.is_empty() || &s.id != open).peekable();
            if earlier.peek().is_some() {
                group(ui, pal, "Earlier");
            }
            for s in earlier {
                session_row(ui, pal, s, false, delete, acts);
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            // bottom up: the first entry ends up on top
            for (v, name) in entries.iter().rev() {
                if nav(ui, pal, self.view == *v, name).clicked() {
                    self.view = *v;
                }
            }
            if back && nav(ui, pal, false, "Back to the conversation").clicked() {
                self.view = View::Conversation;
            }
        });
    }

    fn composer(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>) {
        let working = self.model.run.is_some() || self.model.starting;
        ui.horizontal(|ui| {
            let button_w = 70.0;
            let edit = egui::TextEdit::multiline(&mut self.draft)
                .hint_text("Message Sarina")
                .desired_rows(2)
                .desired_width(ui.available_width() - button_w - 8.0)
                .margin(vec2(10.0, 8.0))
                // Enter sends; Shift + Enter starts a new line
                .return_key(Some(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::Enter)));
            let r = ui.add(edit).accessible_name("Message to Sarina");
            let enter = r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
            if working {
                if ui.add_sized(vec2(button_w, 32.0), egui::Button::new("Stop")).on_hover_text("Stop what Sarina is doing").clicked() {
                    acts.push(Act::Stop);
                }
            } else {
                let can = self.model.can_send() && !self.draft.trim().is_empty();
                let send = ui.add_enabled(can, egui::Button::new("Send").min_size(vec2(button_w, 32.0)));
                if send.clicked() || (enter && can) {
                    acts.push(Act::Send);
                }
            }
        });
        if self.place.0 != self.model.workspace {
            let words = place_words(&self.model.workspace, &self.home);
            self.place = (self.model.workspace.clone(), words);
        }
        if let Some((words, asked)) = &self.place.1 {
            ui.add_space(4.0);
            let why = if *asked && self.model.may_write { ASKED_THERE } else { "" };
            ui.label(RichText::new(format!("{}{why}", vis(words))).size(11.5).color(pal.dim));
        }
    }

    fn conversation(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>) {
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(6.0);
            if self.model.items.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("Send Sarina a message to get started.").color(pal.dim)));
            }
            // room for a frame's margins and line, and the scroll bar
            let width = (ui.available_width() - 40.0).min(820.0);
            let waiting = self.model.waiting_tools();
            for item in &self.model.items {
                match item {
                    Item::Me(text) => {
                        Frame::new().fill(pal.hover).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 8)).show(
                            ui,
                            |ui| {
                                ui.set_max_width(width);
                                ui.label(RichText::new("You").size(11.5).color(pal.dim));
                                ui.label(vis(text));
                            },
                        );
                    }
                    Item::Sarina { text, draft, replaced } => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Sarina").size(11.5).color(pal.accent));
                            if *draft {
                                ui.label(RichText::new("writing…").size(11.5).color(pal.dim));
                            }
                            if *replaced {
                                ui.label(RichText::new("corrected").size(11.5).color(pal.green));
                            }
                        });
                        ui.scope(|ui| {
                            ui.set_max_width(width);
                            ui.label(vis(text));
                        });
                    }
                    Item::Tool { id, name, effect, what, output, ok, running } => {
                        let state = if waiting.contains(id) {
                            ToolState::Waiting
                        } else if *running {
                            ToolState::Running
                        } else {
                            ToolState::Done(*ok)
                        };
                        tool(ui, pal, id, name, *effect, what, output, state)
                    }
                    Item::Note(kind, text) => {
                        let color = match kind {
                            NoteKind::Check => pal.green,
                            NoteKind::Caution => pal.amber,
                            NoteKind::Info => pal.dim,
                            NoteKind::Error => pal.red,
                        };
                        let lead = match kind {
                            NoteKind::Check => "Checked: ",
                            NoteKind::Caution => "Caution: ",
                            NoteKind::Info => "",
                            NoteKind::Error => "Error: ",
                        };
                        ui.label(RichText::new(format!("{lead}{}", vis(text))).size(12.0).color(color));
                    }
                    Item::Card(id) => {
                        if let Some(c) = self.model.cards.get(id) {
                            let armed = c.resolved.is_some() || armed(ui.ctx(), &mut self.card_seen, self.regained, id);
                            let reason = self.reasons.entry(id.clone()).or_default();
                            card(ui, pal, c, reason, width, armed, acts);
                        }
                    }
                }
                ui.add_space(6.0);
            }
        });
    }

    /// What Sarina proposes to remember; beside the notes when Sarina has any (`notes_page.rs`).
    fn review(&mut self, ui: &mut egui::Ui, pal: &Palette, acts: &mut Vec<Act>) {
        ui.label(RichText::new("Things Sarina wants to remember. Nothing is saved until you choose Keep.").color(pal.dim));
        ui.add_space(8.0);
        if let Some(e) = &self.model.memory_error {
            ui.label(RichText::new(format!("Couldn't load the review queue: {}", vis(e))).color(pal.amber));
        }
        if self.model.memory.is_empty() && self.model.memory_error.is_none() {
            ui.label("Nothing to review.");
        }
        let review = self.model.offers(proto::OP_MEMORY_REVIEW);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for m in &self.model.memory {
                Frame::new()
                    .fill(pal.field)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_max_width(760.0);
                        let what = match m.action.as_str() {
                            "replace" => "Change",
                            "remove" => "Forget",
                            _ => "Remember",
                        };
                        ui.label(RichText::new(format!("{what} ({})", vis(&m.scope))).size(11.5).color(pal.dim));
                        // a `remove` names only what goes (its content is null); a `replace` both
                        if m.action == "remove" {
                            ui.label(vis(&m.old_text));
                        } else if !m.old_text.is_empty() {
                            ui.label(RichText::new(format!("Instead of: {}", vis(&m.old_text))).color(pal.dim));
                        }
                        if !m.content.is_empty() {
                            ui.label(vis(&m.content));
                        }
                        if !m.rationale.is_empty() {
                            ui.label(RichText::new(format!("Why: {}", vis(&m.rationale))).size(12.0).color(pal.dim));
                        }
                        if !review {
                            return;
                        }
                        ui.add_space(4.0);
                        let short: String = vis(&m.content).chars().chain(vis(&m.old_text).chars()).take(60).collect();
                        ui.horizontal(|ui| {
                            if ui.button("Keep").accessible_name(format!("Keep: {short}")).clicked() {
                                acts.push(Act::Review(m.id.clone(), true));
                            }
                            if ui.button("Discard").accessible_name(format!("Discard: {short}")).clicked() {
                                acts.push(Act::Review(m.id.clone(), false));
                            }
                        });
                    });
                ui.add_space(8.0);
            }
        });
    }

    fn tiers(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let m = &self.model;
        let yes = |b: bool| if b { "yes" } else { "no" };
        match m.access_tier {
            Some(t) => {
                ui.label(format!("Current access tier: {t}. Change files: {}. Run commands: {}.", yes(m.may_write), yes(m.may_shell)))
            }
            None => ui.label("The current access tier isn't known."),
        };
        ui.label(RichText::new("Sarina gains access through training, not from this window.").color(pal.dim));
        if !m.model_name.is_empty() {
            ui.label(RichText::new(format!("Model: {}", vis(&m.model_name))).color(pal.dim));
        }
        ui.add_space(10.0);
        let Some(t) = &m.tiers else {
            ui.label(RichText::new("Loading…").color(pal.dim));
            return;
        };
        if let Some(e) = &t.error {
            ui.label(RichText::new(format!("Couldn't load the tiers: {}", vis(e))).color(pal.amber));
        }
        for w in &t.warnings {
            ui.label(RichText::new(vis(w)).color(pal.amber));
        }
        if let Some(p) = &t.pressure {
            ui.label(RichText::new(vis(p)).color(pal.dim));
        }
        if !t.configured && t.error.is_none() {
            ui.label("Only the local model is set up.");
        }
        egui::Grid::new("tiers").num_columns(4).spacing([24.0, 8.0]).striped(true).show(ui, |ui| {
            for h in ["Tier", "Model", "State", "Data it can see"] {
                ui.label(RichText::new(h).size(11.5).color(pal.dim));
            }
            ui.end_row();
            for tier in &t.list {
                ui.label(RichText::new(vis(&tier.name)).strong());
                ui.label(vis(&tier.model));
                let (state, color) = if tier.current {
                    ("in use".to_owned(), pal.green)
                } else if !tier.enabled {
                    ("off".to_owned(), pal.dim)
                } else if tier.healthy {
                    ("ready".to_owned(), pal.text)
                } else {
                    (if tier.why.is_empty() { "not ready".to_owned() } else { vis(&tier.why) }, pal.amber)
                };
                ui.label(RichText::new(state).color(color));
                ui.label(vis(&tier.allow_data));
                ui.end_row();
            }
        });
    }
}

/// The calm page while there is no Sarina to talk to.
fn down(ui: &mut egui::Ui, pal: &Palette, why: &Down, acts: &mut Vec<Act>) {
    let contained = format!("{} has contained Sarina", vis(yggdrasil_ui::contained::monitor()));
    ui.add_space(70.0);
    ui.vertical_centered(|ui| {
        let (head, more) = match why {
            Down::Contained(r) => (
                contained.as_str(),
                format!(
                    "Reason: {}.\nSarina stays stopped, even after a restart, until you release it in Settings > Security.\n\
                     This window will reconnect when Sarina is back.",
                    vis(r)
                ),
            ),
            Down::Missing => {
                ("Sarina isn't running", "This window will connect when Sarina starts. Sarina keeps your conversations.".to_owned())
            }
            Down::Refused(r) => ("This window can't work with Sarina", vis(r)),
            Down::Turned(r) => ("Sarina refused the connection", format!("{}. This window will try again in a while.", vis(r))),
            Down::Unsafe(r) => ("Sarina's socket doesn't belong to your account", format!("{}. Nothing was sent to it.", vis(r))),
            Down::Lost(r) => ("Lost the connection to Sarina", format!("{}. This window will reconnect when Sarina is back.", vis(r))),
            Down::Overlong => (
                "Reconnecting to Sarina",
                "Sarina sent more at once than this window can read. It's reconnecting and will skip that part.".to_owned(),
            ),
        };
        ui.label(RichText::new(head).size(18.0));
        ui.add_space(6.0);
        ui.label(RichText::new(more).color(pal.dim));
        ui.add_space(12.0);
        let (name, act) = match why {
            Down::Contained(_) => ("Open Settings > Security", Act::Security),
            _ => ("Try again", Act::Retry),
        };
        if ui.add(framed(pal, name).min_size(vec2(110.0, 34.0))).clicked() {
            acts.push(act);
        }
    });
}

fn nav(ui: &mut egui::Ui, pal: &Palette, selected: bool, name: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
    }
    ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(14.0), pal.text);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.5, pal.accent), egui::StrokeKind::Inside);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    resp
}

/// Said after the folder when no file change there can be allowed for the rest of a task.
const ASKED_THERE: &str = " You'll be asked about every file change, because a lasting permission there would also cover your keys and \
                           settings.";

/// The line about the folder Sarina works in, and whether every file change there is asked: Sarina's host offers no lasting
/// yes in the home folder or above it. None while the folder is not known.
fn place_words(workspace: &str, home: &Path) -> Option<(String, bool)> {
    let at = Path::new(workspace);
    if !at.is_absolute() {
        return None;
    }
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    if !home.is_absolute() {
        return Some((format!("Sarina works in {workspace}."), false));
    }
    let (ws, own) = (real(at), real(home));
    if own.starts_with(&ws) {
        let name = if ws == own { "your home folder".to_owned() } else { workspace.to_owned() };
        let usual = "Normally it's the Sarina folder in your documents folder. If that can't be used, the sarina-app-host log says why.";
        return Some((format!("Sarina works in {name}. {usual}"), true));
    }
    let short = at.strip_prefix(home).map_or_else(|_| workspace.to_owned(), |rest| format!("~/{}", rest.display()));
    Some((format!("Sarina works in {short}."), false))
}

/// A group's small heading in the conversations list.
fn group(ui: &mut egui::Ui, pal: &Palette, name: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(name).size(11.5).color(pal.dim));
}

/// A conversation in the list: a button that opens it, and with `delete` an X after it that is drawn only while the row or
/// the X is under the pointer or has the keyboard (it is there for Tab and screen readers all the same).
fn session_row(ui: &mut egui::Ui, pal: &Palette, s: &SessionRow, shown: bool, delete: bool, acts: &mut Vec<Act>) {
    ui.horizontal(|ui| {
        // (with the gap before the X: a row wider than the panel would make the panel wider, in every frame anew)
        let x_w = if delete { 24.0 + ui.spacing().item_spacing.x } else { 0.0 };
        let w = ui.available_width() - x_w;
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
        if shown {
            ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
        }
        let mut x = rect.left() + 10.0;
        if s.origin == Origin::Voice {
            let g = ui.painter().text(
                rect.left_center() + vec2(10.0, 0.0),
                Align2::LEFT_CENTER,
                "(voice)",
                FontId::proportional(12.0),
                pal.dim,
            );
            x = g.right() + 6.0;
        }
        let preview = if s.preview.is_empty() { "(no text)".to_owned() } else { vis(&s.preview) };
        let room = rect.right() - x - 6.0;
        let font = FontId::proportional(13.5);
        let text = fit(ui, &preview, &font, room);
        ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, font, pal.text);
        let name = format!("{}{preview}", if s.origin == Origin::Voice { "Spoken: " } else { "" });
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, shown, &name));
        if resp.clicked() {
            acts.push(Act::Continue(s.id.clone()));
        }
        if !delete {
            return;
        }
        let (xr, del) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
        let name = format!("Delete {preview}");
        del.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let near = ui.rect_contains_pointer(rect.union(xr));
        if near || resp.has_focus() || del.has_focus() {
            let p = ui.painter();
            if del.hovered() {
                p.rect_filled(xr, CornerRadius::same(4), pal.hover);
            }
            if del.has_focus() {
                p.rect_stroke(xr, CornerRadius::same(4), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
            }
            let (c, r) = (xr.center(), 4.5);
            let ink = Stroke::new(1.5, pal.text);
            p.line_segment([c + vec2(-r, -r), c + vec2(r, r)], ink);
            p.line_segment([c + vec2(-r, r), c + vec2(r, -r)], ink);
        }
        if del.on_hover_text("Delete this conversation").clicked() {
            acts.push(Act::AskDelete(s.id.clone()));
        }
    });
}

/// A plain button with a frame: the shared look of an answer that is not the main one.
fn framed(pal: &Palette, words: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(words.to_owned()).color(pal.text)).fill(pal.field).stroke(Stroke::new(1.0, pal.border))
}

/// Starts another program of the desktop.
fn start(program: &mut std::process::Command) {
    // (waited for, so that none is left behind when it ends)
    if let Ok(mut child) = program.stdin(std::process::Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// A host's text as it is drawn: every hidden character written out (`visible`).
fn vis(s: &str) -> String {
    visible::written_out(s)
}

/// Whether card `id`'s answers take a press now: [`ARM_SECONDS`] after the card was first drawn (noted here, on egui's
/// input time) and after `regained`. Until then one repaint is asked for the moment it arms, and no other timer.
fn armed(ctx: &egui::Context, seen: &mut HashMap<String, f64>, regained: f64, id: &str) -> bool {
    let now = ctx.input(|i| i.time);
    let first = *seen.entry(id.to_owned()).or_insert(now);
    let ready = first.max(regained) + ARM_SECONDS;
    if now >= ready {
        return true;
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(ready - now));
    false
}

/// Whether a card's answer button was pressed: a click, Space while it has the keyboard, or a screen reader's press. Never
/// Enter, so an Enter meant for the message box cannot answer a card.
fn pressed(ui: &egui::Ui, r: &egui::Response) -> bool {
    r.clicked_by(PointerButton::Primary) || (r.clicked() && !ui.input(|i| i.key_pressed(Key::Enter)))
}

/// Where a tool call stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ToolState {
    /// its card is open: it has not run
    Waiting,
    Running,
    /// ended; `ok` as the host said
    Done(Option<bool>),
}

/// The words after a tool call's name for where it stands.
fn tool_words(state: ToolState) -> &'static str {
    match state {
        ToolState::Waiting => " [waiting for your answer]",
        ToolState::Running => " [running]",
        ToolState::Done(Some(false)) => " [failed]",
        ToolState::Done(_) => "",
    }
}

/// A tool call: its name and what it was asked, folding open to its output.
#[allow(clippy::too_many_arguments)]
fn tool(ui: &mut egui::Ui, pal: &Palette, id: &str, name: &str, effect: Option<Effect>, what: &str, output: &str, state: ToolState) {
    let ok = match state {
        ToolState::Done(ok) => ok,
        _ => None,
    };
    let body_empty = match state {
        ToolState::Waiting => "(not run yet, waiting for your answer)",
        ToolState::Running => "(no output yet)",
        ToolState::Done(_) => "(no output)",
    };
    let state = tool_words(state);
    let what: String = what.lines().next().unwrap_or("").chars().take(90).collect();
    let head = format!("{}  {}{state}", vis(name), vis(&what));
    let head = RichText::new(head).monospace().size(12.5).color(if ok == Some(false) { pal.amber } else { pal.dim });
    egui::CollapsingHeader::new(head).id_salt(("tool", id)).show(ui, |ui| {
        if let Some(e) = effect {
            let kind = match e {
                Effect::Read => "reads",
                Effect::Write => "changes files",
                Effect::Shell => "runs a command",
                Effect::Other => "changes something or connects outside your computer",
            };
            ui.label(RichText::new(kind).size(11.5).color(pal.dim));
        }
        Frame::new().fill(pal.field).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_max_width(780.0);
            let body = if output.is_empty() { body_empty } else { output };
            ui.label(RichText::new(vis(body)).monospace().size(12.0));
        });
    });
}

/// What a card says it asks for.
fn card_head(c: &Card) -> String {
    let a = &c.approval;
    if a.plan {
        return "Sarina proposes a plan:".into();
    }
    match a.effect {
        Effect::Shell => "Sarina wants to run:".into(),
        Effect::Write => "Sarina wants to write a file:".into(),
        _ => format!("Sarina wants to use {}:", if a.tool.is_empty() { "a tool".to_owned() } else { vis(&a.tool) }),
    }
}

/// The line that says how risky an action is. Sarina writes "high: runs a command", with the level first; anything else is shown as it is.
fn risk_words(risk: &str) -> String {
    match risk.split_once(": ") {
        Some((level @ ("low" | "medium" | "high"), why)) => format!("{}{} risk: {why}", level[..1].to_uppercase(), &level[1..]),
        _ => format!("Risk: {risk}"),
    }
}

/// The words of an answer on a card's button, and once given.
fn answer_words(decision: &str) -> (&'static str, &'static str) {
    match decision {
        proto::ALLOW_ONCE => ("Allow once", "Allowed once."),
        proto::ALLOW_TASK => ("Allow for the rest of this task", "Allowed for the rest of this task."),
        proto::DENY => ("Deny", "Denied."),
        proto::PLAN_APPROVE => ("Approve", "Approved."),
        proto::PLAN_REVISE => ("Send back", "Sent back."),
        proto::PLAN_REJECT => ("Reject", "Rejected."),
        _ => ("", "Answered."),
    }
}

/// An approval card: what it asks, the text exactly as it would be sent with nothing hidden, and the host's answers.
fn card(ui: &mut egui::Ui, pal: &Palette, c: &Card, reason: &mut String, width: f32, armed: bool, acts: &mut Vec<Act>) {
    let a = &c.approval;
    let open = c.resolved.is_none();
    Frame::new()
        .fill(pal.field)
        .stroke(Stroke::new(if open { 1.5 } else { 1.0 }, if open { pal.accent } else { pal.border }))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_max_width(width);
            ui.label(RichText::new(card_head(c)).strong());
            let text = a.text();
            Frame::new().fill(pal.bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(vis(&text)).monospace());
            });
            if a.strings().iter().any(|s| visible::has_hidden(s)) {
                ui.label(
                    RichText::new(
                        "This text has hidden characters. They're written out above (\\u{…}), so nothing in it is hidden from you.",
                    )
                    .color(pal.amber),
                );
            }
            // a command's summary is the command again ("run: ..."); another tool's says what it does
            if !a.plan && a.effect != Effect::Shell && !a.summary.is_empty() && a.summary != text {
                ui.label(RichText::new(vis(&a.summary)).size(12.0).color(pal.dim));
            }
            if !a.risk.is_empty() {
                ui.label(RichText::new(risk_words(&vis(&a.risk))).size(12.0).color(pal.dim));
            }
            ui.add_space(4.0);
            match &c.resolved {
                Some((d, true)) => {
                    ui.label(RichText::new(answer_words(d).1).color(pal.dim));
                }
                Some((d, false)) if d == "answered" => {
                    ui.label(RichText::new("Answered somewhere else, or timed out.").color(pal.dim));
                }
                Some(_) => {
                    ui.label(RichText::new("Denied because there was no answer in time or the task was stopped.").color(pal.dim));
                }
                None if c.sending => {
                    ui.label(RichText::new("Sending your answer…").color(pal.dim));
                }
                None => {
                    let offers = c.offers();
                    if offers.contains(&proto::PLAN_REVISE) {
                        ui.add(egui::TextEdit::singleline(reason).hint_text("What should change?").desired_width(f32::INFINITY))
                            .accessible_name("What should change in the plan");
                    }
                    // the main answer filled with the accent, the others framed; each reached with Tab, pressed with Space.
                    // Dimmed and taking no press until armed (they stay in the Tab order and named for screen readers)
                    ui.horizontal(|ui| {
                        if !armed {
                            ui.multiply_opacity(0.4);
                        }
                        for d in offers {
                            let enabled = d != proto::PLAN_REVISE || !reason.trim().is_empty();
                            let words = answer_words(d).0;
                            let b = if d == proto::ALLOW_ONCE || d == proto::PLAN_APPROVE {
                                egui::Button::new(RichText::new(words).color(pal.on_accent())).fill(pal.accent)
                            } else {
                                framed(pal, words)
                            };
                            let r = ui.add_enabled(enabled, b.min_size(vec2(110.0, 34.0)));
                            if armed && pressed(ui, &r) {
                                acts.push(Act::Answer(a.id.clone(), d.to_owned()));
                            }
                        }
                    });
                    if a.timeout_seconds > 0 {
                        let mins = (a.timeout_seconds + 59) / 60;
                        ui.label(
                            RichText::new(format!(
                                "If you don't answer, this will be denied after {mins} minute{}.",
                                if mins == 1 { "" } else { "s" }
                            ))
                            .size(11.5)
                            .color(pal.dim),
                        );
                    }
                }
            }
        });
}

/// `text` cut with "…" to fit `room` points.
fn fit(ui: &egui::Ui, text: &str, font: &FontId, room: f32) -> String {
    let width = |t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.to_owned(), font.clone(), Color32::WHITE).size().x);
    if width(text) <= room {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let t: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&t) <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        theme::apply_accessibility(&ctx);
        chrome::resize_edges(&ctx);
        let dark = theme::system_dark();
        let accent = theme::system_accent();
        theme::apply(&ctx, dark, accent);
        self.pal = theme::palette_for(dark, accent);
        self.pump();
        self.draw(ui);
        self.pump();
        chrome::outline(&ctx, &self.pal);
    }
}

/// With the `demo` feature and `--demo`: a stand-in host in a folder of its own (never Sarina's socket), its socket, and the
/// folder to remove at the end.
#[cfg(feature = "demo")]
fn demo() -> Option<Result<(PathBuf, standin::StandIn, PathBuf), String>> {
    let said: Vec<String> = std::env::args().skip(1).collect();
    if !said.iter().any(|a| a == "--demo") {
        return None;
    }
    // `--demo notes [HOW MANY]`: Sarina is at work on the notes, and the page Memory is open
    let notes = said.iter().any(|a| a == "notes");
    let first = if notes { "what do my notes say about backups?" } else { "why did the build fail?" };
    let many = said.last().and_then(|n| n.parse().ok()).unwrap_or(0);
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join(format!("yggdrasil-sarina-demo-{}", std::process::id()));
    let path = proto::socket_in(&dir);
    let workspace = format!("{}/Documents/Sarina", std::env::var("HOME").unwrap_or_default());
    let opts = standin::Options {
        pace: std::time::Duration::from_millis(150),
        preplay: true,
        first,
        notes: many,
        workspace,
        ..Default::default()
    };
    Some(standin::StandIn::start(&path, opts).map(|s| (path, s, dir)).map_err(|e| e.to_string()))
}

fn main() -> eframe::Result {
    // from the app menu; running it again closes the open window
    if yggdrasil_ui::single::toggle(APP_ID) {
        return Ok(());
    }
    #[cfg(feature = "demo")]
    let (socket, stand_in) = match demo() {
        Some(Ok((path, s, dir))) => (Ok(path), Some((s, dir))),
        Some(Err(e)) => {
            eprintln!("yggdrasil-sarina: the demo's stand-in did not start: {e}");
            return Ok(());
        }
        None => (proto::socket_path(), None),
    };
    // only this account's runtime folder; without one the window says why and tries nothing
    #[cfg(not(feature = "demo"))]
    let socket = proto::socket_path();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 740.0])
            .with_min_inner_size([680.0, 440.0])
            .with_title("Sarina")
            .with_app_id(APP_ID)
            .with_decorations(false),
        ..Default::default()
    };
    #[cfg(feature = "demo")]
    let dir = stand_in.as_ref().map(|d| d.1.clone());
    let r = yggdrasil_ui::drawing::run(
        "Sarina",
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            #[allow(unused_mut)]
            let mut app = App::new(&cc.egui_ctx, socket);
            #[cfg(feature = "demo")]
            {
                app._stand_in = stand_in;
                if std::env::args().any(|a| a == "notes") {
                    app.view = View::Memory;
                }
            }
            Ok(Box::new(app))
        }),
    );
    #[cfg(feature = "demo")]
    if let Some(dir) = dir {
        let _ = std::fs::remove_dir_all(dir);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{self, Action, NodeId};
    use serde_json::json;
    use std::collections::HashSet;
    use std::time::{Duration, Instant};
    use yggdrasil_sarina::client::Inbound;

    fn frame_with(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) -> egui::FullOutput {
        run(ctx, app, events, None, true)
    }

    /// One frame at egui input time `time` (None: a frame after the last one), with the window focused or not. A window
    /// with no link keeps its outbox, so a test reads what it would send.
    fn run(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>, time: Option<f64>, focused: bool) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))),
            focused,
            time,
            events,
            ..Default::default()
        };
        let linked = app.client.is_some();
        let mut out = ctx.run_ui(input, |ui| {
            if linked {
                app.pump();
            }
            app.draw(ui);
            if linked {
                app.pump();
            }
        });
        out.textures_delta.clear();
        out
    }

    fn frame(ctx: &egui::Context, app: &mut App) -> egui::FullOutput {
        frame_with(ctx, app, vec![])
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::apply(&ctx, true, None);
        ctx
    }

    /// The names of the controls a screen reader is given (a frame drawn twice, so the layout has settled).
    fn names(ctx: &egui::Context, app: &mut App) -> HashSet<String> {
        frame(ctx, app);
        let out = frame(ctx, app);
        let update = out.platform_output.accesskit_update.expect("AccessKit is on");
        update.nodes.iter().flat_map(|(_, n)| [n.label(), n.value()]).flatten().map(str::to_owned).collect()
    }

    /// The window on the demo's stand-in until its run waits on the card.
    fn on_stand_in(ctx: &egui::Context, name: &str, opts: standin::Options) -> (App, standin::StandIn, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ygg-sarina-{name}-{}", std::process::id()));
        let path = proto::socket_in(&dir);
        let s = standin::StandIn::start(&path, standin::Options { preplay: true, ..opts }).unwrap();
        let mut app = App::new(ctx, Ok(path));
        let until = Instant::now() + Duration::from_secs(10);
        while !(app.model.cards.contains_key("ap-1") && !app.model.sessions.is_empty() && app.model.tiers.is_some()) {
            assert!(Instant::now() < until, "the run did not come: {:?}", app.model.link);
            frame(ctx, &mut app);
            std::thread::sleep(Duration::from_millis(20));
        }
        (app, s, dir)
    }

    /// Frames until DONE holds (at most 10 seconds).
    fn until(ctx: &egui::Context, app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(app) {
            assert!(
                Instant::now() < end,
                "{what} did not come: link {:?}, run {:?}, used {:?}, notes read {} {:?}",
                app.model.link,
                app.model.run,
                app.model.used,
                app.model.vault.read,
                app.model.vault.error
            );
            frame(ctx, app);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A window with no link at all, whose model a test fills in as a host would: up, answering `ops`.
    fn offline(ctx: &egui::Context, ops: &[&str]) -> App {
        let mut app = App::new(ctx, Err("a test".into()));
        app.model.on_inbound(Inbound::Up {
            protocol: "1.0".into(),
            first_seq: 0,
            last_seq: 0,
            ops: ops.iter().map(|o| o.to_string()).collect(),
        });
        app.model.take_outbox();
        app.model.sessions = proto::parse_sessions(&json!({"sessions": [
            {"session_id": "s-open", "preview": "the open one"},
            {"session_id": "s-old", "preview": "an older one"},
        ]}));
        app.model.session_id = "s-open".into();
        app
    }

    mod notes;

    /// Every control has a name for screen readers, and the ones that matter are there, every view visited.
    #[test]
    fn every_control_has_a_name_for_screen_readers() {
        let ctx = context();
        let (mut app, s, dir) = on_stand_in(&ctx, "a11y", standin::Options::default());
        let mut names = HashSet::new();
        use notes_page::Tab;
        let memory = [Tab::Map, Tab::List, Tab::Review].map(|t| (View::Memory, t));
        for (view, tab) in [(View::Conversation, Tab::Map), (View::Tiers, Tab::Map)].into_iter().chain(memory) {
            (app.view, app.notes.tab) = (view, tab);
            frame(&ctx, &mut app);
            until(&ctx, &mut app, "the notes", |app| view != View::Memory || app.model.vault.read);
            let out = frame(&ctx, &mut app);
            let update = out.platform_output.accesskit_update.as_ref().expect("AccessKit is on");
            for (id, n) in &update.nodes {
                let control = (n.supports_action(Action::Focus) || n.supports_action(Action::Click)) && !n.is_disabled();
                if !control || n.role() == egui::accesskit::Role::ScrollBar {
                    continue;
                }
                let name = n.label().map(str::to_string).filter(|l| !l.trim().is_empty());
                assert!(name.is_some() || !n.labelled_by().is_empty(), "a control without a name in {view:?}: {id:?} {n:?}");
                names.extend(name);
            }
        }
        for want in [
            "Search conversations",
            "Message to Sarina",
            "Allow once",
            "Deny",
            "Stop",
            "what does this project build?",
            "Spoken: how long should green tea steep?",
            "Memory (2)",
            "Tiers",
            "Keep: Prefers the exact commands to run in an answer.",
            "Discard: Prefers the exact commands to run in an answer.",
            "Minimize",
            "Map",
            "List",
            "To review (2)",
            "Search notes",
            "Larger",
            "Show all",
        ] {
            assert!(names.contains(want), "{want} missing from {names:?}");
        }
        for open_or_old in ["Delete what does this project build?", "Delete how long should green tea steep?"] {
            assert!(names.contains(open_or_old), "{open_or_old} missing from {names:?}");
        }
        assert!(!names.iter().any(|n| n.starts_with("Add-ons")), "add-ons are not an op of protocol 1.0: {names:?}");
        assert!(!names.iter().any(|n| n.to_lowercase().contains("password")), "{names:?}");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn node_named(out: &egui::FullOutput, name: &str) -> NodeId {
        let update = out.platform_output.accesskit_update.as_ref().expect("AccessKit is on");
        update.nodes.iter().find(|(_, n)| n.label() == Some(name)).map(|(id, _)| *id).unwrap_or_else(|| panic!("no {name}"))
    }

    fn focused_name(out: &egui::FullOutput) -> Option<String> {
        let update = out.platform_output.accesskit_update.as_ref()?;
        update.nodes.iter().find(|(id, _)| *id == update.focus).and_then(|(_, n)| n.label().map(str::to_owned))
    }

    fn key(k: Key) -> egui::Event {
        egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    /// A card's answers: Allow once and Deny both reached with Tab; Enter on a focused answer does nothing (a stray Enter
    /// from the message box must not approve), Space answers.
    #[test]
    fn enter_never_answers_a_card_and_deny_is_reached_by_keyboard() {
        let ctx = context();
        let (mut app, s, dir) = on_stand_in(&ctx, "keys", standin::Options::default());
        // the card drawn, then long after: its answers take a press
        run(&ctx, &mut app, vec![], Some(1.0e4), true);
        let out = run(&ctx, &mut app, vec![], Some(1.0e4 + 1.0), true);
        let allow = node_named(&out, "Allow once");
        let focus = |id| {
            egui::Event::AccessKitActionRequest(accesskit::ActionRequest {
                action: Action::Focus,
                target_tree: accesskit::TreeId::ROOT,
                target_node: id,
                data: None,
            })
        };
        frame_with(&ctx, &mut app, vec![focus(allow)]);
        let out = frame(&ctx, &mut app);
        assert_eq!(focused_name(&out).as_deref(), Some("Allow once"));
        // Enter on it: nothing is sent
        frame_with(&ctx, &mut app, vec![key(Key::Enter)]);
        let out = frame(&ctx, &mut app);
        assert!(!app.model.cards["ap-1"].sending && app.model.cards["ap-1"].resolved.is_none(), "Enter answered the card");
        assert_eq!(focused_name(&out).as_deref(), Some("Allow once"));
        // Tab goes on to Deny
        frame_with(&ctx, &mut app, vec![key(Key::Tab)]);
        let out = frame(&ctx, &mut app);
        assert_eq!(focused_name(&out).as_deref(), Some("Deny"));
        // Space on Deny answers
        frame_with(&ctx, &mut app, vec![key(Key::Space)]);
        let c = &app.model.cards["ap-1"];
        assert!(c.sending || c.resolved.is_some(), "Space did not answer: {c:?}");
        let until = Instant::now() + Duration::from_secs(10);
        while !s.requests().iter().any(|r| r["op"] == "approve") {
            assert!(Instant::now() < until, "the answer was not sent");
            frame(&ctx, &mut app);
            std::thread::sleep(Duration::from_millis(20));
        }
        let sent = s.requests().into_iter().find(|r| r["op"] == "approve").unwrap();
        assert_eq!(sent["decision"], "deny", "{sent}");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A window with no link whose model holds a run waiting on a card for `bash ls` (fed as the host's events).
    fn with_card(ctx: &egui::Context) -> App {
        let mut app = offline(ctx, &[]);
        for line in [
            r#"{"seq":1,"event":"run_start","run_id":"r","prompt":"list it","session_id":"s-open"}"#,
            r#"{"seq":2,"event":"tool_call","run_id":"r","tool_call_id":"c1","name":"bash","effect":"shell","arguments":{"command":"ls"}}"#,
            r#"{"seq":3,"event":"approval_request","run_id":"r","approval":{"approval_id":"a1","kind":"tool","tool_name":"bash","effect":"shell","arguments":{"command":"ls"},"choices":["allow_once","deny"],"timeout_seconds":300}}"#,
        ] {
            app.model.on_inbound(Inbound::Line(proto::parse_line(line)));
        }
        app
    }

    /// The access tier beside the dot is one line with room for it, also in a wide font.
    #[test]
    fn the_access_tier_has_room_in_the_title_row() {
        for scale in [1.0, 1.7] {
            let ctx = context();
            let mut fonts = egui::FontDefinitions::default();
            std::sync::Arc::make_mut(fonts.font_data.get_mut("Ubuntu-Light").unwrap()).tweak.scale = scale;
            ctx.set_fonts(fonts);
            let mut app = with_card(&ctx);
            app.model.access_tier = Some(2);
            frame(&ctx, &mut app);
            let nodes = frame(&ctx, &mut app).platform_output.accesskit_update.unwrap().nodes;
            let at = |name: &str| {
                let named = nodes.iter().find(|(_, n)| n.label().or(n.value()) == Some(name));
                named.and_then(|(_, n)| n.bounds()).unwrap_or_else(|| panic!("{name}"))
            };
            let (tier, title) = (at("Access tier 2"), at("Sarina"));
            assert!(tier.y1 - tier.y0 < 22.0 * f64::from(scale), "one line: {tier:?}");
            let close = at("Close");
            let middle = |b: egui::accesskit::Rect| (b.y0 + b.y1) / 2.0;
            for (name, other) in [("the tier", tier), ("Close", close)] {
                assert!((middle(title) - middle(other)).abs() <= 1.0, "{scale}, the title and {name}: {title:?} {other:?}");
            }
            assert!(tier.x1 - tier.x0 <= f64::from(STATUS) - 22.0 && tier.x0 > title.x1, "{scale}: {tier:?} {title:?}");
        }
    }

    /// The approve lines the window would send now.
    fn approvals(app: &mut App) -> Vec<serde_json::Value> {
        app.model
            .take_outbox()
            .into_iter()
            .map(|l| serde_json::from_str::<serde_json::Value>(&l).unwrap())
            .filter(|v| v["op"] == "approve")
            .collect()
    }

    /// The middle of the control a screen reader calls `name`.
    fn centre_of(out: &egui::FullOutput, name: &str) -> egui::Pos2 {
        let update = out.platform_output.accesskit_update.as_ref().expect("AccessKit is on");
        let b = update.nodes.iter().find(|(_, n)| n.label() == Some(name)).and_then(|(_, n)| n.bounds()).expect(name);
        egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
    }

    /// A click there at `time`: the pointer comes, presses and lets go, all at that moment.
    fn click(ctx: &egui::Context, app: &mut App, at: egui::Pos2, time: f64) {
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        run(ctx, app, vec![egui::Event::PointerMoved(at)], Some(time), true);
        run(ctx, app, vec![button(true)], Some(time), true);
        run(ctx, app, vec![button(false)], Some(time), true);
        run(ctx, app, vec![egui::Event::PointerGone], Some(time), true);
    }

    fn repaint_in(out: &egui::FullOutput) -> Duration {
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    }

    /// A card takes no click in the moment it appears, nor 300 ms later; after 700 ms a click answers it, once. Until then its
    /// answers are dimmed, and one repaint is asked for the moment they arm.
    #[test]
    fn a_card_takes_no_click_until_it_has_been_seen() {
        let ctx = context();
        let mut app = with_card(&ctx);
        let t0 = 100.0;
        run(&ctx, &mut app, vec![], Some(t0), true);
        run(&ctx, &mut app, vec![], Some(t0 + 0.05), true);
        // laid out and settled (egui's own first-frame repaints are over): what it asks for is the card's timer alone
        let out = run(&ctx, &mut app, vec![], Some(t0 + 0.1), true);
        let wait = repaint_in(&out);
        assert!(wait > Duration::from_millis(550) && wait <= Duration::from_millis(600), "one repaint at the moment it arms: {wait:?}");
        let allow = centre_of(&out, "Allow once");
        // the pointer was already there and clicks the moment the card is drawn
        click(&ctx, &mut app, allow, t0);
        assert!(approvals(&mut app).is_empty(), "a click as the card appeared answered it");
        click(&ctx, &mut app, allow, t0 + 0.3);
        assert!(approvals(&mut app).is_empty(), "a click 300 ms in answered it");
        assert!(!app.model.cards["a1"].sending);
        run(&ctx, &mut app, vec![], Some(t0 + 0.71), true);
        run(&ctx, &mut app, vec![], Some(t0 + 0.72), true);
        let out = run(&ctx, &mut app, vec![], Some(t0 + 0.73), true);
        assert!(repaint_in(&out) > Duration::from_secs(60), "no timer once armed: {:?}", repaint_in(&out));
        click(&ctx, &mut app, allow, t0 + 0.75);
        let sent = approvals(&mut app);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["decision"], "allow_once");
        click(&ctx, &mut app, allow, t0 + 1.0);
        assert!(approvals(&mut app).is_empty(), "answered once");
    }

    /// The keyboard follows the same rule: Tab to Deny and Space within 700 ms sends nothing, after it Deny is sent once.
    #[test]
    fn the_keyboard_waits_for_a_card_the_same_way() {
        let ctx = context();
        let mut app = with_card(&ctx);
        let t0 = 50.0;
        let out = run(&ctx, &mut app, vec![], Some(t0), true);
        let allow = node_named(&out, "Allow once");
        let focus = egui::Event::AccessKitActionRequest(accesskit::ActionRequest {
            action: Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: allow,
            data: None,
        });
        run(&ctx, &mut app, vec![focus], Some(t0 + 0.05), true);
        run(&ctx, &mut app, vec![key(Key::Tab)], Some(t0 + 0.1), true);
        let out = run(&ctx, &mut app, vec![], Some(t0 + 0.1), true);
        assert_eq!(focused_name(&out).as_deref(), Some("Deny"));
        run(&ctx, &mut app, vec![key(Key::Space)], Some(t0 + 0.3), true);
        run(&ctx, &mut app, vec![key(Key::Enter)], Some(t0 + 0.4), true);
        assert!(approvals(&mut app).is_empty(), "a key within 700 ms answered the card");
        run(&ctx, &mut app, vec![key(Key::Enter)], Some(t0 + 0.8), true);
        assert!(approvals(&mut app).is_empty(), "Enter never answers");
        run(&ctx, &mut app, vec![key(Key::Space)], Some(t0 + 0.85), true);
        let sent = approvals(&mut app);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["decision"], "deny");
    }

    /// The window gaining focus again while a card is open arms its answers anew: 700 ms from then.
    #[test]
    fn focus_regained_makes_a_card_wait_again() {
        let ctx = context();
        let mut app = with_card(&ctx);
        let t0 = 10.0;
        let out = run(&ctx, &mut app, vec![], Some(t0), true);
        let allow = centre_of(&out, "Allow once");
        run(&ctx, &mut app, vec![], Some(t0 + 2.0), false);
        let out = run(&ctx, &mut app, vec![], Some(t0 + 3.0), true);
        assert!(repaint_in(&out) <= Duration::from_millis(700), "armed again: {:?}", repaint_in(&out));
        click(&ctx, &mut app, allow, t0 + 3.3);
        assert!(approvals(&mut app).is_empty(), "a click 300 ms after the window came back answered the card");
        click(&ctx, &mut app, allow, t0 + 3.75);
        assert_eq!(approvals(&mut app).len(), 1);
    }

    /// A call whose card is open says it waits for an answer, not that it runs; once allowed it runs.
    #[test]
    fn a_call_waiting_on_its_card_says_so() {
        let ctx = context();
        let mut app = with_card(&ctx);
        let got = names(&ctx, &mut app);
        assert!(got.iter().any(|n| n.contains("ls [waiting for your answer]")), "{got:?}");
        assert!(!got.iter().any(|n| n.contains("[running]")), "{got:?}");
        app.model.on_inbound(Inbound::Line(proto::parse_line(
            r#"{"seq":4,"event":"approval_resolved","run_id":"r","approval_id":"a1","decision":"allow_once","answered":true}"#,
        )));
        let got = names(&ctx, &mut app);
        assert!(got.iter().any(|n| n.contains("ls [running]")), "{got:?}");
        assert!(!got.iter().any(|n| n.contains("waiting for your answer")), "{got:?}");
    }

    /// Memory and Tiers are in the sidebar only when the host's hello lists their op, Keep and Drop only with
    /// `memory_review`; a view that is not offered falls back to the conversation.
    #[test]
    fn a_view_shows_only_when_its_op_is_offered() {
        let ctx = context();
        for (op, name) in [(proto::OP_MEMORY, "Memory"), (proto::OP_TIERS, "Tiers")] {
            let mut app = offline(&ctx, &[op]);
            let got = names(&ctx, &mut app);
            assert!(got.contains(name), "{name} missing with {op}: {got:?}");
            let mut app = offline(&ctx, &[]);
            app.view = match op {
                proto::OP_MEMORY => View::Memory,
                _ => View::Tiers,
            };
            let got = names(&ctx, &mut app);
            assert!(!got.contains(name), "{name} shown without {op}: {got:?}");
            assert_eq!(app.view, View::Conversation);
        }
        let entry = proto::parse_memory(&json!({"pending_review": [{"entry_id": "m1", "content": "likes tea"}]})).0;
        for (ops, keep) in [(&[proto::OP_MEMORY][..], false), (&[proto::OP_MEMORY, proto::OP_MEMORY_REVIEW][..], true)] {
            let mut app = offline(&ctx, ops);
            app.model.memory = entry.clone();
            app.view = View::Memory;
            let got = names(&ctx, &mut app);
            assert_eq!(got.contains("Keep: likes tea"), keep, "{ops:?}: {got:?}");
            assert_eq!(got.contains("Discard: likes tea"), keep, "{ops:?}: {got:?}");
        }
    }

    /// The open conversation is pinned under Now, the rest under Earlier; each has a delete control, only when the host
    /// lists the op.
    #[test]
    fn now_and_earlier_and_delete_only_when_offered() {
        let ctx = context();
        let mut app = offline(&ctx, &[]);
        let got = names(&ctx, &mut app);
        assert!(got.contains("the open one") && got.contains("an older one") && got.contains("Now") && got.contains("Earlier"));
        assert!(!got.iter().any(|n| n.starts_with("Delete")), "a host from before the op: {got:?}");
        let mut app = offline(&ctx, &[proto::OP_SESSION_DELETE]);
        let got = names(&ctx, &mut app);
        assert!(got.contains("Delete an older one") && got.contains("Delete the open one"), "{got:?}");
    }

    /// The X asks first: only Delete in the dialog sends the request, Cancel sends nothing.
    #[test]
    fn deleting_asks_first() {
        let ctx = context();
        let press = |app: &mut App, name: &str| {
            frame(&ctx, app);
            let node = node_named(&frame(&ctx, app), name);
            let request =
                accesskit::ActionRequest { action: Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
            frame_with(&ctx, app, vec![egui::Event::AccessKitActionRequest(request)]);
        };
        let mut app = offline(&ctx, &[proto::OP_SESSION_DELETE]);
        press(&mut app, "Delete an older one");
        assert_eq!(app.confirm_delete.as_deref(), Some("s-old"));
        press(&mut app, "Cancel");
        assert_eq!((app.confirm_delete.as_deref(), app.model.take_outbox()), (None, vec![]));
        press(&mut app, "Delete an older one");
        press(&mut app, "Delete");
        assert_eq!(app.confirm_delete, None);
        let sent = app.model.take_outbox();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains(r#""op":"session_delete""#) && sent[0].contains(r#""session_id":"s-old""#), "{sent:?}");
    }

    /// A refusal is shown in every view, not only beside the message field.
    #[test]
    fn a_notice_shows_in_every_view() {
        let ctx = context();
        let mut app = offline(&ctx, &[proto::OP_MEMORY, proto::OP_TIERS]);
        app.model.notice = Some("a refusal".into());
        for view in [View::Conversation, View::Memory, View::Tiers] {
            app.view = view;
            assert!(names(&ctx, &mut app).contains("a refusal"), "{view:?}");
        }
    }

    /// The folder Sarina works in is named under the message field; in the home folder (or above it) with why every file
    /// change is asked, as long as Sarina may change files at all.
    #[test]
    fn the_folder_sarina_works_in_is_named() {
        let ctx = context();
        let top = std::env::temp_dir().join(format!("ygg-sarina-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let home = top.join("home");
        std::fs::create_dir_all(home.join("Documents/Sarina")).unwrap();
        std::os::unix::fs::symlink(&home, top.join("link")).unwrap();
        let mut app = offline(&ctx, &[]);
        app.home = home.clone();
        let mut said = |workspace: &Path, may_write: bool| {
            app.model.workspace = workspace.to_str().unwrap().into();
            app.model.may_write = may_write;
            let got = names(&ctx, &mut app);
            got.into_iter().find(|n| n.starts_with("Sarina works in")).unwrap_or_default()
        };
        assert_eq!(said(Path::new(""), true), "", "not known yet");
        assert_eq!(said(&home.join("Documents/Sarina"), true), "Sarina works in ~/Documents/Sarina.");
        assert_eq!(said(&home.join("Dokumente/Sarina"), true), "Sarina works in ~/Dokumente/Sarina.", "a documents folder of another name");
        assert_eq!(said(Path::new("/srv/work"), true), "Sarina works in /srv/work.");
        for at in [home.clone(), top.join("link")] {
            let words = said(&at, true);
            assert!(
                words.starts_with("Sarina works in your home folder. Normally it's the Sarina folder in your documents folder. "),
                "{words}"
            );
            assert!(words.ends_with(ASKED_THERE), "{words}");
        }
        assert!(said(Path::new("/"), true).starts_with("Sarina works in /. "));
        assert!(said(Path::new("/"), true).ends_with(ASKED_THERE));
        let read_only = said(&home, false);
        assert!(read_only.starts_with("Sarina works in your home folder. ") && !read_only.contains(ASKED_THERE), "{read_only}");
        let _ = std::fs::remove_dir_all(&top);
    }

    /// Every text from the host is drawn with its hidden characters written out: messages, tool names and output, notes,
    /// cards (tool, text, summary, risk), the list, memory, tiers, the model's name, notices, why the link is down,
    /// and the delete dialog.
    #[test]
    fn no_text_from_the_host_is_drawn_with_hidden_characters() {
        const RLO: &str = "\u{202e}";
        let h = |s: &str| format!("{s}{RLO}x\u{200b}y\u{1b}");
        let ctx = context();
        let mut app = offline(&ctx, &[proto::OP_MEMORY, proto::OP_MEMORY_REVIEW, proto::OP_TIERS, proto::OP_SESSION_DELETE]);
        let m = &mut app.model;
        m.workspace = format!("/{}", h("folder"));
        m.sessions = proto::parse_sessions(&json!({"sessions": [
            {"session_id": "s-open", "preview": h("open")},
            {"session_id": "s-old", "preview": h("old"), "origin": "voice"},
        ]}));
        m.items = vec![
            Item::Me(h("me")),
            Item::Sarina { text: h("sarina"), draft: true, replaced: false },
            Item::Tool {
                id: "t1".into(),
                name: h("tool"),
                effect: Some(Effect::Read),
                what: h("what"),
                output: h("out"),
                ok: Some(false),
                running: false,
            },
            Item::Note(NoteKind::Caution, h("note")),
            Item::Card("c1".into()),
            Item::Card("c2".into()),
        ];
        for (id, v) in [
            (
                "c1",
                json!({"approval_id": "c1", "kind": "tool", "effect": "other", "tool_name": h("fetch"), "arguments": {"url": h("u")}, "summary": h("sum"), "risk": h("risk"), "choices": ["allow_once", "deny"]}),
            ),
            (
                "c2",
                json!({"approval_id": "c2", "kind": "plan", "plan": h("plan"), "risk": h("risk2"), "choices": ["approve", "revise", "reject"]}),
            ),
        ] {
            m.cards.insert(id.into(), Card { approval: proto::Approval::parse(&v), resolved: None, sending: false });
        }
        m.notice = Some(h("notice"));
        m.model_name = h("model");
        m.access_tier = Some(1);
        m.memory = proto::parse_memory(&json!({"pending_review": [{"entry_id": "m1", "scope": h("scope"), "action": "replace", "content": h("content"), "old_text": h("old"), "rationale": h("why")}]})).0;
        m.memory_error = Some(h("merr"));
        m.tiers = Some(proto::parse_tiers(
            &json!({"configured": true, "warnings": [h("warn")], "pressure": h("pressure"), "error": h("terr"),
            "tiers": [{"name": h("tier"), "model": h("tmodel"), "enabled": true, "healthy": false, "why": h("twhy"), "allow_data": h("data")}]}),
        ));
        let mut seen = 0;
        let mut check = |app: &mut App, what: &str, events: Vec<egui::Event>| {
            frame_with(&ctx, app, events);
            let out = frame(&ctx, app);
            let update = out.platform_output.accesskit_update.expect("AccessKit is on");
            for (_, n) in &update.nodes {
                for t in [n.label(), n.value(), n.description()].into_iter().flatten() {
                    assert!(!visible::has_hidden(t), "{what}: a hidden character drawn in {t:?}");
                    seen += usize::from(t.contains("\\u{202e}"));
                }
            }
            update
        };
        let mut tool_head = None;
        for view in [View::Conversation, View::Memory, View::Tiers] {
            app.view = view;
            let update = check(&mut app, &format!("{view:?}"), vec![]);
            if view == View::Conversation {
                tool_head = update.nodes.iter().find(|(_, n)| n.label().is_some_and(|l| l.starts_with("tool"))).map(|(id, _)| *id);
            }
        }
        // the tool call folded open (its output), and the delete dialog
        app.view = View::Conversation;
        let click = egui::Event::AccessKitActionRequest(accesskit::ActionRequest {
            action: Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: tool_head.expect("the tool call's head"),
            data: None,
        });
        let update = check(&mut app, "the tool call open", vec![click]);
        frame(&ctx, &mut app);
        let update = if update
            .nodes
            .iter()
            .any(|(_, n)| n.label().is_some_and(|l| l.starts_with("out")) || n.value().is_some_and(|l| l.starts_with("out")))
        {
            update
        } else {
            check(&mut app, "the tool call open", vec![])
        };
        assert!(
            update.nodes.iter().any(|(_, n)| [n.label(), n.value()].into_iter().flatten().any(|l| l.starts_with("out\\u{202e}"))),
            "the tool's output is drawn written out"
        );
        app.confirm_delete = Some("s-old".into());
        check(&mut app, "the delete dialog", vec![]);
        app.confirm_delete = None;
        for down in [
            Down::Contained(h("contained")),
            Down::Refused(h("refused")),
            Down::Turned(h("turned")),
            Down::Unsafe(h("unsafe")),
            Down::Lost(h("lost")),
            Down::Overlong,
        ] {
            app.model.link = Link::Down(down.clone());
            check(&mut app, &format!("{down:?}"), vec![]);
        }
        assert!(seen >= 30, "the written-out texts were drawn: {seen}");
    }

    #[test]
    fn cards_say_what_they_ask() {
        let c = |effect: &str, plan: bool| Card {
            approval: proto::Approval::parse(
                &json!({"approval_id": "x", "kind": if plan { "plan" } else { "tool" }, "effect": effect, "tool_name": "fetch"}),
            ),
            resolved: None,
            sending: false,
        };
        assert_eq!(card_head(&c("shell", false)), "Sarina wants to run:");
        assert_eq!(card_head(&c("write", false)), "Sarina wants to write a file:");
        assert_eq!(card_head(&c("other", false)), "Sarina wants to use fetch:");
        assert_eq!(card_head(&c("read", true)), "Sarina proposes a plan:");
        assert_eq!(risk_words("high: runs a command on your computer"), "High risk: runs a command on your computer");
        assert_eq!(risk_words("low"), "Risk: low");
        assert_eq!(risk_words("writes here: notes.txt"), "Risk: writes here: notes.txt");
        assert_eq!(answer_words("allow_task").0, "Allow for the rest of this task");
    }

    /// While Sarina is contained the window says who did it and why, and leads to where I release it: trying again would not help.
    #[test]
    fn a_contained_sarina_is_said_with_the_way_out() {
        let ctx = context();
        let mut app = App::new(&ctx, Err("no link in this test".into()));
        app.model.link = Link::Down(Down::Contained("It read a key it was not asked to read".into()));
        let got = names(&ctx, &mut app);
        assert!(got.iter().any(|n| n.ends_with("has contained Sarina")), "{got:?}");
        assert!(got.iter().any(|n| n.starts_with("Reason: It read a key it was not asked to read.")), "{got:?}");
        assert!(got.contains("Open Settings > Security") && !got.contains("Try again"), "{got:?}");
    }

    /// Without the runtime folder there is no link: the window says why and tries nothing.
    #[test]
    fn no_socket_of_this_accounts_means_no_link() {
        let ctx = context();
        let mut app = App::new(&ctx, Err("XDG_RUNTIME_DIR isn't set".into()));
        assert!(app.client.is_none());
        let got = names(&ctx, &mut app);
        assert!(matches!(&app.model.link, Link::Down(Down::Unsafe(w)) if w.contains("XDG_RUNTIME_DIR")));
        assert!(got.contains("Try again"));
    }
}
