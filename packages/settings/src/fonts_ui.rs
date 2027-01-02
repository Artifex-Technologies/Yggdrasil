//! Settings > Appearance > Fonts, like Windows 11's Fonts page: adding fonts first (dropped on the page, or chosen with the file
//! chooser; fontlib.rs: every file goes through Heimdall's file guard first), then the system font as two rows, Text and Code
//! and terminals, each showing the font in use in its own letters and opening a page of its own (Fonts > Text) with the
//! choices (yggdrasil_conf::fonts), each with a line of text in it; then the installed fonts as cards with a sample,
//! searchable, those you added removable.
//!
//! The font chosen is the system font: Use writes your own fontconfig file at once (no password; Yggdrasil's apps change
//! within a second, the panel at once through appearance.conf, other programs as they start) and the computer's file, which
//! the login screen reads, through pkexec and /usr/lib/yggdrasil/fontconf (an administrator's password, kept a few minutes).
//! Without the password your own choice still applies, and a note says the login screen keeps its font until it is set again.
//! GTK's settings.ini and GNOME's settings keep a font name of their own: `ygg-theme fonts` writes the choice there too, and
//! when they name other fonts (`ygg-theme fonts --check`, once a run) a note says so, with Set again. Ghostty uses its own
//! built-in font unless its settings name one: the code font's page offers "Use in Ghostty" (ghostty.rs).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};

use eframe::egui::{self, vec2, CornerRadius, RichText, Sense, Stroke};
use yggdrasil_conf::fonts::{self, Choice, Prefs};
use yggdrasil_ui::fonts::{has_family, preview_name, Found};
use yggdrasil_ui::theme::Palette;

use crate::fontlib::{self, Family, Incoming};
use crate::{ui, App, FIELD};

/// The cards' sample line.
pub const CARD_SAMPLE: &str = "The quick brown fox jumps";

/// Adding fonts, done on a thread of its own: the file guard and ClamAV can take a while.
#[derive(Default)]
pub struct Import {
    pub busy: bool,
    /// Files that were not installed at once: warned about (they can be installed by choice) or not taken (and why).
    pub items: Vec<Incoming>,
    pub note: Option<String>,
    /// Something was installed or removed: read the list again.
    pub changed: bool,
}

/// The cards' samples, drawn on a thread of their own (a font file can be many megabytes): asked for by family, a coverage
/// mask when done (None: nothing to draw).
#[derive(Default)]
pub struct Samples {
    pub done: HashMap<String, Option<(usize, usize, Vec<u8>)>>,
    asked: std::collections::HashSet<String>,
    tx: Option<mpsc::Sender<(String, PathBuf, u32, f32)>>,
}

/// The operating system's component (its packages integration, docs/INTEGRATIONS.md) with a font for Japanese, Chinese and Korean.
pub const LETTERS: &str = "east-asian-fonts";

/// How the operating system adds and lists its components: `command install ID`, and the file that names them.
#[derive(Clone, Debug)]
pub struct Os {
    pub command: Vec<String>,
    pub components: PathBuf,
    /// Agora's stand-in for sudo, which shows its password box once for everything (without it the command asks by itself).
    pub sudo: PathBuf,
    pub log: PathBuf,
}

impl Os {
    fn here() -> Option<Os> {
        let packages = yggdrasil_conf::integrations::first("packages")?;
        Some(Os {
            command: packages.command("component")?,
            components: packages.path("components")?,
            sudo: "/usr/lib/agora/sudo".into(),
            log: yggdrasil_conf::dirs::state().join("fonts.log"),
        })
    }

    /// The letters, when the system offers them: their name and description, and whether they are installed.
    fn letters(&self, installed: &dyn Fn(&str) -> bool) -> Option<crate::sys::Component> {
        let json = std::fs::read_to_string(&self.components).ok()?;
        crate::sys::components(&json, installed).into_iter().find(|c| c.id == LETTERS)
    }

    /// `op`: install or remove.
    fn change_letters(&self, op: &str) -> bool {
        let brokered = self.sudo.exists();
        let mut words: Vec<&std::ffi::OsStr> = vec![];
        if brokered {
            words.extend([self.sudo.as_os_str(), "--broker".as_ref(), "--".as_ref()]);
        }
        words.extend(self.command.iter().map(std::ffi::OsStr::new));
        words.extend([op.as_ref(), LETTERS.as_ref()] as [&std::ffi::OsStr; 2]);
        let mut c = std::process::Command::new(words[0]);
        c.args(&words[1..]).stdin(std::process::Stdio::null());
        if brokered {
            c.env("AGORA_SUDO", &self.sudo);
        }
        // (into a file: a window closed meanwhile must not end the installation)
        let _ = self.log.parent().map(std::fs::create_dir_all);
        match std::fs::File::create(&self.log).and_then(|l| Ok((l.try_clone()?, l))) {
            Ok((out, err)) => c.stdout(out).stderr(err),
            Err(_) => c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()),
        };
        c.status().is_ok_and(|s| s.success())
    }
}

/// Where installing or removing the letters is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Letters {
    #[default]
    Idle,
    Busy,
    Done,
    Failed,
}

/// The page's state that outlives a frame.
#[derive(Default)]
pub struct Library {
    /// The letters (`LETTERS`), where the system offers them.
    pub offer: Option<crate::sys::Component>,
    /// They were installed or removed on this visit.
    pub changed_now: bool,
    pub letters: Arc<Mutex<Letters>>,
    pub list: Option<Vec<Family>>,
    pub search: String,
    pub import: Arc<Mutex<Import>>,
    pub samples: Arc<Mutex<Samples>>,
    pub textures: HashMap<String, Option<egui::TextureHandle>>,
    pub sizes: Sizes,
    /// The file guard can check new files (None: not looked yet).
    pub guard: Option<Result<(), fontlib::GuardMissing>>,
    /// Files are being dragged over the window.
    pub hover: bool,
    /// Files dropped on the window, for this page.
    pub dropped: Vec<PathBuf>,
    pub tools: Tools,
    pub login: Arc<Mutex<Login>>,
    pub heal: Arc<Mutex<Heal>>,
    pub gtk: Arc<Mutex<Gtk>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Checks and installs `paths` (fontlib::bring_in, then install for those with nothing against them).
fn start_import(shared: Arc<Mutex<Import>>, paths: Vec<PathBuf>, ctx: egui::Context) {
    {
        let mut st = lock(&shared);
        if st.busy || paths.is_empty() {
            return;
        }
        st.busy = true;
        st.note = None;
        st.items.clear();
    }
    std::thread::spawn(move || {
        let dir = fontlib::user_dir();
        fontlib::clean_staging();
        let result = fontlib::staging_dir().map_err(|e| e.to_string()).and_then(|stage| fontlib::bring_in(fontlib::GUARD, &paths, &stage));
        let mut st = lock(&shared);
        match result {
            Err(e) => st.note = Some(e),
            Ok(items) => {
                let mut done = vec![];
                for inc in items {
                    if inc.clean() {
                        match fontlib::install(&inc, &dir) {
                            Ok(_) => done.push(inc.family.clone().unwrap_or(inc.name.clone())),
                            Err(e) => st.items.push(Incoming { problem: Some(e), ..inc }),
                        }
                    } else {
                        st.items.push(inc);
                    }
                }
                if !done.is_empty() {
                    fontlib::refresh_cache(&dir);
                    done.dedup();
                    st.note = Some(format!("Installed: {}.", done.join(", ")));
                    st.changed = true;
                } else if st.items.is_empty() {
                    st.note = Some("Nothing was installed.".into());
                }
            }
        }
        st.busy = false;
        ctx.request_repaint();
    });
}

/// A file the guard warned about, installed because you chose to.
fn install_anyway(shared: Arc<Mutex<Import>>, index: usize, ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut st = lock(&shared);
        if index >= st.items.len() {
            return;
        }
        let inc = st.items.remove(index);
        let dir = fontlib::user_dir();
        match fontlib::install(&inc, &dir) {
            Ok(_) => {
                fontlib::refresh_cache(&dir);
                st.note = Some(format!("Installed: {}.", inc.family.as_deref().unwrap_or(&inc.name)));
                st.changed = true;
            }
            Err(e) => st.note = Some(format!("{}: {e}", inc.name)),
        }
        ctx.request_repaint();
    });
}

fn remove_family(shared: Arc<Mutex<Import>>, family: Family, ctx: egui::Context) {
    std::thread::spawn(move || {
        let r = fontlib::remove(&family, &fontlib::user_dir());
        let mut st = lock(&shared);
        st.note = Some(match r {
            Ok(()) => format!("Removed {}.", family.name),
            Err(e) => format!("Couldn't remove {}: {e}", family.name),
        });
        st.changed = true;
        ctx.request_repaint();
    });
}

/// The desktop's file chooser (the FileChooser portal), for font files and archives; then they are added.
fn browse(shared: Arc<Mutex<Import>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        if let Some(paths) = pick_fonts() {
            start_import(shared, paths, ctx);
        }
    });
}

fn pick_fonts() -> Option<Vec<PathBuf>> {
    use zbus::zvariant::{OwnedValue, Value};
    let conn = zbus::blocking::Connection::session().ok()?;
    let token = format!("settings_fonts_{}", std::process::id());
    let sender = conn.unique_name()?.trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let proxy = zbus::blocking::Proxy::new(&conn, "org.freedesktop.portal.Desktop", request, "org.freedesktop.portal.Request").ok()?;
    let mut answers = proxy.receive_signal("Response").ok()?;
    let mut globs: Vec<(u32, String)> = vec![];
    for k in fontlib::KINDS.iter().chain(&["zip"]) {
        globs.push((0, format!("*.{k}")));
        globs.push((0, format!("*.{}", k.to_uppercase())));
    }
    let globs: Vec<(u32, &str)> = globs.iter().map(|(n, g)| (*n, g.as_str())).collect();
    let filters: Vec<(&str, Vec<(u32, &str)>)> = vec![("Fonts and .zip archives of fonts", globs)];
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("multiple", Value::from(true));
    opts.insert("filters", Value::from(filters));
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.FileChooser"),
        "OpenFile",
        &("", "Install fonts", opts),
    )
    .ok()?;
    let msg = answers.next()?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().ok()?;
    if code != 0 {
        return None;
    }
    let uris: Vec<String> = results.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok())?;
    Some(yggdrasil_ui::dnd::parse_uri_list(&uris.join("\n")))
}

/// Asks for a family's sample (once); the worker draws it at `px` pixels.
fn want_sample(samples: &Arc<Mutex<Samples>>, f: &Family, px: f32, ctx: &egui::Context) {
    let mut s = lock(samples);
    if s.asked.contains(&f.name) {
        return;
    }
    s.asked.insert(f.name.clone());
    let Some((file, index)) = f.sample.clone() else {
        s.done.insert(f.name.clone(), None);
        return;
    };
    if s.tx.is_none() {
        let (tx, rx) = mpsc::channel::<(String, PathBuf, u32, f32)>();
        let (shared, ctx) = (samples.clone(), ctx.clone());
        std::thread::spawn(move || {
            for (name, file, index, px) in rx {
                // a font file above the size the library takes is not read for a sample either
                let small = std::fs::metadata(&file).is_ok_and(|m| m.len() <= fontlib::MAX_BYTES);
                let mask =
                    small.then(|| std::fs::read(&file).ok()).flatten().and_then(|b| fontlib::render_sample(&b, index, CARD_SAMPLE, px));
                lock(&shared).done.insert(name, mask);
                ctx.request_repaint();
            }
        });
        s.tx = Some(tx);
    }
    if let Some(tx) = &s.tx {
        let _ = tx.send((f.name.clone(), file, index, px));
    }
}

/// Around what is on a card.
const CARD_EDGE: egui::Vec2 = vec2(14.0, 10.0);
/// Between a card's sample and its name.
const CARD_GAP: f32 = 4.0;
/// The button for what can be done with a card's font.
const DOTS: &str = "\u{b7}\u{b7}\u{b7}";

/// What a card says under its font's name.
fn styles(f: &Family) -> String {
    let faces = if f.faces == 1 { "1 style".to_string() } else { format!("{} styles", f.faces) };
    if f.yours {
        format!("{faces} · added by you")
    } else {
        faces
    }
}

/// The measures of the cards, which are kept: a computer can have a thousand fonts, and the page is drawn again at every move of the
/// pointer.
#[derive(Default)]
pub struct Sizes {
    /// What they were taken with: the width of a card, and how a line looks that the window's font and text size change.
    at: [f32; 4],
    /// How wide the words beside "···" can be, and how high the sample is before it is drawn.
    words: f32,
    dots: f32,
    /// How high the words of each family are, with what they say besides its name ([`styles`]).
    lines: HashMap<String, (usize, bool, f32)>,
    /// How many cards were measured.
    #[cfg(test)]
    measured: usize,
}

impl Sizes {
    /// Forgets them when they are for cards of another width, or for another font or text size.
    fn fit(&mut self, ui: &egui::Ui, width: f32) {
        let (line, space) = (text_size(ui, CARD_SAMPLE, 14.0, f32::INFINITY), ui.spacing().item_spacing);
        let at = [width, ui.ctx().pixels_per_point(), line.x, line.y];
        if self.at == at {
            return;
        }
        let room = width - 2.0 * CARD_EDGE.x;
        self.words = (room - ui::width_of(ui, DOTS, 16.0) - 2.0 * ui.spacing().button_padding.x - space.x).max(0.0);
        self.dots = text_size(ui, "…", 16.0, room).y;
        self.at = at;
        self.lines.clear();
    }

    /// How high the words on the card of `f` are.
    fn lines(&mut self, ui: &egui::Ui, f: &Family) -> f32 {
        if let Some((.., lines)) = self.lines.get(&f.name).filter(|(faces, yours, _)| (*faces, *yours) == (f.faces, f.yours)) {
            return *lines;
        }
        #[cfg(test)]
        {
            self.measured += 1;
        }
        let space = ui.spacing().item_spacing.y;
        let lines = text_size(ui, &f.name, 14.0, self.words).y + space + text_size(ui, &styles(f), 12.0, self.words).y;
        self.lines.insert(f.name.clone(), (f.faces, f.yours, lines));
        lines
    }
}

/// How big a text is in the font of the window, in lines of this width.
fn text_size(ui: &egui::Ui, text: &str, size: f32, width: f32) -> egui::Vec2 {
    ui.painter().layout(text.to_string(), egui::FontId::proportional(size), egui::Color32::WHITE, width).size()
}

/// How high the parts of the cards in one row are, so that their names and "···" stand in one line: the sample, and the words.
#[derive(Clone, Copy)]
struct Parts {
    sample: f32,
    words: f32,
}

impl Parts {
    /// Each as high as the highest of the `row`. Most fonts' samples fit into `SAMPLE`: the cards stay as they are once those are drawn.
    fn of(ui: &egui::Ui, lib: &mut Library, row: &[&Family]) -> Parts {
        const SAMPLE: f32 = 32.0;
        let drawn = |f: &&Family| match lib.textures.get(&f.name) {
            Some(Some(tex)) => tex.resolution_vec2().y / ui.ctx().pixels_per_point(),
            _ => lib.sizes.dots,
        };
        let sample = row.iter().map(drawn).fold(SAMPLE, f32::max);
        Parts { sample, words: row.iter().map(|f| lib.sizes.lines(ui, f)).fold(0.0, f32::max) }
    }

    fn card(&self, ui: &egui::Ui) -> f32 {
        self.sample + ui.spacing().item_spacing.y + CARD_GAP + self.words + 2.0 * CARD_EDGE.y
    }
}

/// Lets what is drawn in `line` fade into the ground `to` at its right end.
fn fade_out(painter: &egui::Painter, line: egui::Rect, to: egui::Color32) {
    let [clear, full] = [line.right() - 28.0, line.right() - 4.0];
    let mut mesh = egui::Mesh::default();
    for (x, color) in [(clear, egui::Color32::TRANSPARENT), (full, to), (line.right(), to)] {
        mesh.colored_vertex(egui::pos2(x, line.top()), color);
        mesh.colored_vertex(egui::pos2(x, line.bottom()), color);
    }
    for i in [0, 2] {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 2, i + 3);
    }
    painter.add(mesh);
}

/// One installed family as a card: its sample, its name, how many styles, and "···" (Remove, for one you added).
fn card(ui: &mut egui::Ui, pal: &Palette, lib: &mut Library, f: &Family, size: egui::Vec2, parts: Parts) -> Option<Family> {
    let mut remove = None;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let ctx = ui.ctx().clone();
    let ppp = ctx.pixels_per_point();
    ui.painter().rect_filled(rect, CornerRadius::same(10), pal.field);
    if !lib.textures.contains_key(&f.name) {
        want_sample(&lib.samples, f, 22.0 * ppp, &ctx);
        if let Some(done) = lock(&lib.samples).done.remove(&f.name) {
            let tex = done.map(|(w, h, mask)| {
                let img = egui::ColorImage::new([w, h], mask.into_iter().map(egui::Color32::from_white_alpha).collect());
                ctx.load_texture(format!("font-sample-{}", f.name), img, egui::TextureOptions::LINEAR)
            });
            lib.textures.insert(f.name.clone(), tex);
        }
    }
    let inner = rect.shrink2(CARD_EDGE);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(inner.intersect(ui.clip_rect()));
    let across = egui::Layout::left_to_right(egui::Align::Center);
    child.allocate_ui_with_layout(vec2(inner.width(), parts.sample), across, |child| match lib.textures.get(&f.name) {
        Some(Some(tex)) => {
            // as much of the line as the card has room for (not squeezed: it fades away, so that no letter is cut)
            let size = tex.resolution_vec2() / ppp;
            let w = size.x.min(inner.width());
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(w / size.x.max(1.0), 1.0));
            let line =
                child.add(egui::Image::new(tex).uv(uv).maintain_aspect_ratio(false).fit_to_exact_size(vec2(w, size.y)).tint(pal.text));
            if w < size.x {
                fade_out(child.painter(), line.rect, pal.field);
            }
        }
        Some(None) => {
            child.label(RichText::new("No preview").size(16.0).color(pal.dim));
        }
        None => {
            child.label(RichText::new("…").size(16.0).color(pal.dim));
        }
    });
    child.add_space(CARD_GAP);
    let words = lib.sizes.words;
    child.allocate_ui_with_layout(vec2(inner.width(), parts.words), across, |ui| {
        ui.vertical(|ui| {
            ui.set_max_width(words);
            ui.label(RichText::new(&f.name).size(14.0));
            ui.label(RichText::new(styles(f)).size(12.0).color(pal.dim));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui::menu(ui, &format!("{} options", f.name), RichText::new(DOTS).size(16.0), |ui| {
                if f.yours {
                    if ui.button("Remove").clicked() {
                        remove = Some(f.clone());
                        ui.close();
                    }
                } else {
                    ui.add_enabled(false, egui::Button::new("Remove"))
                        .on_disabled_hover_text("This font comes with the system. It can only be removed with its package, not here.");
                }
            });
        });
    });
    remove
}

pub const SANS_SAMPLE: &str = "Reading is easier when Il1 and O0 look different.";
pub const MONO_SAMPLE: &str = "let total = items.len() + 10; // Il1 O0";

/// The two rows' titles, which are also their pages' names in the path above the page.
pub const TEXT_TITLE: &str = "Text";
pub const CODE_TITLE: &str = "Code and terminals";

/// The computer's half of a choice: the helper run through pkexec.
pub const HELPER: &str = "/usr/lib/yggdrasil/fontconf";

/// The two kinds of system font, each a row on the Fonts page and a page of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Code,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Text => TEXT_TITLE,
            Kind::Code => CODE_TITLE,
        }
    }

    /// What it is used for (the line at the top of its page).
    pub fn what(self) -> &'static str {
        match self {
            Kind::Text => "The font for menus, windows, documents, and web pages.",
            Kind::Code => "The font for terminals and code editors, where every letter has the same width.",
        }
    }

    pub fn choices(self) -> &'static [Choice] {
        match self {
            Kind::Text => fonts::SANS,
            Kind::Code => fonts::MONO,
        }
    }

    pub fn sample(self) -> &'static str {
        match self {
            Kind::Text => SANS_SAMPLE,
            Kind::Code => MONO_SAMPLE,
        }
    }

    /// The choice in effect for this kind.
    pub fn in_use(self, eff: &Prefs) -> &'static Choice {
        match self {
            Kind::Text => eff.sans_choice(),
            Kind::Code => eff.mono_choice(),
        }
    }
}

/// The programs and files the page uses: the real ones, or stand-ins in the tests.
#[derive(Clone, Debug)]
pub struct Tools {
    /// Your own fontconfig file and the computer's.
    pub mine: PathBuf,
    pub computer: PathBuf,
    /// pkexec, for the computer's file (None: not asked, as on a made-up system). Each program with its first arguments
    /// (fontlib::command).
    pub pkexec: Option<Vec<String>>,
    pub fc_list: Vec<String>,
    pub fc_cache: Vec<String>,
    /// Tell the panel through appearance.conf.
    pub tell_panel: bool,
    /// ygg-theme, which gives the choice to GTK's and GNOME's own font settings (None: not run, as on a made-up system).
    pub theme: Option<Vec<String>>,
    /// Ghostty's settings folder, when Ghostty is installed (None: no Ghostty row).
    pub ghostty: Option<PathBuf>,
    /// The operating system's components (None: it has none, or a made-up system).
    pub os: Option<Os>,
}

impl Default for Tools {
    fn default() -> Tools {
        Tools {
            mine: fonts::user_path(),
            computer: PathBuf::from(fonts::SYSTEM_PATH),
            pkexec: crate::fixture::get().is_none().then(|| vec!["pkexec".to_string()]),
            fc_list: vec!["fc-list".into()],
            fc_cache: vec!["fc-cache".into()],
            tell_panel: true,
            theme: crate::fixture::get().is_none().then(|| vec!["ygg-theme".to_string()]),
            ghostty: ghostty_installed().then(crate::ghostty::dir),
            os: crate::fixture::get().is_none().then(Os::here).flatten(),
        }
    }
}

/// Ghostty is installed (the fixture's list on a made-up system).
fn ghostty_installed() -> bool {
    if let Some(f) = crate::fixture::get() {
        return f.tools.iter().any(|t| t == "ghostty");
    }
    ["/usr/bin", "/usr/local/bin"].iter().any(|d| std::path::Path::new(d).join("ghostty").is_file())
}

/// `ygg-theme fonts`: the choice in effect, read from the fontconfig files, written where GTK and GNOME's settings keep a font
/// name of their own (both settings.ini, and font-name, document-font-name and monospace-font-name, which the desktop portal
/// gives to sandboxed programs).
pub fn give_to_gtk(theme: &[String]) -> Result<(), String> {
    match fontlib::command(theme).arg("fonts").stdin(std::process::Stdio::null()).output() {
        Ok(o) if o.status.success() => Ok(()),
        // its answer to a command it does not know (its help): an ygg-theme from before `fonts`
        Ok(o) if o.status.code() == Some(2) => Err("Couldn't set the GTK font: yggdrasil-theme is older than Settings.".into()),
        Ok(o) => Err(format!("Couldn't set the GTK font: {}", String::from_utf8_lossy(&o.stderr).trim())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err("Couldn't set the GTK font: yggdrasil-theme isn't installed.".into()),
        Err(e) => Err(format!("{}: {e}", theme.join(" "))),
    }
}

/// `ygg-theme fonts --check`: the families GTK's and GNOME's settings name that are not the system font, one a line (None: it
/// could not tell, as with a yggdrasil-theme from before `fonts`).
pub fn gtk_kept(theme: &[String]) -> Option<Vec<String>> {
    let o =
        fontlib::command(theme).args(["fonts", "--check"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
    let o = o.ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// The note under the system font while GTK's or GNOME's settings name other fonts.
pub fn gtk_note(kept: &[String]) -> Option<String> {
    let names = match kept {
        [] => return None,
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    };
    Some(format!("GTK apps use {names} until you set the font again."))
}

/// Setting the font on the login screen, on a thread of its own (the password box waits for an answer).
#[derive(Default)]
pub struct Login {
    pub busy: bool,
    /// The helper failed (not a cancelled password: that shows as the login screen's note).
    pub error: Option<String>,
}

/// GTK's and GNOME's own font names (`ygg-theme fonts`), on a thread of its own: set after each Use, and looked at once per run
/// of Settings and after each setting.
#[derive(Default)]
pub struct Gtk {
    pub busy: bool,
    /// Asked to set them (a Use, or Set again while the thread was busy): the thread sets them before it ends.
    pub pending: bool,
    pub checked: bool,
    /// The families they name that are not the system font (empty: they follow it).
    pub kept: Vec<String>,
    pub error: Option<String>,
}

/// Looking for a stale font cache, once per run of Settings (fontlib::heal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Heal {
    #[default]
    NotYet,
    Checking,
    Done,
    /// Done, and the cache was made again: read the fonts again.
    Refreshed,
}

/// What the two files say, and what is in effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    pub mine: Prefs,
    pub computer: Prefs,
}

impl Now {
    pub fn read(t: &Tools) -> Now {
        Now { mine: fonts::load_from(&t.mine), computer: fonts::load_from(&t.computer) }
    }

    pub fn effective(&self) -> Prefs {
        self.mine.over(self.computer)
    }
}

/// Your file after choosing `id` (a text font when `mono` is false): the other family as it was.
pub fn choose(mine: Prefs, id: &'static str, mono: bool) -> Prefs {
    if mono {
        Prefs { mono: Some(id), ..mine }
    } else {
        Prefs { sans: Some(id), ..mine }
    }
}

/// The helper's arguments for the login screen to match `eff`: a default is "-" (no file is needed for it).
pub fn login_args(eff: &Prefs) -> [&'static str; 2] {
    let s = eff.sans_choice();
    let m = eff.mono_choice();
    [if *s == fonts::SANS[0] { "-" } else { s.id }, if *m == fonts::MONO[0] { "-" } else { m.id }]
}

/// Whether the login screen already shows `eff`.
pub fn login_matches(computer: &Prefs, eff: &Prefs) -> bool {
    computer.sans_choice() == eff.sans_choice() && computer.mono_choice() == eff.mono_choice()
}

/// What Use does: your own file as it will be, and the helper's arguments for the computer's (None: it already shows that).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub mine: Prefs,
    pub login: Option<[&'static str; 2]>,
}

pub fn plan(now: &Now, id: &'static str, kind: Kind) -> Plan {
    let mine = choose(now.mine, id, kind == Kind::Code);
    let after = mine.over(now.computer);
    Plan { mine, login: (!login_matches(&now.computer, &after)).then(|| login_args(&after)) }
}

/// The note under the system font while the login screen shows something else (its password was not given): what it keeps.
pub fn login_note(now: &Now) -> Option<String> {
    let eff = now.effective();
    let mut kept = vec![];
    if now.computer.sans_choice() != eff.sans_choice() {
        kept.push(now.computer.sans_choice().name);
    }
    if now.computer.mono_choice() != eff.mono_choice() {
        kept.push(now.computer.mono_choice().name);
    }
    (!kept.is_empty()).then(|| format!("The login screen uses {} until you set the font again.", kept.join(" and ")))
}

/// How the computer's half went.
#[derive(Clone, Debug, PartialEq)]
pub enum LoginResult {
    Done,
    /// The password was not given (pkexec's 126: dismissed, 127: not authorised).
    Cancelled,
    Failed(String),
}

/// The computer's file through pkexec and the helper.
pub fn set_login(pkexec: &[String], args: [&str; 2]) -> LoginResult {
    let out = fontlib::command(pkexec)
        .args([HELPER, "set", args[0], args[1]])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output();
    match out {
        Ok(o) if o.status.success() => LoginResult::Done,
        Ok(o) if matches!(o.status.code(), Some(126) | Some(127)) => LoginResult::Cancelled,
        Ok(o) => {
            let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
            LoginResult::Failed(if e.is_empty() { "Couldn't set the login screen's font.".into() } else { e })
        }
        Err(e) => LoginResult::Failed(format!("{}: {e}", pkexec.join(" "))),
    }
}

/// What was clicked on the page.
enum Click {
    Use(&'static str, Kind),
    SetAgain,
    Open(Kind),
    /// Ghostty's font: the code font in use.
    Ghostty,
    /// GTK's and GNOME's font names: the system font again.
    GtkAgain,
}

/// The Ghostty row's button.
pub const GHOSTTY_USE: &str = "Use in Ghostty";

/// What the Ghostty row says about the font Ghostty's settings name (None: none), next to the code font in use.
pub fn ghostty_note(named: Option<&str>, code: &Choice) -> String {
    match named {
        Some(f) if f == code.family => format!("Uses {}, the code font.", code.name),
        Some(f) => format!("Uses {f}, set in its own settings."),
        None => "Uses its built-in font, because no font is set in its settings.".to_string(),
    }
}

/// Under the code fonts, where Ghostty is installed: the font it uses, and "Use in Ghostty" when that is not the code font.
fn ghostty_row(ui: &mut egui::Ui, pal: &Palette, dir: &std::path::Path, code: &Choice) -> Option<Click> {
    let named = crate::ghostty::font(dir);
    let same = named.as_deref() == Some(code.family);
    let mut click = None;
    ui::group(ui, pal, Some("Terminals"), |ui| {
        ui::row_with(
            ui,
            pal,
            true,
            |ui| {
                ui.label(RichText::new("Ghostty").size(14.0));
            },
            Some(&ghostty_note(named.as_deref(), code)),
            |ui| {
                if same {
                    ui.label(RichText::new("In use").color(pal.accent));
                } else if ui::action(ui, pal, GHOSTTY_USE).clicked() {
                    click = Some(Click::Ghostty);
                }
            },
        );
    });
    ui::footnote(ui, pal, "Changes apply when you open Ghostty. If it's already open, press Ctrl+Shift+, to reload its settings.");
    click
}

/// The choices of one kind (its own page): name, a line in that font, what it was made for, and Use or In use.
fn list(ui: &mut egui::Ui, pal: &Palette, found: &[Found], kind: Kind, current: &Choice, looking: bool) -> Option<Click> {
    let mut click = None;
    for (i, c) in kind.choices().iter().enumerate() {
        let here = found.iter().find(|f| f.choice == c).is_some_and(|f| f.file.is_some());
        let note = if here {
            c.note.to_string()
        } else if looking && std::path::Path::new(c.file).exists() {
            format!("{}. Looking for it…", c.note.trim_end_matches('.'))
        } else {
            format!("{}. Not installed.", c.note.trim_end_matches('.'))
        };
        ui::row_with(
            ui,
            pal,
            i == 0,
            |ui| {
                ui.label(RichText::new(c.name).size(14.0));
                let family = preview_name(c.id);
                if here && has_family(ui.ctx(), &family) {
                    ui.add(egui::Label::new(RichText::new(kind.sample()).size(17.0).family(egui::FontFamily::Name(family.into()))).wrap());
                }
            },
            Some(&note),
            |ui| {
                if c == current {
                    ui.label(RichText::new("In use").color(pal.accent));
                } else if here && ui::action(ui, pal, "Use").clicked() {
                    click = Some(Click::Use(c.id, kind));
                }
            },
        );
    }
    click
}

/// A row on the Fonts page: the kind, and the font in use drawn in its own letters.
fn kind_row(ui: &mut egui::Ui, pal: &Palette, first: bool, kind: Kind, current: &Choice) -> bool {
    ui::nav_row_with(
        ui,
        pal,
        first,
        &format!("{}, {}", kind.title(), current.name),
        |ui| {
            ui.label(RichText::new(kind.title()).size(14.0));
            let family = preview_name(current.id);
            let name = RichText::new(current.name).size(17.0);
            if has_family(ui.ctx(), &family) {
                ui.label(name.family(egui::FontFamily::Name(family.into())));
            } else {
                ui.label(name.color(pal.dim));
            }
        },
        None,
        |_| {},
    )
}

impl App {
    pub(crate) fn font_page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let heal = *lock(&self.font_lib.heal);
        if heal == Heal::Refreshed {
            // fontconfig's cache was made again: the choices and the cards both read anew
            *lock(&self.font_lib.heal) = Heal::Done;
            self.font_found = None;
            self.font_lib.list = None;
            self.font_lib.textures.clear();
        }
        if heal == Heal::NotYet {
            self.start_heal(ctx);
        }
        // which fonts are here, and a family for each one's line of text: once per visit (one fc-match each, side by side)
        if self.font_found.is_none() {
            let found = yggdrasil_ui::fonts::find_choices();
            yggdrasil_ui::fonts::show_previews(ctx, &found);
            self.font_found = Some(found);
        }
        let found = self.font_found.clone().unwrap_or_default();
        if !lock(&self.font_lib.gtk).checked {
            self.start_gtk(ctx, false);
        }
        let tools = self.font_lib.tools.clone();
        let now = Now::read(&tools);
        let eff = now.effective();
        let mut click = None;
        match self.app_sub {
            crate::AppSub::FontText | crate::AppSub::FontCode => {
                let kind = if self.app_sub == crate::AppSub::FontText { Kind::Text } else { Kind::Code };
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(kind.what()).color(pal.dim)).wrap());
                let looking = matches!(*lock(&self.font_lib.heal), Heal::NotYet | Heal::Checking);
                ui::group(ui, pal, None, |ui| {
                    click = list(ui, pal, &found, kind, kind.in_use(&eff), looking);
                });
                click = self.login_lines(ui, pal, &now).or(click);
                if let Some(dir) = tools.ghostty.as_deref().filter(|_| kind == Kind::Code) {
                    click = ghostty_row(ui, pal, dir, kind.in_use(&eff)).or(click);
                }
            }
            _ => {
                self.library_state(ctx);
                self.add_fonts(ui, pal, ctx);
                ui::group(ui, pal, Some("System font"), |ui| {
                    for (i, kind) in [Kind::Text, Kind::Code].into_iter().enumerate() {
                        if kind_row(ui, pal, i == 0, kind, kind.in_use(&eff)) {
                            click = Some(Click::Open(kind));
                        }
                    }
                });
                click = self.login_lines(ui, pal, &now).or(click);
                self.more_letters(ui, pal, ctx);
                ui.add_space(14.0);
                self.installed_fonts(ui, pal, ctx);
            }
        }
        match click {
            Some(Click::Use(id, kind)) => self.use_font(ctx, &now, id, kind),
            Some(Click::SetAgain) => {
                let args = login_args(&eff);
                self.start_login(ctx, args);
            }
            Some(Click::Open(Kind::Text)) => self.app_sub = crate::AppSub::FontText,
            Some(Click::Open(Kind::Code)) => self.app_sub = crate::AppSub::FontCode,
            Some(Click::GtkAgain) => self.start_gtk(ctx, true),
            Some(Click::Ghostty) => {
                if let Some(dir) = &tools.ghostty {
                    self.status = match crate::ghostty::set_font(dir, eff.mono_choice().family) {
                        Ok(_) => String::new(),
                        Err(e) => format!("Couldn't set Ghostty's font: {e}"),
                    };
                }
            }
            None => {}
        }
    }

    /// Under the system font: who follows the choice, and the login screen's state (being set, or keeping its old font).
    fn login_lines(&mut self, ui: &mut egui::Ui, pal: &Palette, now: &Now) -> Option<Click> {
        let (busy, error) = {
            let l = lock(&self.font_lib.login);
            (l.busy, l.error.clone())
        };
        ui::footnote(
            ui,
            pal,
            "Yggdrasil's apps change right away, and other apps when you reopen them. To change the login screen too, you'll need an \
             administrator's password.",
        );
        let mut click = None;
        if busy {
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.spinner();
                ui.label(RichText::new("Setting it on the login screen too…").size(12.5).color(pal.dim));
            });
        } else if let Some(note) = login_note(now) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(14.0);
                ui.label(RichText::new(note).size(12.5).color(pal.amber));
                if ui::quiet(ui, pal, "Set again").clicked() {
                    click = Some(Click::SetAgain);
                }
            });
        }
        let (gtk_busy, kept, gtk_error) = {
            let g = lock(&self.font_lib.gtk);
            (g.busy, g.kept.clone(), g.error.clone())
        };
        if let Some(note) = gtk_note(&kept).filter(|_| !gtk_busy) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(14.0);
                ui.label(RichText::new(note).size(12.5).color(pal.amber));
                if ui::quiet(ui, pal, "Set again").clicked() {
                    click = Some(Click::GtkAgain);
                }
            });
        }
        for e in [error, gtk_error].into_iter().flatten() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(14.0);
                ui.label(RichText::new(e).size(12.5).color(pal.red));
            });
        }
        click
    }

    /// GTK's and GNOME's font names on a thread: with `set`, the system font given to them (ygg-theme fonts) first; then which
    /// other fonts they still name. A request while the thread runs is done before it ends.
    fn start_gtk(&mut self, ctx: &egui::Context, set: bool) {
        let Some(theme) = self.font_lib.tools.theme.clone() else { return };
        let shared = self.font_lib.gtk.clone();
        {
            let mut g = lock(&shared);
            if set {
                g.pending = true;
                g.error = None;
            }
            if g.busy {
                return;
            }
            g.busy = true;
        }
        let ctx = ctx.clone();
        std::thread::spawn(move || loop {
            let set = std::mem::take(&mut lock(&shared).pending);
            let r = if set { give_to_gtk(&theme) } else { Ok(()) };
            let kept = gtk_kept(&theme);
            let mut g = lock(&shared);
            g.checked = true;
            g.kept = kept.unwrap_or_default();
            if let Err(e) = r {
                g.error = Some(e);
            }
            if !g.pending {
                g.busy = false;
                ctx.request_repaint();
                break;
            }
        });
    }

    /// Use: your own file at once (and the panel told), then the computer's through pkexec when it shows something else.
    fn use_font(&mut self, ctx: &egui::Context, now: &Now, id: &'static str, kind: Kind) {
        let tools = self.font_lib.tools.clone();
        let p = plan(now, id, kind);
        let after = p.mine.over(now.computer);
        let saved = fonts::save_to(&tools.mine, &p.mine).and_then(|_| {
            if tools.tell_panel {
                yggdrasil_conf::appearance::note_fonts(after.sans_choice().id, after.mono_choice().id)
            } else {
                Ok(())
            }
        });
        if let Err(e) = saved {
            self.status = format!("Couldn't save the font: {e}");
            return;
        }
        self.status.clear();
        // GTK's and GNOME's own font names, from the file just written (on a thread: a few gsettings calls)
        self.start_gtk(ctx, true);
        if let Some(args) = p.login {
            self.start_login(ctx, args);
        }
        ctx.request_repaint();
    }

    fn start_login(&mut self, ctx: &egui::Context, args: [&'static str; 2]) {
        let Some(pkexec) = self.font_lib.tools.pkexec.clone() else { return };
        let shared = self.font_lib.login.clone();
        {
            let mut l = lock(&shared);
            if l.busy {
                return;
            }
            l.busy = true;
            l.error = None;
        }
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = set_login(&pkexec, args);
            let mut l = lock(&shared);
            l.busy = false;
            // a cancelled password shows as the note (the computer's file still differs from yours)
            if let LoginResult::Failed(e) = r {
                l.error = Some(e);
            }
            ctx.request_repaint();
        });
    }

    /// Once per run: a font whose files are on disk but which fontconfig does not list means a stale cache (fontlib::heal).
    fn start_heal(&mut self, ctx: &egui::Context) {
        let shared = self.font_lib.heal.clone();
        *lock(&shared) = Heal::Checking;
        let tools = self.font_lib.tools.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = fontlib::heal(&tools.fc_list, &tools.fc_cache, |p| p.exists());
            *lock(&shared) = if matches!(r, fontlib::Healed::Refreshed(_)) { Heal::Refreshed } else { Heal::Done };
            ctx.request_repaint();
        });
    }
}

impl App {
    /// The library's state for this frame: the file guard looked for, the list read (again after a change), dropped files taken.
    fn library_state(&mut self, ctx: &egui::Context) {
        let lib = &mut self.font_lib;
        if lib.guard.is_none() {
            lib.guard = Some(fontlib::guard_ready(fontlib::GUARD));
        }
        let changed = std::mem::take(&mut lock(&lib.import).changed);
        let visit = lib.list.is_none();
        let done = {
            let mut letters = lock(&lib.letters);
            let done = *letters == Letters::Done;
            if done || (visit && *letters == Letters::Failed) {
                *letters = Letters::Idle;
            }
            done
        };
        if changed || done || visit {
            lib.changed_now = done;
            lib.list = Some(fontlib::installed());
            let here = |p: &str| crate::sys::run("pacman", &["-Q", p]).is_some();
            lib.offer = lib.tools.os.as_ref().and_then(|os| os.letters(&here));
            if changed {
                // the choices may have gained or lost a font
                self.font_found = None;
            }
        }
        let ready = matches!(lib.guard, Some(Ok(())));
        let dropped = std::mem::take(&mut lib.dropped);
        if !dropped.is_empty() && ready {
            start_import(lib.import.clone(), dropped, ctx.clone());
        }
    }

    /// The font for Japanese, Chinese and Korean, where the operating system offers it; no line otherwise.
    fn more_letters(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let state = *lock(&self.font_lib.letters);
        let (Some(c), Some(os)) = (&self.font_lib.offer, &self.font_lib.tools.os) else { return };
        ui.add_space(8.0);
        let mut op = None;
        ui::group(ui, pal, None, |ui| {
            let what = if c.installed { "Installed" } else { c.description.as_str() };
            ui::row(ui, pal, true, &c.name, Some(what), |ui| {
                if state == Letters::Busy {
                    ui.spinner();
                } else if c.installed {
                    if ui::quiet(ui, pal, "Remove").clicked() {
                        op = Some("remove");
                    }
                } else if ui::action(ui, pal, "Install").clicked() {
                    op = Some("install");
                }
            });
        });
        match state {
            Letters::Busy => ui::footnote(ui, pal, "This can take a few minutes. You can leave this page."),
            Letters::Failed => {
                let text = format!("Couldn't make that change. For details, see {}.", os.log.display());
                ui.add(egui::Label::new(RichText::new(text).size(12.5).color(pal.amber)).wrap());
            }
            _ if self.font_lib.changed_now && c.installed => {
                ui::footnote(ui, pal, "Yggdrasil's apps show these letters now. Other apps show them when you reopen them.");
            }
            _ => {}
        }
        if let Some(op) = op {
            *lock(&self.font_lib.letters) = Letters::Busy;
            let (os, shared, ctx) = (os.clone(), self.font_lib.letters.clone(), ctx.clone());
            std::thread::spawn(move || {
                let done = os.change_letters(op);
                *lock(&shared) = if done { Letters::Done } else { Letters::Failed };
                ctx.request_repaint();
            });
        }
    }

    /// Adding fonts, at the top of the page: the drop area with "Browse and install fonts", then what was not installed.
    fn add_fonts(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let lib = &mut self.font_lib;
        // Heimdall's file guard checks every font first: without it there is no Add fonts at all (an older one is said below)
        if !matches!(lib.guard, Some(Ok(()) | Err(fontlib::GuardMissing::TooOld))) {
            return;
        }
        let ready = matches!(lib.guard, Some(Ok(())));
        let (busy, note, items) = {
            let st = lock(&lib.import);
            (st.busy, st.note.clone(), st.items.clone())
        };
        let mut browse_now = false;
        let mut anyway = None;
        let mut clear = false;
        ui.add_space(14.0);
        ui.label(RichText::new("Add fonts").strong().color(pal.dim));
        ui.add_space(4.0);
        // (its box is as high as what is in it, and painted behind that)
        let bg = ui.painter().add(egui::Shape::Noop);
        let zone = egui::Frame::new().inner_margin(14.0).show(ui, |ui| {
            ui.set_min_size(vec2(ui.available_width(), 88.0));
            ui.vertical_centered(|ui| {
                if ready {
                    ui.label(RichText::new("Drag and drop to install").size(17.0));
                    ui.label(
                        RichText::new(
                            "TrueType, OpenType, collections, and WOFF2 fonts, or a .zip of them. Heimdall's file guard checks each file first.",
                        )
                        .size(12.0)
                        .color(pal.dim),
                    );
                    ui.add_space(6.0);
                    ui.add_enabled_ui(!busy, |ui| {
                        if ui::action(ui, pal, "Browse and install fonts").clicked() {
                            browse_now = true;
                        }
                    });
                } else {
                    let why = "To install new fonts, you need a newer Heimdall privacy package (its file guard can't check fonts yet).";
                    ui.add_space(24.0);
                    ui.add(egui::Label::new(RichText::new(why).color(pal.amber)).wrap());
                }
            });
        });
        let hot = lib.hover && ready;
        let (fill, edge) = if hot { (pal.select, Stroke::new(2.0, pal.accent)) } else { (pal.field, Stroke::new(1.0, pal.border)) };
        let shape = egui::epaint::RectShape::new(zone.response.rect, CornerRadius::same(12), fill, edge, egui::StrokeKind::Inside);
        ui.painter().set(bg, shape);
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Checking the files…").color(pal.dim));
            });
        }
        if let Some(n) = &note {
            ui.add(egui::Label::new(RichText::new(n).size(12.5)).wrap());
        }
        if !items.is_empty() {
            ui::group(ui, pal, None, |ui| {
                for (i, inc) in items.iter().enumerate() {
                    let (what, color) = match (&inc.problem, &inc.verdict) {
                        (Some(p), _) => (format!("Not installed: {p}"), pal.red),
                        (None, Some(v)) => (format!("Warning from Heimdall: {}", v.words()), pal.amber),
                        _ => (String::new(), pal.dim),
                    };
                    let title = match &inc.family {
                        Some(f) => format!("{} ({f})", inc.name),
                        None => inc.name.clone(),
                    };
                    ui::row_with(
                        ui,
                        pal,
                        i == 0,
                        |ui| {
                            ui.add(egui::Label::new(RichText::new(&title).size(14.0)).wrap());
                            ui.add(egui::Label::new(RichText::new(&what).size(12.0).color(color)).wrap());
                        },
                        None,
                        |ui| {
                            if inc.warned() && ui::quiet(ui, pal, "Install anyway").clicked() {
                                anyway = Some(i);
                            }
                        },
                    );
                }
                if ui::quiet(ui, pal, "Done").clicked() {
                    clear = true;
                }
            });
        }
        if browse_now {
            browse(lib.import.clone(), ctx.clone());
        }
        if let Some(i) = anyway {
            install_anyway(lib.import.clone(), i, ctx.clone());
        }
        if clear {
            let mut st = lock(&lib.import);
            st.items.clear();
            st.note = None;
        }
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// The installed fonts as cards, with a search box, at the bottom of the page.
    fn installed_fonts(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let lib = &mut self.font_lib;
        let list = lib.list.clone().unwrap_or_default();
        let mut remove = None;
        let title = format!("Installed fonts ({})", list.len());
        let mut search = |ui: &mut egui::Ui| {
            let field = egui::TextEdit::singleline(&mut lib.search).hint_text("Search fonts").desired_width(220.0).margin(FIELD);
            ui.add(field).accessible_name("Search fonts");
        };
        // the search box at the end of the line, or under it where there is no room for both
        let fits = ui::width_of(ui, &title, egui::TextStyle::Body.resolve(ui.style()).size) + 250.0 < ui.available_width();
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).strong().color(pal.dim));
            if fits {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), &mut search);
            }
        });
        if !fits {
            search(ui);
        }
        ui.add_space(6.0);
        let shown = fontlib::search(&list, &lib.search);
        let gap = 10.0;
        let cols = ((ui.available_width() + gap) / (240.0 + gap)).floor().max(1.0) as usize;
        let width = (ui.available_width() - gap * (cols - 1) as f32) / cols as f32;
        lib.sizes.fit(ui, width);
        for row in shown.chunks(cols) {
            let parts = Parts::of(ui, lib, row);
            let height = parts.card(ui).max(104.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for f in row {
                    if let Some(r) = card(ui, pal, lib, f, vec2(width, height), parts) {
                        remove = Some(r);
                    }
                }
            });
            ui.add_space(4.0);
        }
        if shown.is_empty() {
            ui.label(RichText::new("No fonts found").color(pal.dim));
        }
        if let Some(f) = remove {
            remove_family(lib.import.clone(), f, ctx.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sample that is wider than its card fades into the card at the end instead of being cut in the middle of a letter; one that
    /// fits is all there.
    #[test]
    fn a_sample_too_wide_for_its_card_fades_away() {
        let pal = yggdrasil_ui::theme::palette(true);
        let family = Family { name: "Example Sans".into(), faces: 1, files: vec![], yours: false, sample: None };
        for (wide, fades) in [(600, true), (100, false)] {
            let ctx = egui::Context::default();
            let mut lib = Library::default();
            let img = egui::ColorImage::filled([wide, 30], egui::Color32::WHITE);
            lib.textures.insert(family.name.clone(), Some(ctx.load_texture("sample", img, egui::TextureOptions::LINEAR)));
            let out = ctx.run_ui(Default::default(), |ui| {
                card(ui, &pal, &mut lib, &family, vec2(200.0, 100.0), Parts { sample: 30.0, words: 38.0 });
            });
            let meshes = out.shapes.iter().filter_map(|s| if let egui::Shape::Mesh(m) = &s.shape { Some(m) } else { None });
            let fade = meshes.into_iter().find(|m| m.vertices.iter().any(|v| v.color == pal.field) && m.texture_id == Default::default());
            let end = fade.map(|m| m.calc_bounds().right());
            out.drop_without_applying_deltas();
            assert_eq!(end, fades.then_some(200.0 - CARD_EDGE.x), "a sample {wide} wide");
        }
    }

    #[test]
    fn choosing_keeps_the_other_family() {
        let mine = Prefs { sans: None, mono: Some("opendyslexic-mono") };
        assert_eq!(choose(mine, "lexend", false), Prefs { sans: Some("lexend"), mono: Some("opendyslexic-mono") });
        assert_eq!(choose(mine, "noto-sans-mono", true), Prefs { sans: None, mono: Some("noto-sans-mono") });
    }

    #[test]
    fn the_login_screen_gets_what_is_in_effect() {
        let now = Now { mine: Prefs { sans: Some("noto-sans"), mono: None }, computer: Prefs::default() };
        let eff = now.effective();
        assert_eq!(login_args(&eff), ["noto-sans", "-"]);
        assert!(!login_matches(&now.computer, &eff));
        // your own Atkinson Hyperlegible over the computer's OpenDyslexic: the login screen goes back to the default (no file)
        let now = Now {
            mine: Prefs { sans: Some("atkinson-hyperlegible"), mono: None },
            computer: Prefs { sans: Some("opendyslexic"), mono: None },
        };
        assert_eq!(login_args(&now.effective()), ["-", "-"]);
        assert!(!login_matches(&now.computer, &now.effective()));
        // the computer's choice with nothing of your own: already the same
        let now = Now { mine: Prefs::default(), computer: Prefs { sans: Some("lexend"), mono: Some("opendyslexic-mono") } };
        assert!(login_matches(&now.computer, &now.effective()));
        assert_eq!(login_args(&now.effective()), ["lexend", "opendyslexic-mono"]);
    }

    #[test]
    fn the_helper_takes_what_the_page_sends() {
        for s in fonts::SANS {
            for m in fonts::MONO {
                let [a, b] = login_args(&Prefs { sans: Some(s.id), mono: Some(m.id) });
                assert!(Prefs::from_ids(a, b).is_some(), "{a} {b}");
            }
        }
    }

    #[test]
    fn use_writes_your_file_and_the_computers() {
        // nothing chosen anywhere: Lexend for text is yours and the login screen's
        let now = Now { mine: Prefs::default(), computer: Prefs::default() };
        let p = plan(&now, "lexend", Kind::Text);
        assert_eq!(p, Plan { mine: Prefs { sans: Some("lexend"), mono: None }, login: Some(["lexend", "-"]) });
        // a code font keeps the text font you have, and the computer gets both
        let now = Now { mine: Prefs { sans: Some("lexend"), mono: None }, computer: Prefs { sans: Some("lexend"), mono: None } };
        let p = plan(&now, "opendyslexic-mono", Kind::Code);
        assert_eq!(p.mine, Prefs { sans: Some("lexend"), mono: Some("opendyslexic-mono") });
        assert_eq!(p.login, Some(["lexend", "opendyslexic-mono"]));
        // the login screen already shows it (the installer wrote it): no password asked
        let now = Now { mine: Prefs::default(), computer: Prefs { sans: Some("atkinson-hyperlegible-next"), mono: None } };
        let p = plan(&now, "atkinson-hyperlegible-next", Kind::Text);
        assert_eq!(p.login, None);
        // back to Atkinson Hyperlegible, the default: the computer's file goes (both "-")
        let now = Now { mine: Prefs { sans: Some("lexend"), mono: None }, computer: Prefs { sans: Some("lexend"), mono: None } };
        assert_eq!(plan(&now, "atkinson-hyperlegible", Kind::Text).login, Some(["-", "-"]));
    }

    #[test]
    fn the_note_says_what_the_login_screen_keeps() {
        let same = Now { mine: Prefs { sans: Some("lexend"), mono: None }, computer: Prefs { sans: Some("lexend"), mono: None } };
        assert_eq!(login_note(&same), None);
        let text = Now { mine: Prefs { sans: Some("lexend"), mono: None }, computer: Prefs::default() };
        assert_eq!(login_note(&text).as_deref(), Some("The login screen uses Atkinson Hyperlegible until you set the font again."));
        let both = Now { mine: Prefs { sans: Some("lexend"), mono: Some("opendyslexic-mono") }, computer: Prefs::default() };
        assert_eq!(
            login_note(&both).as_deref(),
            Some("The login screen uses Atkinson Hyperlegible and Atkinson Hyperlegible Mono until you set the font again.")
        );
    }

    /// A scratch folder with a stand-in pkexec that logs its arguments and answers `code` (0 also copies your file over the
    /// computer's, as the helper would write the same choice), and a stand-in ygg-theme that logs its arguments (theme.log).
    fn scratch(tag: &str, code: i32) -> (PathBuf, Tools) {
        let dir = std::env::temp_dir().join(format!("ygg-fonts-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mine, computer, log) = (dir.join("mine.conf"), dir.join("computer.conf"), dir.join("pkexec.log"));
        let copy = if code == 0 { format!("cp '{}' '{}'\n", mine.display(), computer.display()) } else { String::new() };
        let script = dir.join("pkexec");
        std::fs::write(&script, format!("#!/bin/sh\necho \"$@\" >> '{}'\n{copy}echo refused >&2\nexit {code}\n", log.display())).unwrap();
        let theme = dir.join("ygg-theme");
        std::fs::write(&theme, format!("#!/bin/sh\necho \"$@\" >> '{}'\n", dir.join("theme.log").display())).unwrap();
        let tools = Tools {
            mine,
            computer,
            pkexec: Some(vec!["/bin/sh".into(), script.display().to_string()]),
            fc_list: vec!["false".into()],
            fc_cache: vec!["false".into()],
            tell_panel: false,
            theme: Some(vec!["/bin/sh".into(), theme.display().to_string()]),
            ghostty: None,
            os: None,
        };
        (dir, tools)
    }

    #[test]
    fn ygg_themes_answers() {
        let (dir, t) = scratch("theme", 0);
        assert_eq!(give_to_gtk(t.theme.as_ref().unwrap()), Ok(()));
        assert_eq!(gtk_kept(t.theme.as_ref().unwrap()), Some(vec![]));
        assert_eq!(std::fs::read_to_string(dir.join("theme.log")).unwrap(), "fonts\nfonts --check\n");
        let sh = |script: &str| vec!["/bin/sh".to_string(), "-c".into(), script.into(), "ygg-theme".into()];
        assert_eq!(gtk_kept(&sh("printf 'Noto Sans\\n\\nHack\\n'")), Some(vec!["Noto Sans".to_string(), "Hack".to_string()]));
        assert_eq!(gtk_kept(&sh("echo help >&2; exit 2")), None, "an older ygg-theme cannot tell");
        assert_eq!(give_to_gtk(&sh("echo 'no home' >&2; exit 1")).unwrap_err(), "Couldn't set the GTK font: no home");
        let older = give_to_gtk(&sh("echo 'ygg-theme: the help' >&2; exit 2"));
        assert_eq!(older.unwrap_err(), "Couldn't set the GTK font: yggdrasil-theme is older than Settings.");
        assert_eq!(
            give_to_gtk(&["/nonexistent/ygg-theme".into()]).unwrap_err(),
            "Couldn't set the GTK font: yggdrasil-theme isn't installed."
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pkexecs_answers() {
        for (code, want) in [
            (0, LoginResult::Done),
            (126, LoginResult::Cancelled),
            (127, LoginResult::Cancelled),
            (1, LoginResult::Failed("refused".into())),
        ] {
            let (dir, t) = scratch(&format!("answer-{code}"), code);
            assert_eq!(set_login(t.pkexec.as_ref().unwrap(), ["lexend", "-"]), want, "{code}");
            assert_eq!(std::fs::read_to_string(dir.join("pkexec.log")).unwrap(), format!("{HELPER} set lexend -\n"));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn the_gtk_note_names_what_is_kept() {
        assert_eq!(gtk_note(&[]), None);
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(gtk_note(&names(&["Hack"])).as_deref(), Some("GTK apps use Hack until you set the font again."));
        assert_eq!(
            gtk_note(&names(&["Noto Sans", "Cantarell", "Hack"])).as_deref(),
            Some("GTK apps use Noto Sans, Cantarell, and Hack until you set the font again.")
        );
    }

    // ------------------------------------------------------------------ the page itself, driven headless

    struct Page {
        ctx: egui::Context,
        app: App,
    }

    fn input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 2400.0))),
            events,
            ..Default::default()
        }
    }

    impl Page {
        fn new(tools: Tools) -> Page {
            let mut app = App::bare();
            app.page = crate::Page::Appearance;
            app.app_sub = crate::AppSub::Font;
            // every font here (no previews drawn: their names show in the plain font), no cards, the guard ready, the cache fine
            let all = fonts::SANS.iter().chain(fonts::MONO);
            app.font_found = Some(all.map(|c| Found { choice: c, file: Some(PathBuf::from(c.file)) }).collect());
            app.font_lib.list = Some(vec![]);
            app.font_lib.guard = Some(Ok(()));
            *lock(&app.font_lib.heal) = Heal::Done;
            // GTK's font names already looked at (a test that wants the look sets this back)
            lock(&app.font_lib.gtk).checked = true;
            app.font_lib.tools = tools;
            Page { ctx: egui::Context::default(), app }
        }

        /// One frame: the texts drawn, top to bottom, with where they are.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
            let pal = yggdrasil_ui::theme::palette(true);
            let app = &mut self.app;
            let out = self.ctx.run_ui(input(events), |ui| {
                let ctx = ui.ctx().clone();
                app.font_page(ui, &pal, &ctx);
            });
            fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
                match s {
                    egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            let mut texts = vec![];
            for s in &out.shapes {
                walk(&s.shape, &mut texts);
            }
            out.drop_without_applying_deltas();
            texts.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
            texts
        }

        /// The filled boxes drawn in a frame.
        fn frame_rects(&mut self) -> Vec<egui::Rect> {
            let pal = yggdrasil_ui::theme::palette(true);
            let app = &mut self.app;
            let out = self.ctx.run_ui(input(vec![]), |ui| {
                let ctx = ui.ctx().clone();
                app.font_page(ui, &pal, &ctx);
            });
            let rects = out.shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = &s.shape { Some(r.rect) } else { None }).collect();
            out.drop_without_applying_deltas();
            rects
        }

        /// A click on the `nth` text that reads `label`, top to bottom.
        fn click(&mut self, label: &str, nth: usize) {
            let texts = self.frame(vec![]);
            let at = texts.iter().filter(|(t, _)| t == label).nth(nth).unwrap_or_else(|| panic!("no {label:?} #{nth}")).1.center();
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(at)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
        }

        fn wait_for_login(&self) {
            for _ in 0..200 {
                if !lock(&self.app.font_lib.login).busy {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the login screen's thread did not finish");
        }

        fn wait_for_gtk(&self) {
            for _ in 0..200 {
                if !lock(&self.app.font_lib.gtk).busy {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("GTK's thread did not finish");
        }
    }

    fn order(texts: &[(String, egui::Rect)], want: &[&str]) {
        let names: Vec<&str> = texts.iter().map(|(t, _)| t.as_str()).collect();
        let at: Vec<usize> = want.iter().map(|w| names.iter().position(|n| n == w).unwrap_or_else(|| panic!("{w:?} not drawn"))).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{want:?} not in that order: {names:?}");
    }

    /// YGG-678: a system that offers `id` as a component; its command writes its words down and answers `code`.
    fn system(dir: &std::path::Path, id: &str, code: i32) -> Os {
        let components = dir.join("components.json");
        let entry = r#"{"components":[{"id":"ID","name":"East Asian letters","description":"A font.","packages":["no-such-package"]}]}"#;
        std::fs::write(&components, entry.replace("ID", id)).unwrap();
        let command = dir.join("os-apps");
        std::fs::write(&command, format!("#!/bin/sh\necho \"$@\" >> '{}'\necho told\nexit {code}\n", dir.join("os.log").display()))
            .unwrap();
        Os {
            command: vec!["/bin/sh".into(), command.display().to_string()],
            components,
            sudo: dir.join("none"),
            log: dir.join("state/fonts.log"),
        }
    }

    fn wait_for_letters(p: &Page) {
        for _ in 0..500 {
            if *lock(&p.app.font_lib.letters) != Letters::Busy {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the installation did not finish");
    }

    #[test]
    fn a_system_without_the_letters_offers_none() {
        let (dir, mut t) = scratch("letters-none", 0);
        for os in [None, Some(system(&dir, "steam", 0))] {
            t.os = os;
            let mut p = Page::new(t.clone());
            p.app.font_lib.list = None;
            let texts = p.frame(vec![]);
            assert!(!texts.iter().any(|(t, _)| t == "Install" || t == "East Asian letters"), "{texts:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// (No package of the made-up system is installed, whatever its command answers.)
    #[test]
    fn the_letters_are_installed_and_removed_with_one_click() {
        for code in [0, 1] {
            let (dir, mut t) = scratch(&format!("letters-{code}"), 0);
            t.os = Some(system(&dir, LETTERS, code));
            let mut p = Page::new(t);
            p.app.font_lib.list = None;
            order(&p.frame(vec![]), &["System font", "East Asian letters", "A font."]);
            p.click("Install", 0);
            wait_for_letters(&p);
            let failed =
                |texts: &[(String, egui::Rect)]| texts.iter().any(|(t, _)| t.starts_with("Couldn't make that change. For details, see "));
            assert_eq!(failed(&p.frame(vec![])), code != 0);
            assert_eq!(p.app.font_lib.changed_now, code == 0, "the lists were read again");
            // as the package manager has it afterwards
            p.app.font_lib.offer.as_mut().unwrap().installed = true;
            order(&p.frame(vec![]), &["East Asian letters", "Installed"]);
            p.click("Remove", 0);
            wait_for_letters(&p);
            p.frame(vec![]);
            assert_eq!(std::fs::read_to_string(dir.join("os.log")).unwrap(), format!("install {LETTERS}\nremove {LETTERS}\n"));
            assert_eq!(std::fs::read_to_string(dir.join("state/fonts.log")).unwrap(), "told\n");
            // another visit: what was said is over
            p.app.font_lib.list = None;
            assert!(!failed(&p.frame(vec![])) && !p.app.font_lib.changed_now);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn without_heimdalls_file_guard_there_is_no_add_fonts() {
        let (dir, t) = scratch("noguard", 0);
        let mut p = Page::new(t);
        p.app.font_lib.guard = Some(Err(fontlib::GuardMissing::Absent));
        let texts = p.frame(vec![]);
        for gone in ["Add fonts", "Drag and drop to install", "Browse and install fonts"] {
            assert!(!texts.iter().any(|(t, _)| t == gone), "{gone:?} is drawn");
        }
        assert!(!texts.iter().any(|(t, _)| t.contains("file guard")), "nothing says what is missing");
        assert!(texts.iter().any(|(t, _)| t == "System font"), "the rest of the page is there");
        // an older guard: installed but it cannot check fonts yet, which the page says
        p.app.font_lib.guard = Some(Err(fontlib::GuardMissing::TooOld));
        let texts = p.frame(vec![]);
        assert!(texts.iter().any(|(t, _)| t == "Add fonts"));
        assert!(texts.iter().any(|(t, _)| t.starts_with("To install new fonts, you need a newer Heimdall")), "{texts:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_fonts_page_adds_first_then_the_two_rows_then_the_cards() {
        let (dir, t) = scratch("page", 0);
        let mut p = Page::new(t);
        let texts = p.frame(vec![]);
        order(
            &texts,
            &[
                "Add fonts",
                "Drag and drop to install",
                "Browse and install fonts",
                "System font",
                TEXT_TITLE,
                "Atkinson Hyperlegible",
                CODE_TITLE,
                "Atkinson Hyperlegible Mono",
                "Installed fonts (0)",
            ],
        );
        for gone in ["Size", "Text and control size", "Login screen", "Use these fonts on the login screen", "Use"] {
            assert!(!texts.iter().any(|(t, _)| t == gone), "{gone:?} is still on the page");
        }
        // the rows open their pages
        p.click(TEXT_TITLE, 0);
        assert!(p.app.app_sub == crate::AppSub::FontText);
        assert_eq!(p.app.path(), ["Appearance", "Fonts", "Text"]);
        p.app.back();
        p.click(CODE_TITLE, 0);
        assert!(p.app.app_sub == crate::AppSub::FontCode);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The names and the "…" of the cards in a row stood as high as each one's sample was. The search box is as the one for settings.
    #[test]
    fn the_cards_in_a_row_stand_in_line_and_the_search_has_room() {
        let (dir, t) = scratch("row", 0);
        let mut p = Page::new(t);
        let names = ["Low", "High", "None", "Long"];
        let family = |name: &str| Family { name: name.into(), faces: 1, files: vec![], yours: false, sample: None };
        for zoom in [1.0, 1.75] {
            for (name, high) in [("Low", Some(24)), ("High", Some(47)), ("None", None), ("Long", Some(30))] {
                let image = |high| egui::ColorImage::filled([100, (high as f32 * zoom) as usize], egui::Color32::WHITE);
                let sample = high.map(|h| p.ctx.load_texture(name, image(h), egui::TextureOptions::LINEAR));
                p.app.font_lib.textures.insert(name.into(), sample);
            }
            p.app.font_lib.list = Some(names.map(family).into());
            p.ctx.set_zoom_factor(zoom);
            p.frame(vec![]);
            p.frame(vec![]);
            let texts = p.frame(vec![]);
            let tops = |what: &str| -> Vec<f32> { texts.iter().filter(|(t, _)| t == what).map(|(_, r)| r.top()).collect() };
            let row: Vec<f32> = names.iter().flat_map(|n| tops(n)).collect();
            let (styles, dots) = (tops("1 style"), tops(DOTS));
            assert_eq!((row.len(), styles.len(), dots.len()), (4, 4, 4), "{texts:?}");
            // (as many as the page has room for are in the first row)
            let first = row.iter().filter(|y| (**y - row[0]).abs() < 30.0).count();
            assert!(first > 1);
            for all in [&row, &styles, &dots] {
                assert!(all[..first].iter().all(|y| (y - all[0]).abs() < 0.1), "{zoom}: {row:?} {styles:?} {dots:?}");
            }
        }
        // a name on two lines leaves the dots in line, too
        p.ctx.set_zoom_factor(1.0);
        p.app.font_lib.list = Some(["Low", &"A long name ".repeat(6)].map(family).into());
        p.frame(vec![]);
        let texts = p.frame(vec![]);
        let of = |what: &str| -> Vec<f32> { texts.iter().filter(|(t, _)| t == what).map(|(_, r)| r.top()).collect() };
        let (dots, low) = (of(DOTS), of("Low"));
        assert!(dots[0] == dots[1] && low[0] == of(&"A long name ".repeat(6))[0], "{texts:?}");
        let hint = texts.iter().find(|(t, _)| t == "Search fonts").unwrap().1;
        assert!(p.frame_rects().iter().any(|r| (hint.left() - r.left() - 8.0).abs() < 0.5 && (hint.top() - r.top() - 6.0).abs() < 1.5));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A thousand fonts are measured once, and not for every frame.
    #[test]
    fn the_cards_are_measured_once_for_a_width_a_text_size_and_a_list() {
        let (dir, t) = scratch("measured", 0);
        let mut p = Page::new(t);
        let family = |i: usize| Family { name: format!("A family {i}"), faces: 1, files: vec![], yours: false, sample: None };
        p.app.font_lib.list = Some((0..200).map(family).collect());
        let measured = |p: &mut Page| {
            p.frame(vec![]);
            p.frame(vec![]);
            std::mem::take(&mut p.app.font_lib.sizes.measured)
        };
        assert_eq!((measured(&mut p), measured(&mut p)), (200, 0));
        // one that gets another style, and a new one
        let list = p.app.font_lib.list.as_mut().unwrap();
        list[3].faces = 2;
        list.push(family(200));
        assert_eq!((measured(&mut p), measured(&mut p)), (2, 0));
        p.ctx.set_zoom_factor(1.5);
        // (the page gets its new width a frame later)
        assert!(measured(&mut p) >= 201 && measured(&mut p) == 0, "another text size");
        // a name that needs more lines makes its card higher, and so does a narrow one
        let top = |p: &mut Page, name: &str| p.frame(vec![]).iter().find(|(t, _)| t == name).unwrap().1.top();
        let before = top(&mut p, "A family 19");
        p.app.font_lib.list.as_mut().unwrap()[0].name = "A family with a very long name ".repeat(9);
        assert!(top(&mut p, "A family 19") > before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_kinds_page_lists_its_choices_the_default_first() {
        let (dir, t) = scratch("kinds", 0);
        let mut p = Page::new(t);
        for (sub, kind) in [(crate::AppSub::FontText, Kind::Text), (crate::AppSub::FontCode, Kind::Code)] {
            p.app.app_sub = sub;
            let texts = p.frame(vec![]);
            let names: Vec<&str> = kind.choices().iter().map(|c| c.name).collect();
            order(&texts, &names);
            assert_eq!(names[0], if kind == Kind::Text { "Atkinson Hyperlegible" } else { "Atkinson Hyperlegible Mono" });
            assert_eq!(texts.iter().filter(|(t, _)| t == "In use").count(), 1);
            assert_eq!(texts.iter().filter(|(t, _)| t == "Use").count(), names.len() - 1);
            assert!(texts.iter().any(|(t, _)| t == kind.what()));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn use_sets_your_font_and_the_login_screens() {
        let (dir, t) = scratch("use", 0);
        let mut p = Page::new(t.clone());
        p.app.app_sub = crate::AppSub::FontText;
        // the Use buttons: Atkinson Hyperlegible Next, Lexend, OpenDyslexic, Noto Sans
        p.click("Use", 1);
        assert_eq!(fonts::load_from(&t.mine), Prefs { sans: Some("lexend"), mono: None }, "your file at once");
        // and GTK's and GNOME's own font names, from that file (ygg-theme fonts), then looked at again
        p.wait_for_gtk();
        assert_eq!(std::fs::read_to_string(dir.join("theme.log")).unwrap(), "fonts\nfonts --check\n");
        p.wait_for_login();
        assert_eq!(std::fs::read_to_string(dir.join("pkexec.log")).unwrap(), format!("{HELPER} set lexend -\n"));
        assert_eq!(fonts::load_from(&t.computer), Prefs { sans: Some("lexend"), mono: None }, "and the computer's");
        let texts = p.frame(vec![]);
        assert!(!texts.iter().any(|(t, _)| t.starts_with("The login screen uses")));
        assert_eq!(texts.iter().filter(|(t, _)| t == "In use").count(), 1);
        order(&texts, &["Lexend", "In use", "OpenDyslexic"]);
        // a code font (the Use buttons: OpenDyslexic Mono, Noto Sans Mono): the login screen gets both, the text font as it was
        p.app.app_sub = crate::AppSub::FontCode;
        p.click("Use", 0);
        p.wait_for_login();
        assert_eq!(fonts::load_from(&t.mine), Prefs { sans: Some("lexend"), mono: Some("opendyslexic-mono") });
        let log = std::fs::read_to_string(dir.join("pkexec.log")).unwrap();
        assert_eq!(log.lines().nth(1), Some(format!("{HELPER} set lexend opendyslexic-mono").as_str()));
        p.wait_for_gtk();
        assert_eq!(std::fs::read_to_string(dir.join("theme.log")).unwrap(), "fonts\nfonts --check\n".repeat(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_note_says_when_gtk_keeps_other_fonts_and_set_again_gives_it_the_system_font() {
        let (dir, mut t) = scratch("gtk", 0);
        // a stand-in ygg-theme on a computer whose GTK and GNOME settings name KDE's old fonts until `fonts` has run
        let (log, done, theme) = (dir.join("theme.log"), dir.join("done"), dir.join("ygg-theme-kept"));
        let script = format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$2\" = --check ]; then [ -e '{1}' ] || printf 'Noto Sans\\nHack\\n'; else : > '{1}'; fi\n",
            log.display(),
            done.display()
        );
        std::fs::write(&theme, script).unwrap();
        t.theme = Some(vec!["/bin/sh".into(), theme.display().to_string()]);
        let mut p = Page::new(t);
        lock(&p.app.font_lib.gtk).checked = false;
        // the page looks once (nothing written), then says so, here and on each kind's page
        p.frame(vec![]);
        p.wait_for_gtk();
        let note = "GTK apps use Noto Sans and Hack until you set the font again.";
        let texts = p.frame(vec![]);
        assert!(texts.iter().any(|(t, _)| t == note), "{texts:?}");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "fonts --check\n");
        p.frame(vec![]);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "fonts --check\n", "once per run");
        p.app.app_sub = crate::AppSub::FontCode;
        assert!(p.frame(vec![]).iter().any(|(t, _)| t == note));
        // Set again: the system font given to them, and the note gone
        p.click("Set again", 0);
        p.wait_for_gtk();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "fonts --check\nfonts\nfonts --check\n");
        assert!(!p.frame(vec![]).iter().any(|(t, _)| t == note));
        assert!(fonts::load_from(&p.app.font_lib.tools.mine) == Prefs::default(), "your fontconfig file is not touched");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_ghostty_row_writes_its_font_only_when_chosen() {
        assert_eq!(ghostty_note(None, &fonts::MONO[0]), "Uses its built-in font, because no font is set in its settings.");
        assert_eq!(ghostty_note(Some("Hack"), &fonts::MONO[0]), "Uses Hack, set in its own settings.");
        assert_eq!(ghostty_note(Some("Atkinson Hyperlegible Mono"), &fonts::MONO[0]), "Uses Atkinson Hyperlegible Mono, the code font.");
        let (dir, mut t) = scratch("ghostty", 0);
        let g = dir.join("ghostty");
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(g.join("config.ghostty"), "theme = Yggdrasil\n").unwrap();
        t.ghostty = Some(g.clone());
        let mut p = Page::new(t);
        // not on the text fonts' page
        p.app.app_sub = crate::AppSub::FontText;
        assert!(!p.frame(vec![]).iter().any(|(t, _)| t == "Ghostty"));
        // on the code fonts' page, under them: nothing written by showing it
        p.app.app_sub = crate::AppSub::FontCode;
        let texts = p.frame(vec![]);
        order(&texts, &["Atkinson Hyperlegible Mono", "Noto Sans Mono", "Terminals", "Ghostty"]);
        assert!(texts.iter().any(|(t, _)| t == GHOSTTY_USE));
        assert!(texts.iter().any(|(t, _)| t == "Uses its built-in font, because no font is set in its settings."));
        assert_eq!(std::fs::read_to_string(g.join("config.ghostty")).unwrap(), "theme = Yggdrasil\n");
        // chosen: the code font in use, one line added
        p.click(GHOSTTY_USE, 0);
        assert_eq!(
            std::fs::read_to_string(g.join("config.ghostty")).unwrap(),
            "theme = Yggdrasil\nfont-family = Atkinson Hyperlegible Mono\n"
        );
        let texts = p.frame(vec![]);
        assert!(texts.iter().any(|(t, _)| t == "Uses Atkinson Hyperlegible Mono, the code font."));
        assert_eq!(texts.iter().filter(|(t, _)| t == "In use").count(), 2, "the code font and Ghostty's");
        assert!(!texts.iter().any(|(t, _)| t == GHOSTTY_USE));
        // another code font: Ghostty keeps its font until it is chosen again
        p.click("Use", 0);
        // the login screen's and GTK's steps run on their own threads and add or take away notes as they end, which moves the
        // rows: wait for them, or the next click can land where the button was a frame before (a CI run of 855e506)
        p.wait_for_login();
        p.wait_for_gtk();
        assert_eq!(fonts::load_from(&p.app.font_lib.tools.mine).mono, Some("opendyslexic-mono"));
        assert_eq!(
            std::fs::read_to_string(g.join("config.ghostty")).unwrap(),
            "theme = Yggdrasil\nfont-family = Atkinson Hyperlegible Mono\n"
        );
        let texts = p.frame(vec![]);
        assert!(texts.iter().any(|(t, _)| t == "Uses Atkinson Hyperlegible Mono, set in its own settings."));
        p.click(GHOSTTY_USE, 0);
        assert_eq!(std::fs::read_to_string(g.join("config.ghostty")).unwrap(), "theme = Yggdrasil\nfont-family = OpenDyslexicMono\n");
        p.wait_for_login();
        p.wait_for_gtk();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_the_password_your_font_still_applies_and_a_note_says_so() {
        let (dir, t) = scratch("cancel", 126);
        let mut p = Page::new(t.clone());
        p.app.app_sub = crate::AppSub::FontText;
        p.click("Use", 0);
        p.wait_for_login();
        assert_eq!(fonts::load_from(&t.mine), Prefs { sans: Some("atkinson-hyperlegible-next"), mono: None });
        assert!(!t.computer.exists(), "the computer's file is not written");
        let note = "The login screen uses Atkinson Hyperlegible until you set the font again.";
        let texts = p.frame(vec![]);
        assert!(texts.iter().any(|(t, _)| t == note), "{texts:?}");
        assert!(p.app.status.is_empty(), "a cancelled password is no error");
        assert!(lock(&p.app.font_lib.login).error.is_none());
        // on the Fonts page too, and "Set again" asks once more
        p.app.app_sub = crate::AppSub::Font;
        assert!(p.frame(vec![]).iter().any(|(t, _)| t == note));
        p.click("Set again", 0);
        p.wait_for_login();
        assert_eq!(
            std::fs::read_to_string(dir.join("pkexec.log")).unwrap(),
            format!("{HELPER} set atkinson-hyperlegible-next -\n").repeat(2)
        );
        p.wait_for_gtk();
        assert_eq!(std::fs::read_to_string(dir.join("theme.log")).unwrap(), "fonts\nfonts --check\n", "GTK's too, without the password");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
