//! Colors, after EdenExplorer's dark look: a near-black blue-grey, a purple accent for the active
//! tab and selection, and green / amber / red drive-usage bars. The light palette is a plain
//! counterpart, not a design of its own.

use eframe::egui::{
    self,
    theme::{DefaultStyle, StyleProvider},
    widget_style::{ButtonStyle, CheckboxStyle, StyleArgs, TextEditStyle, WidgetState},
    Color32, CornerRadius, Margin,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use yggdrasil_conf::scheme::{Scheme, SCHEMES};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub strip: Color32,
    pub field: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub tab_active: Color32,
    pub hover: Color32,
    pub select: Color32,
    pub row_alt: Color32,
    pub folder: Color32,
    pub file: Color32,
    pub drive: Color32,
    pub green: Color32,
    pub amber: Color32,
    /// Words and marks in red.
    pub red: Color32,
    /// The ground of a button that deletes. In the usual dark colours no one red is both light enough to be read there and dark enough
    /// for white words on it, so this is another one (YGG-284).
    pub red_fill: Color32,
    /// What is picked on a map or a chart, set apart from the accent (the time zone picker's chosen zone): orange unless the
    /// operating system's branding names one (`highlight = #rrggbb`).
    pub highlight: Color32,
    /// Settings > Accessibility > High contrast: black and white, strong lines, the accent pushed until it reads.
    pub high_contrast: bool,
}

/// High contrast as last read from Settings > Accessibility (`apply_accessibility`); every palette made after follows it.
static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);

/// Whether this program's palettes are the high-contrast ones.
pub fn high_contrast() -> bool {
    HIGH_CONTRAST.load(Ordering::Relaxed)
}

/// Turns this program's high-contrast palettes on or off; true when that changed.
pub fn set_high_contrast(on: bool) -> bool {
    HIGH_CONTRAST.swap(on, Ordering::Relaxed) != on
}

/// The colour scheme (its place in `SCHEMES`) as last read from Settings > Appearance (`apply_accessibility`); every palette made
/// after follows it, but the high-contrast ones.
static SCHEME: AtomicUsize = AtomicUsize::new(0);

pub fn scheme() -> &'static Scheme {
    &SCHEMES[SCHEME.load(Ordering::Relaxed)]
}

/// Gives this program's palettes the colours of the scheme with this name; true when that changed.
pub fn set_scheme(id: &str) -> bool {
    let n = SCHEMES.iter().position(|s| s.id == id).unwrap_or(0);
    SCHEME.swap(n, Ordering::Relaxed) != n
}

/// Reduced motion as last read from Settings > Accessibility (`apply_accessibility`): what moves on its own (the scrolling
/// title, `marquee`) stays still.
static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

/// Whether this program keeps still what would move on its own.
pub fn reduce_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Relaxed)
}

/// The clock as last read from Settings > Date & time (`apply_accessibility`): 24 hours, or 12 with AM and PM.
static CLOCK_24H: AtomicBool = AtomicBool::new(true);

/// The pattern (strftime) of a time of day on the clock that the person has chosen: "19:10" or "7:10 PM".
pub fn clock() -> &'static str {
    clock_of(CLOCK_24H.load(Ordering::Relaxed))
}

fn clock_of(h24: bool) -> &'static str {
    if h24 {
        "%H:%M"
    } else {
        "%-I:%M %p"
    }
}

/// The pattern of a day and the time on it: "Jan 1, 2027, 19:10".
pub fn day_and_time() -> String {
    format!("{}, {}", yggdrasil_conf::dates::day_year(), clock())
}

/// The default palette (Minos's own purple).
pub fn palette(dark: bool) -> Palette {
    palette_for(dark, None)
}

impl Palette {
    /// Text and marks that sit on the accent color.
    pub fn on_accent(&self) -> Color32 {
        self.on(self.accent)
    }

    /// `share` of the accent over the page: a tile with a letter or a number on it, in the ink that `on` gives.
    pub fn tint(&self, share: f32) -> Color32 {
        self.bg.blend(self.accent.gamma_multiply(share))
    }

    /// A line or a bar that says something (a step not reached yet): the colour of the lines, as much stronger as it takes to be seen.
    pub fn mark(&self) -> Color32 {
        // (a see-through colour is kept multiplied by how solid it is, and would be measured too dark)
        let solid = |c: Color32| {
            let [r, g, b, _] = c.to_srgba_unmultiplied();
            Color32::from_rgb(r, g, b)
        };
        toward_contrast(self.border, &[solid(self.bg), solid(self.field)], yggdrasil_conf::contrast::LINES)
    }

    /// The track of a switch that is off, on which its white knob is seen: in the light style darker than a hovered row.
    pub fn switch_off(&self) -> Color32 {
        toward_contrast(self.hover, &[Color32::WHITE], yggdrasil_conf::contrast::LINES)
    }

    /// Text and marks that sit on `fill` (the accent, `red_fill`): white or near-black, whichever stands out
    /// more; with high contrast, black or white.
    pub fn on(&self, fill: Color32) -> Color32 {
        if self.high_contrast {
            return if contrast(Color32::BLACK, fill) >= contrast(Color32::WHITE, fill) { Color32::BLACK } else { Color32::WHITE };
        }
        let [r, g, b] = yggdrasil_conf::contrast::text_on([fill.r(), fill.g(), fill.b()]);
        Color32::from_rgb(r, g, b)
    }

    /// Amber text on a selected row (`select`): amber where it reads there, else the text colour. The selection is mixed from
    /// the chosen accent, so no one amber reads on every one of them (YGG-503).
    pub fn amber_on_select(&self) -> Color32 {
        if contrast(self.amber, self.select) >= yggdrasil_conf::contrast::STATUS {
            self.amber
        } else {
            self.text
        }
    }
}

/// The palette with a different accent color: the accent itself, plus the active-tab and selection
/// colors mixed from it so they stay readable on the background. In the colours of the scheme in use (`scheme`), or with high
/// contrast when Settings says so (`high_contrast`).
pub fn palette_for(dark: bool, accent: Option<[u8; 3]>) -> Palette {
    if high_contrast() {
        return palette_with(dark, accent.or(scheme().colours(dark).accent), true);
    }
    palette_of(scheme(), dark, accent)
}

/// [`palette_for`] in the usual colours, with high contrast given: text at least 7:1 on every background it sits on, the dim text
/// too, lines and the status colours at least 3:1 and 4.5:1 (WCAG's AAA text, non-text and AA levels; the test checks every pair).
pub fn palette_with(dark: bool, accent: Option<[u8; 3]>, high: bool) -> Palette {
    if high {
        let mut p = high_contrast_palette(dark);
        let a = accent.map(|[r, g, b]| Color32::from_rgb(r, g, b)).unwrap_or(p.accent);
        let backs = [p.bg, p.sidebar, p.field, p.row_alt];
        p.accent = toward_contrast(a, &backs, 7.0);
        p.highlight = toward_contrast(p.highlight, &backs, 4.5);
        p.tab_active = tint(p.bg, a, p.text, if dark { 0.55 } else { 0.40 });
        p.select = tint(p.bg, a, p.text, if dark { 0.35 } else { 0.30 });
        return p;
    }
    palette_of(&SCHEMES[0], dark, accent)
}

/// [`palette_for`] in the colours of the scheme OF. Without an accent it has the scheme's own.
pub fn palette_of(of: &Scheme, dark: bool, accent: Option<[u8; 3]>) -> Palette {
    let mut p = base_palette(of, dark);
    if let Some([r, g, b]) = accent.or(of.colours(dark).accent) {
        let a = Color32::from_rgb(r, g, b);
        // the accent is also text and lines: one too dark to read on the dark style (Rosewood #65000b) is lifted, same hue;
        // the tab and selection colours keep the real one
        p.accent = if dark { readable_on_dark(a) } else { a };
        // in a scheme as much of it as leaves the text on it readable, dim text on a chosen row too; the usual colours are older than that
        let mixed = |most: f32, ink: Color32| {
            let share = |i: i32| mix(p.bg, a, most * i as f32 / 10.0);
            let reads = |c: &Color32| of.is_usual() || contrast(ink, *c) >= yggdrasil_conf::contrast::STATUS;
            (0..=10).rev().map(share).find(reads).unwrap_or(p.bg)
        };
        (p.tab_active, p.select) = (mixed(if dark { 0.55 } else { 0.40 }, p.text), mixed(if dark { 0.28 } else { 0.30 }, p.dim));
    }
    p
}

/// A colour whose brightest channel is under 150 is scaled up until it is 176 (hue kept), so it reads on the dark style; one that
/// stands out there already (Evergreen) stays as it is.
pub fn readable_on_dark(c: Color32) -> Color32 {
    let m = c.r().max(c.g()).max(c.b());
    if m >= 150 || m == 0 || contrast(c, base_palette(&SCHEMES[0], true).field) >= yggdrasil_conf::contrast::LINES {
        return c;
    }
    let k = 176.0 / m as f32;
    let f = |x: u8| (x as f32 * k).round().min(255.0) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// The WCAG contrast ratio of two opaque colours (1 to 21): yggdrasil-conf's, which the panel and the lock screen measure
/// their high contrast with too.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    yggdrasil_conf::contrast::ratio([a.r(), a.g(), a.b()], [b.r(), b.g(), b.b()])
}

/// `c` moved toward white (on dark backgrounds) or black (on light ones) until it has `min` contrast with each of `backs`; hue
/// kept as far as it can be.
fn toward_contrast(c: Color32, backs: &[Color32], min: f32) -> Color32 {
    let bg = backs[0];
    let to = if contrast(bg, Color32::BLACK) < contrast(bg, Color32::WHITE) { Color32::WHITE } else { Color32::BLACK };
    (0..=20).map(|i| mix(c, to, i as f32 / 20.0)).find(|x| backs.iter().all(|b| contrast(*x, *b) >= min)).unwrap_or(to)
}

/// The accent mixed into `bg`, as strongly as `strongest` but no more than keeps `text` at 7:1 on it.
fn tint(bg: Color32, accent: Color32, text: Color32, strongest: f32) -> Color32 {
    (0..=10).map(|i| mix(bg, accent, strongest * (10 - i) as f32 / 10.0)).find(|x| contrast(text, *x) >= 7.0).unwrap_or(bg)
}

/// Black and white with strong lines; the accent, selection and highlight are set from the chosen accent in `palette_with`.
fn high_contrast_palette(dark: bool) -> Palette {
    let mut p = base_palette(&SCHEMES[0], dark);
    p.high_contrast = true;
    if dark {
        p.bg = Color32::BLACK;
        p.sidebar = Color32::BLACK;
        p.strip = Color32::BLACK;
        p.field = Color32::from_rgb(10, 10, 12);
        p.border = Color32::from_rgb(200, 200, 210);
        p.text = Color32::WHITE;
        p.dim = Color32::from_rgb(214, 214, 222);
        p.hover = Color32::from_rgb(44, 44, 52);
        p.row_alt = Color32::from_rgb(16, 16, 20);
        p.folder = Color32::from_rgb(255, 210, 80);
        p.file = Color32::from_rgb(230, 230, 236);
        p.drive = Color32::from_rgb(220, 220, 228);
        p.green = Color32::from_rgb(90, 230, 130);
        p.amber = Color32::from_rgb(255, 196, 70);
        p.red = Color32::from_rgb(255, 112, 122);
    } else {
        p.bg = Color32::WHITE;
        p.sidebar = Color32::WHITE;
        p.strip = Color32::from_rgb(240, 240, 244);
        p.field = Color32::WHITE;
        p.border = Color32::from_rgb(64, 64, 74);
        p.text = Color32::BLACK;
        p.dim = Color32::from_rgb(56, 56, 66);
        p.hover = Color32::from_rgb(222, 222, 230);
        p.row_alt = Color32::from_rgb(244, 244, 248);
        p.folder = Color32::from_rgb(150, 100, 0);
        p.file = Color32::from_rgb(60, 64, 76);
        p.drive = Color32::from_rgb(60, 64, 76);
        p.green = Color32::from_rgb(0, 110, 40);
        p.amber = Color32::from_rgb(140, 84, 0);
        p.red = Color32::from_rgb(176, 0, 20);
    }
    p.red_fill = p.red;
    p
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// The accent the user chose (Settings > Appearance, `~/.config/yggdrasil/appearance.conf`); None when they chose none: a palette then
/// has their colour scheme's own for the style it is made for, which an app can have of its own.
pub fn system_accent() -> Option<[u8; 3]> {
    yggdrasil_conf::appearance::load().accent
}

/// Whether the desktop is set to the dark style (`~/.config/yggdrasil/appearance.conf`; dark when nothing is set).
pub fn system_dark() -> bool {
    yggdrasil_conf::appearance::load().dark
}

/// The colours of the scheme OF. Its accent, and the active tab's and the selection's colours, are what no accent gives: `palette_of`
/// mixes them anew for each accent.
fn base_palette(of: &Scheme, dark: bool) -> Palette {
    let c = of.colours(dark);
    let n = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
    let (accent, tab_active, select) = if dark {
        (yggdrasil_conf::integrations::default_accent(), [72, 44, 128], [52, 40, 92])
    } else {
        ([110, 70, 200], [196, 176, 238], [214, 200, 244])
    };
    Palette {
        bg: n(c.page),
        sidebar: n(c.side),
        strip: n(c.strip),
        field: n(c.field),
        border: n(c.border),
        text: n(c.text),
        dim: n(c.dim),
        accent: n(accent),
        tab_active: n(tab_active),
        hover: n(c.hover),
        select: n(select),
        row_alt: n(c.row_alt),
        folder: n(c.folder),
        file: n(c.file),
        drive: n(c.drive),
        green: n(c.green),
        amber: n(c.amber),
        red: n(c.red),
        red_fill: n(if dark && of.is_usual() { [180, 58, 69] } else { c.red }),
        highlight: c.highlight.map_or_else(|| highlight(dark), n),
        high_contrast: false,
    }
}

/// The highlight colour: the branding's, else orange (a little deeper on the light style, so it holds on white).
fn highlight(dark: bool) -> Color32 {
    match yggdrasil_conf::integrations::default_highlight() {
        Some([r, g, b]) => Color32::from_rgb(r, g, b),
        None if dark => Color32::from_rgb(255, 140, 50),
        None => Color32::from_rgb(234, 108, 16),
    }
}

/// Usage bar color: green below 75%, amber below 95%, red above (Eden's 68% green, 92% amber, 100% red).
pub fn usage_color(p: &Palette, fraction: f32) -> Color32 {
    if fraction < 0.75 {
        p.green
    } else if fraction < 0.95 {
        p.amber
    } else {
        p.red
    }
}

impl Palette {
    /// The backgrounds at `pct` percent opaque (100 leaves them as they are); text, lines and accents stay solid.
    pub fn translucent(mut self, pct: u32) -> Palette {
        if pct >= 100 {
            return self;
        }
        let f = |c: Color32| {
            let [r, g, b, a] = c.to_srgba_unmultiplied();
            Color32::from_rgba_unmultiplied(r, g, b, (a as u32 * pct / 100) as u8)
        };
        self.bg = f(self.bg);
        self.sidebar = f(self.sidebar);
        self.strip = f(self.strip);
        self.field = f(self.field);
        self.row_alt = f(self.row_alt);
        self
    }
}

/// For what is in a pop-up: a text field, a tick box, a drop-down and a button have the pop-up's own colour, and could not be seen
/// there. They get the page's, and a line around them.
pub fn edges(ui: &mut egui::Ui) {
    let v = ui.visuals_mut();
    let (page, line) = (v.panel_fill, v.widgets.noninteractive.bg_stroke);
    v.extreme_bg_color = page;
    let w = &mut v.widgets.inactive;
    (w.bg_fill, w.weak_bg_fill) = (page, page);
    // (a high-contrast style has one everywhere)
    if w.bg_stroke.is_empty() {
        w.bg_stroke = line;
    }
}

/// The room beside a button's words, so that its frame does not touch them (menus and buttons without a frame have their own), and
/// egui 0.36's above and below them.
const BUTTON_PADDING: egui::Vec2 = egui::vec2(10.0, 1.0);

/// The room beside the words of a menu's entry, in the mark under the pointer.
const MENU_SIDE: i8 = 8;

/// A menu's entries as egui draws them, but with `MENU_SIDE` beside their words: egui leaves 2 points, and nothing beside a tick box
/// (`TickBox`).
struct MenuEntry;

impl MenuEntry {
    /// Gives an entry that has `has` beside its words the rest.
    fn room(args: &StyleArgs<'_>, margin: &mut Margin, has: i8) {
        // (what `menu_style` of egui sets in every menu, and nobody else)
        if args.style.spacing.button_padding == egui::vec2(2.0, 0.0) {
            (margin.left, margin.right) = (margin.left + MENU_SIDE - has, margin.right + MENU_SIDE - has);
        }
    }
}

impl StyleProvider<ButtonStyle> for MenuEntry {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let mut style: ButtonStyle = DefaultStyle.style(args);
        Self::room(args, &mut style.atom_layout.frame.inner_margin, 2);
        style
    }
}

/// A tick box: its entry in a menu as the others, and always a line around the box. Egui takes the lines away in a menu and the dark
/// style has none, and a box without a tick is as dark as the menu or the card it is on.
struct TickBox {
    line: Color32,
    /// What is in the box with high contrast: the light look's own (a slider's rail) is as dark as the tick.
    inside: Option<Color32>,
}

impl StyleProvider<CheckboxStyle> for TickBox {
    fn style(&mut self, args: &StyleArgs<'_>) -> CheckboxStyle {
        let mut style: CheckboxStyle = DefaultStyle.style(args);
        MenuEntry::room(args, &mut style.atom_layout.frame.inner_margin, 0);
        let frame = &mut style.checkbox_frame;
        if frame.stroke.is_empty() {
            frame.stroke = egui::Stroke::new(1.0, self.line);
        }
        if let (Some(inside), WidgetState::Inactive) = (self.inside, args.state) {
            frame.fill = inside;
        }
        style
    }
}

/// What else is in a menu (a heading, a slider, a choice): it begins where the words of the entries do.
pub fn in_menu<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let inside = |ui: &mut egui::Ui| {
        // (a slider's rail: the dark style's own is as dark as the menu)
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_fill = w.noninteractive.bg_stroke.color;
        add(ui)
    };
    egui::Frame::new().inner_margin(Margin::symmetric(MENU_SIDE, 0)).show(ui, inside).inner
}

/// One of several choices, as `egui::Ui::radio`, whose ring is always seen: the dark style's own is as dark as the page, in a menu egui takes
/// it away under the pointer too, and with high contrast the light style's is as dark as the dot in it.
pub fn radio<'a>(ui: &mut egui::Ui, pal: &Palette, on: bool, words: impl egui::IntoAtoms<'a>) -> egui::Response {
    let own = ui.visuals().widgets.clone();
    let w = &mut ui.visuals_mut().widgets;
    let line = egui::Stroke::new(1.0, pal.mark());
    (w.inactive.bg_fill, w.inactive.bg_stroke) = (pal.field, line);
    for w in [&mut w.hovered, &mut w.active] {
        if w.bg_stroke.is_empty() {
            w.bg_stroke = line;
        }
    }
    let choice = ui.radio(on, words);
    ui.visuals_mut().widgets = own;
    choice
}

/// A text box as egui draws it, but with the accent around it while it is in use: egui takes that line from the same setting as the
/// letters of selected text (YGG-830).
struct TextBox {
    text: Color32,
    accent: Color32,
}

impl StyleProvider<TextEditStyle> for TextBox {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut style: TextEditStyle = DefaultStyle.style(args);
        let line = &mut style.atom_layout.frame.stroke;
        // (not where a page has its own colours for what is selected)
        if args.state == WidgetState::Active && *line == args.style.visuals.selection.stroke && line.color == self.text {
            line.color = self.accent;
        }
        // (egui gives a field a button's room at its sides; many are just wide enough for what goes in with less)
        if args.style.spacing.button_padding == BUTTON_PADDING {
            let margin = &mut style.atom_layout.frame.inner_margin;
            (margin.left, margin.right) = (margin.left - 6, margin.right - 6);
        }
        style
    }
}

pub fn apply(ctx: &egui::Context, dark: bool, accent: Option<[u8; 3]>) {
    apply_opacity(ctx, dark, accent, 100)
}

/// `apply`, with the window's backgrounds `pct` percent opaque (for a see-through window). It also names the window for screen
/// readers (`name_window`), as `apply_accessibility` does: an app that applies its look each frame (Settings) has it named so.
pub fn apply_opacity(ctx: &egui::Context, dark: bool, accent: Option<[u8; 3]>, pct: u32) {
    name_window(ctx);
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(LOOK_ID), (dark, accent, pct)));
    set_look(ctx, dark, palette_for(dark, accent), pct);
}

fn set_look(ctx: &egui::Context, dark: bool, p: Palette, pct: u32) {
    let p = p.translucent(pct);
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.replace_widget_theme::<TextEditStyle>(TextBox { text: p.text, accent: p.accent });
    ctx.replace_widget_theme::<ButtonStyle>(MenuEntry);
    ctx.replace_widget_theme::<CheckboxStyle>(TickBox { line: p.mark(), inside: p.high_contrast.then_some(p.field) });
    ctx.all_styles_mut(|style| {
        let v = &mut style.visuals;
        // egui's own marks and lines first: this is done again when the look is changed, and the other look's would stay
        let own = if dark { egui::Visuals::dark() } else { egui::Visuals::light() }.widgets;
        for (w, own) in [
            (&mut v.widgets.inactive, own.inactive),
            (&mut v.widgets.hovered, own.hovered),
            (&mut v.widgets.active, own.active),
            (&mut v.widgets.open, own.open),
        ] {
            (w.bg_stroke, w.fg_stroke) = (own.bg_stroke, own.fg_stroke);
        }
        v.panel_fill = p.bg;
        v.window_fill = p.field;
        v.extreme_bg_color = p.field;
        v.faint_bg_color = p.row_alt;
        v.window_stroke = egui::Stroke::new(1.0, p.border);
        v.selection.bg_fill = p.select;
        // (the letters of selected text. The accent is no colour for them: the selection is mixed from it)
        v.selection.stroke = egui::Stroke::new(1.0, p.text);
        v.override_text_color = Some(p.text);
        let r = CornerRadius::same(7);
        for w in
            [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open]
        {
            w.corner_radius = r;
        }
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, p.border);
        v.widgets.inactive.weak_bg_fill = p.field;
        v.widgets.inactive.bg_fill = p.field;
        v.widgets.hovered.weak_bg_fill = p.hover;
        v.widgets.hovered.bg_fill = p.hover;
        v.widgets.active.weak_bg_fill = p.select;
        v.widgets.active.bg_fill = p.select;
        if dark {
            // egui 0.36's marks on the dark style (a drop-down's arrow, a scroll bar, a check mark): 0.37 made them brighter
            v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, Color32::from_gray(180));
            v.widgets.hovered.fg_stroke = egui::Stroke::new(1.5, Color32::from_gray(240));
        } else {
            // white on a page that is nearly white: a line shows where a button, a drop-down and a text box are. (`bg_fill` is a
            // slider's rail and a tick box; a line does not make a button larger)
            v.widgets.inactive.bg_fill = p.border;
            v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, p.border);
            v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, p.mark());
            v.widgets.active.bg_stroke = egui::Stroke::new(1.0, p.accent);
            v.widgets.open.bg_stroke = egui::Stroke::new(1.0, p.border);
        }
        if p.high_contrast {
            // every button and field outlined, not told apart by a faint fill alone
            let line = egui::Stroke::new(1.0, p.border);
            v.widgets.inactive.bg_stroke = line;
            v.widgets.hovered.bg_stroke = egui::Stroke::new(1.5, p.text);
            v.widgets.active.bg_stroke = egui::Stroke::new(1.5, p.accent);
        }
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(10);
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        // (egui 0.36's height, which every page is laid out for: egui 0.37 made it larger)
        style.spacing.button_padding = BUTTON_PADDING;
        style.spacing.interact_size = egui::vec2(40.0, 18.0);
        // Anything clickable (buttons, links like "Show details", rows) shows the pointing hand; text is not selectable, so it never
        // shows the typing cursor. Text boxes still show it, where typing happens.
        style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
        style.interaction.selectable_labels = false;
    });
}

/// Text size, reduced motion and high contrast from Settings > Accessibility (panel.conf), and from Settings > Appearance the
/// colour scheme (`set_scheme`), the window buttons' look and side (`chrome::follow`) and the system font
/// (`fonts::refresh`): read at the first frame, then again only when a file in the settings folder is written (an
/// inotify watch on a thread of its own wakes the window then). Nothing wakes an idle app for it: a once-a-second look kept
/// every app waking (YGG-17). Call it at the top of every frame of every app; it also names the window for screen readers
/// (`name_window`: egui builds the tree anew each frame), which an app that applies its look only when it changes (Minos)
/// needs.
pub fn apply_accessibility(ctx: &egui::Context) {
    name_window(ctx);
    cursor_rest(ctx);
    if !settings_changed(ctx, "accessibility") {
        return;
    }
    apply_settings(ctx, &yggdrasil_conf::PanelConf::load(), yggdrasil_conf::appearance::load().scheme);
}

/// Screen readers name the window after its title: egui leaves the root of its accessibility tree (the window) without a
/// name. Nothing is done while no screen reader listens (egui builds no tree then).
fn name_window(ctx: &egui::Context) {
    let root = egui::accesskit_root_id();
    if !ctx.has_accesskit_node(root) {
        return;
    }
    if let Some(title) = ctx.input(|i| i.viewport().title.clone()) {
        ctx.accesskit_node_builder(root, |node| node.set_label(title));
    }
}

/// The arguments of the last `apply_opacity`, kept in the context so a change of contrast or of the scheme can apply the look again.
const LOOK_ID: &str = "yggdrasil-look";

/// The text size (Settings > Accessibility) as the zoom of a window: 1 at 100 %.
pub fn text_zoom(c: &yggdrasil_conf::PanelConf) -> f32 {
    f32::from(c.text_scale.clamp(yggdrasil_conf::TEXT_SCALE_MIN, yggdrasil_conf::TEXT_SCALE_MAX)) / 100.0
}

/// Text size, reduced motion and high contrast from `c`, the window buttons for its layout, the colours of `scheme`, and the system
/// font.
fn apply_settings(ctx: &egui::Context, c: &yggdrasil_conf::PanelConf, scheme: &str) {
    if crate::chrome::follow(c) {
        ctx.request_repaint();
    }
    // (both are set before the look is made again)
    let changed = [set_high_contrast(c.high_contrast), set_scheme(scheme)];
    if changed.contains(&true) {
        if let Some((dark, accent, pct)) = ctx.data(|d| d.get_temp::<(bool, Option<[u8; 3]>, u32)>(egui::Id::unique(LOOK_ID))) {
            apply_opacity(ctx, dark, accent, pct);
        }
        ctx.request_repaint();
    }
    let zoom = text_zoom(c);
    if (ctx.zoom_factor() - zoom).abs() > 0.001 {
        ctx.set_zoom_factor(zoom);
    }
    if REDUCE_MOTION.swap(c.still(), Ordering::Relaxed) != c.still() {
        ctx.request_repaint();
    }
    if CLOCK_24H.swap(c.clock_24h, Ordering::Relaxed) != c.clock_24h {
        ctx.request_repaint();
    }
    let anim = if c.still() { 0.0 } else { 1.0 / 12.0 };
    ctx.all_styles_mut(|s| s.animation_time = anim);
    crate::fonts::refresh(ctx);
}

/// How long a text cursor blinks after the last key, click or pointer move; then it stays lit and the window sleeps (GTK's
/// `gtk-cursor-blink-timeout`). A blinking cursor wakes the window twice a second for as long as it has the focus.
const CURSOR_BLINK_FOR: f64 = 10.0;

/// Stops the text cursor blinking once nothing has happened for `CURSOR_BLINK_FOR`, and starts it again at the next input.
fn cursor_rest(ctx: &egui::Context) {
    let last_id = egui::Id::unique("yggdrasil-last-input");
    let (now, active) = ctx.input(|i| (i.time, !i.events.is_empty() || i.pointer.is_moving() || i.pointer.any_down()));
    let last: f64 = if active {
        ctx.data_mut(|d| d.insert_temp(last_id, now));
        now
    } else {
        ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(last_id, || now))
    };
    let blink = now - last < CURSOR_BLINK_FOR;
    let on_id = egui::Id::unique("yggdrasil-cursor-blinks");
    if ctx.data(|d| d.get_temp::<bool>(on_id)) != Some(blink) {
        ctx.data_mut(|d| d.insert_temp(on_id, blink));
        ctx.all_styles_mut(|s| s.visuals.text_cursor.blink = blink);
    }
}

/// The settings folder's watch: a count that goes up when a file there is written, made, removed or renamed; the windows
/// to wake then.
struct Watch {
    changes: std::sync::atomic::AtomicU64,
    windows: std::sync::Mutex<Vec<egui::Context>>,
}

impl Watch {
    /// (for as long as the program runs, as the thread that watches)
    fn new() -> &'static Watch {
        Box::leak(Box::new(Watch { changes: 0.into(), windows: std::sync::Mutex::new(vec![]) }))
    }
}

static WATCH: std::sync::OnceLock<Option<&'static Watch>> = std::sync::OnceLock::new();

/// True at the first call for `who` in a window, and again after a file in the settings folder (`~/.config/yggdrasil`:
/// panel.conf, appearance.conf, fonts) changed since its last call. The window is woken when one changes, so an app reads
/// its settings again then, and never on a timer. Each `who` keeps its own count, so several readers in one app all see a
/// change.
pub fn settings_changed(ctx: &egui::Context, who: &str) -> bool {
    changed_on(*WATCH.get_or_init(|| start_watch(&watched())), ctx, who)
}

fn changed_on(watch: Option<&'static Watch>, ctx: &egui::Context, who: &str) -> bool {
    let Some(w) = watch else {
        // no inotify (an odd system): read every frame the app draws anyway, never waking it for this
        return true;
    };
    {
        let mut windows = w.windows.lock().unwrap_or_else(|e| e.into_inner());
        if !windows.iter().any(|c| c == ctx) {
            windows.push(ctx.clone());
        }
    }
    let now = w.changes.load(std::sync::atomic::Ordering::Acquire);
    let id = egui::Id::unique(("yggdrasil-settings-seen", who));
    let seen: Option<u64> = ctx.data(|d| d.get_temp(id));
    if seen == Some(now) {
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(id, now));
    true
}

/// The folders watched: Yggdrasil's settings, the system font's file for this user and for all, and the list of the installed
/// fonts (`yggdrasil_conf::fonts`).
fn watched() -> Vec<std::path::PathBuf> {
    let mut dirs = vec![yggdrasil_conf::dirs::config()];
    for f in [yggdrasil_conf::fonts::user_path(), std::path::PathBuf::from(yggdrasil_conf::fonts::SYSTEM_PATH)] {
        dirs.extend(f.parent().map(std::path::Path::to_path_buf));
    }
    dirs.push(yggdrasil_conf::fonts::INSTALLED.into());
    dirs
}

/// The settings there are on Windows are the built-in ones: they are read once.
#[cfg(not(unix))]
fn start_watch(_: &[std::path::PathBuf]) -> Option<&'static Watch> {
    Some(Watch::new())
}

/// How long the last folder (the list of the installed fonts, made again file by file) is quiet before the windows are woken.
#[cfg(unix)]
const SETTLED: std::time::Duration = std::time::Duration::from_millis(300);

/// Whether one of the events that were read (`struct inotify_event`s, one behind the other) is from the watch `wd`.
#[cfg(unix)]
fn from_watch(mut events: &[u8], wd: i32) -> bool {
    const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
    while let Some(head) = events.get(..HEAD) {
        let number = |at: usize| i32::from_ne_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        if number(0) == wd {
            return true;
        }
        // (its last field: how long the name is that follows)
        events = events.get(HEAD + number(12).max(0) as usize..).unwrap_or_default();
    }
    false
}

/// Watches `dirs` (the user's two are made when missing, as writing a setting would; the system's are not touched). The last one
/// is waited for until it is `SETTLED`.
#[cfg(unix)]
fn start_watch(dirs: &[std::path::PathBuf]) -> Option<&'static Watch> {
    // SAFETY: inotify on a descriptor of our own, read into a buffer of our own
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let mask = libc::IN_CLOSE_WRITE | libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM;
    let mut any = false;
    let mut last = -1;
    for (i, dir) in dirs.iter().enumerate() {
        if i < 2 {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(path) = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(dir.as_os_str())) else { continue };
        last = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) };
        any |= last >= 0;
    }
    if !any {
        unsafe { libc::close(fd) };
        return None;
    }
    let w = Watch::new();
    std::thread::Builder::new()
        .name("settings-watch".into())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            let mut wait = false;
            loop {
                if wait {
                    let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                    match unsafe { libc::poll(&mut p, 1, SETTLED.as_millis() as i32) } {
                        0 => {
                            wait = false;
                            wake(w);
                            continue;
                        }
                        // (interrupted)
                        n if n < 0 => continue,
                        _ => {}
                    }
                }
                let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                if n <= 0 {
                    return;
                }
                wait |= last >= 0 && from_watch(&buf[..n as usize], last);
                if !wait {
                    wake(w);
                }
            }
        })
        .ok()?;
    Some(w)
}

#[cfg(unix)]
fn wake(w: &Watch) {
    w.changes.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    for c in w.windows.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        c.request_repaint();
    }
}

#[cfg(test)]
mod tests {

    /// Every pair the apps draw in the high-contrast palettes, with the default accent and accents that are hard to read on one
    /// style or the other (a deep red, white, yellow, a mid grey).
    /// A text field had the colour of the pop-up it was on, and no line.
    #[test]
    fn a_field_is_seen_on_a_pop_up() {
        for dark in [true, false] {
            let ctx = egui::Context::default();
            apply(&ctx, dark, None);
            let mut out = ctx.run_ui(Default::default(), |ui| {
                edges(ui);
                let v = ui.visuals();
                assert_ne!(v.extreme_bg_color, v.window_fill);
                assert_ne!(v.widgets.inactive.weak_bg_fill, v.window_fill);
                let line = v.widgets.inactive.bg_stroke;
                assert!(line.width >= 1.0 && line.color != v.window_fill && line.color != v.extreme_bg_color);
            });
            out.textures_delta.clear();
        }
    }

    /// A button's frame touched its words in every window that did not pad its buttons itself. One without a frame is as wide as its
    /// words, and what is chosen does not move the one beside it.
    #[test]
    fn a_framed_button_has_room_beside_its_words() {
        let ctx = egui::Context::default();
        apply(&ctx, true, None);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.horizontal(|ui| {
                let words = ui.label("Refresh").rect.width();
                assert_eq!(ui.button("Refresh").rect.width(), words + 20.0);
                assert_eq!(ui.add(egui::Button::new("Refresh").frame(false)).rect.width(), words);
                assert_eq!([true, false].map(|on| ui.selectable_label(on, "Refresh").rect.width()), [words + 20.0; 2]);
                let field = egui::TextEdit::singleline(&mut String::new()).show(ui);
                assert_eq!(field.text_clip_rect.left() - field.response.rect.left(), 4.0, "a field is no button");
            });
        });
        out.textures_delta.clear();
    }

    /// The words in a menu touched the mark under the pointer. They all begin at one place, those of an entry that opens a further menu, a
    /// heading and a tick box as well, and the pointer on one moves nothing.
    #[test]
    fn the_entries_of_a_menu_begin_at_one_place_with_room_beside_them() {
        let ctx = egui::Context::default();
        apply(&ctx, true, None);
        let mut seen = vec![];
        let mut over = None;
        for _ in 0..4 {
            let events = over.take().map(egui::Event::PointerMoved).into_iter().collect();
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                let button = ui.button("Menu");
                egui::Popup::menu(&button).open(true).show(|ui| {
                    super::in_menu(ui, |ui| ui.label("Heading"));
                    let rects = [
                        ui.button("Plain").rect,
                        ui.menu_button("Opens", |ui| ui.button("Further")).response.rect,
                        ui.selectable_label(true, "Chosen").rect,
                        ui.checkbox(&mut true, "Tick").rect,
                    ];
                    over = Some(rects[seen.len() % 2].center());
                    seen.push(rects);
                });
            });
            let (left, icon) = (seen[0][0].left() + 8.0, ctx.global_style().spacing.icon_width + ctx.global_style().spacing.icon_spacing);
            let begins = |words: &str| {
                out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == words => Some(t.pos.x),
                    _ => None,
                })
            };
            for (words, from) in [("Heading", left), ("Plain", left), ("Opens", left), ("Chosen", left), ("Tick", left + icon)] {
                // (the first frame only measures the menu)
                assert!(begins(words).is_none_or(|x| (x - from).abs() < 0.6), "{words}: {:?}, not {from}", begins(words));
            }
            assert!(seen.len() < 2 || begins("Plain").is_some(), "the menu is open");
            out.textures_delta.clear();
        }
        assert!(seen[1..].windows(2).all(|s| s[0] == s[1]), "{seen:?}");
    }

    /// A box without a tick could not be seen in a menu, in a window or on a card, and with high contrast in the light style not whether
    /// it has one.
    #[test]
    fn an_empty_tick_box_is_seen_in_a_menu_and_outside_of_it() {
        use super::*;
        for (dark, high) in [(true, false), (false, false), (true, true), (false, true)] {
            let p = palette_with(dark, None, high);
            let ctx = egui::Context::default();
            set_look(&ctx, dark, p, 100);
            let mut out = egui::FullOutput::default();
            let mut ticked = egui::Pos2::ZERO;
            // (the first frame only measures the menu, and it fades in; in the last ones the pointer is on the last box)
            for second in 0..6 {
                out.textures_delta.clear();
                let events = if second > 2 { vec![egui::Event::PointerMoved(ticked)] } else { vec![] };
                out = ctx.run_ui(egui::RawInput { time: Some(second.into()), events, ..Default::default() }, |ui| {
                    let button = ui.button("Menu");
                    ui.checkbox(&mut false, "On the page");
                    egui::Popup::menu(&button).open(true).show(|ui| {
                        ui.checkbox(&mut false, "Empty");
                        ticked = ui.checkbox(&mut true, "Ticked").rect.center();
                    });
                });
            }
            out.textures_delta.clear();
            let side = ctx.global_style().spacing.icon_width;
            let boxes: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if (r.rect.size() - egui::Vec2::splat(side)).length() < 0.1 => Some((r.fill, r.stroke)),
                    _ => None,
                })
                .collect();
            let what = format!("dark {dark}, high contrast {high}");
            assert_eq!(boxes.len(), 3, "{what}");
            let widgets = &ctx.global_style().visuals.widgets;
            assert_eq!(boxes[2].0, widgets.hovered.bg_fill, "{what}: the pointer is on it");
            for ((fill, line), tick) in boxes[1..].iter().zip([widgets.inactive, widgets.hovered]) {
                let seen = contrast(line.color, p.field) >= yggdrasil_conf::contrast::LINES;
                assert!(line.width >= 1.0 && seen, "{what}: {line:?} in a menu");
                let tick = tick.fg_stroke.color;
                assert!(contrast(tick, *fill) >= yggdrasil_conf::contrast::LINES, "{what}: a tick of {tick:?} on {fill:?}");
            }
            // (on a light page it is filled with a grey)
            let (fill, line) = boxes[0];
            assert!(line.width >= 1.0 && (contrast(line.color, p.bg) >= yggdrasil_conf::contrast::LINES || fill != p.bg), "{what}");
        }
    }

    /// The same for the ring of a choice, also under the pointer and with the keyboard on it, and for a slider's rail in a menu.
    #[test]
    fn a_choice_and_a_slider_are_seen_in_a_menu() {
        use super::*;
        for (dark, high) in [(true, false), (false, false), (true, true), (false, true)] {
            for (state, pct) in [("at rest", 100), ("at rest", 30), ("under the pointer", 100), ("with the keyboard", 100)] {
                let p = palette_with(dark, None, high);
                let ctx = egui::Context::default();
                set_look(&ctx, dark, p, pct);
                let mut out = egui::FullOutput::default();
                let mut at = egui::Pos2::ZERO;
                for _ in 0..3 {
                    out.textures_delta.clear();
                    let events = if state == "under the pointer" { vec![egui::Event::PointerMoved(at)] } else { vec![] };
                    out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                        egui::containers::menu::menu_style(ui.style_mut());
                        in_menu(ui, |ui| {
                            let low = radio(ui, &p.translucent(pct), false, "Low");
                            at = low.rect.center();
                            if state == "with the keyboard" {
                                low.request_focus();
                            }
                            radio(ui, &p.translucent(pct), true, "High");
                            ui.add(egui::Slider::new(&mut 1, 0..=3).show_value(false));
                        });
                    });
                }
                out.textures_delta.clear();
                let what = format!("dark {dark}, high contrast {high}, {state}, {pct} %");
                let of = |s: &egui::epaint::ClippedShape| if let egui::Shape::Circle(c) = &s.shape { Some(*c) } else { None };
                let circles: Vec<_> = out.shapes.iter().filter_map(of).collect();
                let [empty, chosen, dot, ..] = circles[..] else { panic!("{what}: {circles:?}") };
                for ring in [empty, chosen] {
                    let seen = contrast(ring.stroke.color, p.field) >= yggdrasil_conf::contrast::LINES;
                    assert!(ring.stroke.width >= 1.0 && seen, "{what}: {ring:?}");
                }
                if pct == 100 {
                    assert!(contrast(dot.fill, chosen.fill) >= yggdrasil_conf::contrast::LINES, "{what}: {dot:?} in {chosen:?}");
                }
                let fill = |s: &egui::epaint::ClippedShape| if let egui::Shape::Rect(r) = &s.shape { Some(r.fill) } else { None };
                let rail = out.shapes.iter().rev().find_map(fill);
                assert_eq!(rail, Some(p.border), "{what}");
            }
        }
    }

    /// YGG-830: selected text had the accent's colour on a ground mixed from the accent, 2.6:1 for the usual one. The line around the
    /// text box in use has the accent still.
    #[test]
    fn selected_text_reads_and_its_box_keeps_the_accent() {
        use super::*;
        // (those that Settings offers, and a few more)
        let offered = [
            [124, 84, 214],
            [0x74, 0x53, 0x99],
            [61, 132, 245],
            [38, 162, 158],
            [52, 168, 83],
            [0x00, 0x7b, 0x43],
            [230, 176, 30],
            [240, 120, 40],
            [0xeb, 0x61, 0x01],
            [224, 60, 70],
            [0xb7, 0x28, 0x2e],
            [101, 0, 11],
            [220, 90, 160],
            [255, 255, 255],
        ];
        let accents =
            offered.map(Some).into_iter().chain([None, Some([255; 3]), Some([128; 3]), Some([255, 230, 0]), Some([0x65, 0, 0x0b])]);
        for (dark, accent) in accents.flat_map(|a| [(true, a), (false, a)]) {
            let ctx = egui::Context::default();
            apply(&ctx, dark, accent);
            let p = palette_for(dark, accent);
            let (id, mut text) = (egui::Id::unique("box"), "selected".to_string());
            let mut shapes = vec![];
            for _ in 0..3 {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    ui.memory_mut(|m| m.request_focus(id));
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(8));
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), id);
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                });
                out.textures_delta.clear();
                shapes = out.shapes;
            }
            let (mut letters, mut line) = (None, None);
            for s in &shapes {
                match &s.shape {
                    egui::Shape::Text(t) => {
                        let v = &t.galley.rows[0].visuals;
                        letters = Some(v.mesh.vertices[v.glyph_vertex_range.start].color);
                    }
                    egui::Shape::Rect(r) if r.stroke.width > 0.0 => line = Some(r.stroke.color),
                    _ => {}
                }
            }
            assert_eq!((letters, line), (Some(p.text), Some(p.accent)), "{accent:?}, dark {dark}");
            let r = contrast(p.text, p.select);
            assert!(r >= yggdrasil_conf::contrast::STATUS, "{accent:?}, dark {dark}: {r:.2}:1");
        }
    }

    #[test]
    fn the_high_contrast_palettes_meet_the_contrast_levels() {
        use super::*;
        use yggdrasil_conf::contrast::{LINES, STATUS, TEXT};
        let accents =
            [None, Some([0x65, 0x00, 0x0b]), Some([255, 255, 255]), Some([255, 230, 0]), Some([128, 128, 128]), Some([110, 70, 200])];
        for dark in [true, false] {
            for accent in accents {
                let p = palette_with(dark, accent, true);
                let at = |a: Color32, b: Color32, min: f32, what: &str| {
                    let r = contrast(a, b);
                    assert!(r >= min, "{} {accent:?}: {what} is {r:.2}:1, under {min}:1", if dark { "dark" } else { "light" });
                };
                for (bg, name) in [
                    (p.bg, "bg"),
                    (p.sidebar, "sidebar"),
                    (p.strip, "strip"),
                    (p.field, "field"),
                    (p.hover, "hover"),
                    (p.row_alt, "row_alt"),
                    (p.select, "select"),
                    (p.tab_active, "tab_active"),
                ] {
                    at(p.text, bg, TEXT, &format!("text on {name}"));
                }
                for (bg, name) in [(p.bg, "bg"), (p.sidebar, "sidebar"), (p.field, "field"), (p.row_alt, "row_alt")] {
                    at(p.dim, bg, TEXT, &format!("dim text on {name}"));
                    at(p.accent, bg, TEXT, &format!("accent on {name}"));
                    at(p.border, bg, LINES, &format!("lines on {name}"));
                    for (c, what) in [(p.green, "green"), (p.amber, "amber"), (p.red, "red"), (p.highlight, "highlight")] {
                        at(c, bg, STATUS, &format!("{what} on {name}"));
                    }
                    for (c, what) in [(p.folder, "folder"), (p.file, "file"), (p.drive, "drive")] {
                        at(c, bg, LINES, &format!("{what} icon on {name}"));
                    }
                }
                at(p.on_accent(), p.accent, TEXT, "text on the accent");
            }
            // off, the palette is the usual one
            assert!(!palette_with(dark, None, false).high_contrast && palette_with(dark, None, true).high_contrast);
        }
    }

    /// YGG-603: every pair the apps draw in the three schemes, in their own accent and in accents of every lightness; the usual scheme's
    /// colours are older than these levels.
    #[test]
    fn a_colour_scheme_s_palettes_read_with_any_accent() {
        use super::*;
        use yggdrasil_conf::contrast::{LINES, STATUS, TEXT};
        let accents =
            [None, Some([0x65, 0x00, 0x0b]), Some([255, 255, 255]), Some([255, 230, 0]), Some([128, 128, 128]), Some([40, 160, 90])];
        for (s, dark) in SCHEMES[1..].iter().flat_map(|s| [(s, true), (s, false)]) {
            for accent in accents {
                let p = palette_of(s, dark, accent);
                let at = |a: Color32, b: Color32, min: f32, what: &str| {
                    let r = contrast(a, b);
                    assert!(r >= min, "{}, dark {dark}, {accent:?}: {what} is {r:.2}:1, under {min}:1", s.id);
                };
                for (bg, name) in [
                    (p.bg, "bg"),
                    (p.sidebar, "sidebar"),
                    (p.strip, "strip"),
                    (p.field, "field"),
                    (p.hover, "hover"),
                    (p.row_alt, "row_alt"),
                ] {
                    at(p.text, bg, TEXT, &format!("text on {name}"));
                    at(p.dim, bg, STATUS, &format!("dim text on {name}"));
                    at(p.amber, bg, STATUS, &format!("amber on {name}"));
                }
                at(p.text, p.select, STATUS, "text on a selected row");
                at(p.dim, p.select, STATUS, "dim text on a selected row");
                if accent.is_none() {
                    assert!(contrast(p.select, p.bg) >= 1.15, "{}, dark {dark}: a selected row can be told from the others", s.id);
                }
                at(p.text, p.tab_active, STATUS, "the active tab's text");
                at(p.amber_on_select(), p.select, STATUS, "amber on a selected row");
                at(p.on_accent(), p.accent, STATUS, "text on the accent");
                at(p.on(p.red_fill), p.red_fill, STATUS, "text on red");
                at(p.highlight, p.bg, LINES, "the highlight");
                if accent.is_none() {
                    at(p.accent, p.bg, LINES, "the scheme's accent");
                    assert_eq!([p.accent.r(), p.accent.g(), p.accent.b()], s.colours(dark).accent.unwrap(), "{}: as it is written", s.id);
                }
            }
        }
        // the usual one, as `palette_with` always gave it
        for dark in [true, false] {
            let (a, b) = (palette_of(&SCHEMES[0], dark, None), palette_with(dark, None, false));
            assert_eq!((a.bg, a.accent, a.select, a.highlight), (b.bg, b.accent, b.select, b.highlight));
            // with an accent that a scheme takes less of
            let yellow = palette_of(&SCHEMES[0], dark, Some([255, 230, 0]));
            assert_eq!(yellow.select, mix(yellow.bg, Color32::from_rgb(255, 230, 0), if dark { 0.28 } else { 0.30 }));
            assert_eq!(yellow.tab_active, mix(yellow.bg, Color32::from_rgb(255, 230, 0), if dark { 0.55 } else { 0.40 }));
        }
    }

    /// YGG-603: what stands on a fill goes by that fill: a light accent has dark text, and the red of a button that deletes keeps its
    /// white whatever the accent is.
    #[test]
    fn text_on_a_fill_goes_by_the_fill() {
        use super::*;
        let ink = Color32::from_rgb(24, 20, 36);
        for dark in [true, false] {
            for (accent, text) in [([124, 84, 214], Color32::WHITE), ([38, 162, 158], ink), ([255; 3], ink), ([0; 3], Color32::WHITE)] {
                let p = palette_with(dark, Some(accent), false);
                assert_eq!((p.on_accent(), p.on(p.red_fill)), (text, Color32::WHITE), "{accent:?}");
                assert!(contrast(p.on(p.red_fill), p.red_fill) >= yggdrasil_conf::contrast::STATUS);
                let tile = p.tint(0.55);
                assert!(tile.is_opaque() && tile != p.bg && contrast(p.on(tile), tile) >= 4.2, "{accent:?}, dark {dark}: {tile:?}");
            }
            let p = palette_with(dark, Some([124, 84, 214]), true);
            assert!(contrast(p.on(p.red_fill), p.red_fill) >= yggdrasil_conf::contrast::TEXT);
        }
    }

    /// YGG-503: amber as text in the light style, on every surface the apps write it on: the page, the side panels, the cards, a
    /// row under the pointer or of the other shade, the header strip, and Agora's look-alike panel (amber at 12 % over the page).
    #[test]
    fn the_light_amber_reads_on_every_surface() {
        use super::*;
        use yggdrasil_conf::contrast::STATUS;
        let p = palette_with(false, None, false);
        let tinted = mix(p.bg, p.amber, 0.12);
        for (back, name) in [
            (p.bg, "bg"),
            (p.sidebar, "sidebar"),
            (p.strip, "strip"),
            (p.field, "field"),
            (p.hover, "hover"),
            (p.row_alt, "row_alt"),
            (tinted, "the look-alike panel"),
        ] {
            let r = contrast(p.amber, back);
            assert!(r >= STATUS, "amber on {name} is {r:.2}:1");
        }
    }

    /// YGG-284: words in every colour that has a meaning, and dim ones, on every ground, in every scheme and style; and what is more than
    /// a line for looks.
    #[test]
    fn words_and_marks_read_in_every_palette() {
        use super::*;
        use yggdrasil_conf::contrast::{LINES, STATUS};
        for (s, dark) in SCHEMES.iter().flat_map(|s| [(s, true), (s, false)]) {
            for high in [false, true] {
                let p = if high { palette_with(dark, None, true) } else { palette_of(s, dark, None) };
                let grounds = [(p.bg, "bg"), (p.sidebar, "sidebar"), (p.strip, "strip"), (p.field, "field"), (p.row_alt, "row_alt")];
                let mut pairs = vec![(p.on(p.red_fill), p.red_fill, "red_fill", "words", STATUS)];
                for (ground, name) in grounds {
                    pairs.extend(
                        [(p.dim, "dim words"), (p.red, "red words"), (p.amber, "amber words")].map(|(c, w)| (c, ground, name, w, STATUS)),
                    );
                    pairs.push((p.green, ground, name, "green", LINES));
                }
                for (ground, name) in [(p.bg, "bg"), (p.field, "field")] {
                    pairs.push((p.mark(), ground, name, "a mark", LINES));
                }
                for (c, ground, name, what, least) in pairs {
                    let r = contrast(c, ground);
                    assert!(r >= least, "{}, dark {dark}, high contrast {high}: {what} on {name} is {r:.2}:1", s.id);
                }
            }
        }
    }

    /// YGG-503: a selected row takes its colour from the accent, so its amber text is checked with accents light and dark.
    #[test]
    fn amber_on_a_selected_row_reads_with_any_accent() {
        use super::*;
        use yggdrasil_conf::contrast::STATUS;
        let accents =
            [None, Some([0x65, 0x00, 0x0b]), Some([255, 255, 255]), Some([255, 230, 0]), Some([128, 128, 128]), Some([40, 160, 90])];
        for dark in [true, false] {
            for high in [true, false] {
                for accent in accents {
                    let p = palette_with(dark, accent, high);
                    let r = contrast(p.amber_on_select(), p.select);
                    assert!(r >= STATUS, "dark {dark}, high contrast {high}, {accent:?}: {r:.2}:1");
                }
            }
        }
        let dark = palette_with(true, Some([124, 84, 214]), false);
        assert_eq!(dark.amber_on_select(), dark.amber, "it stays amber where that reads");
    }

    /// The usage bars' three colours stay green, amber and red by hue in both styles, not by lightness alone (YGG-503 made the
    /// light amber as deep as the red).
    #[test]
    fn a_usage_bars_colours_are_told_apart_by_hue() {
        use super::*;
        // in degrees: red 0, yellow 60, green 120
        let hue = |c: Color32| {
            let [r, g, b] = [c.r(), c.g(), c.b()].map(f32::from);
            let (max, min) = (r.max(g).max(b), r.min(g).min(b));
            let sixth = if max == r {
                (g - b) / (max - min)
            } else if max == g {
                2.0 + (b - r) / (max - min)
            } else {
                4.0 + (r - g) / (max - min)
            };
            sixth * 60.0
        };
        for dark in [true, false] {
            let p = palette_with(dark, None, false);
            let [low, high, full] = [0.5, 0.8, 0.97].map(|f| hue(usage_color(&p, f)));
            assert!((30.0..=50.0).contains(&high), "dark {dark}: amber's hue is {high:.0}");
            assert!(high - full >= 30.0 && low - high >= 30.0, "dark {dark}: green {low:.0}, amber {high:.0}, red {full:.0}");
        }
    }

    /// YGG-678: the list of the installed fonts is written file by file; the windows are woken once it is whole. The other
    /// folders still wake them at once.
    #[test]
    fn a_new_font_wakes_the_windows_when_its_list_is_written() {
        use super::*;
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("ygg-ui-fonts-watch-{}", std::process::id()));
        let (settings, list) = (dir.join("settings"), dir.join("list"));
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::create_dir_all(&list).unwrap();
        let watch = start_watch(&[settings.clone(), list.clone()]);
        let ctx = egui::Context::default();
        changed_on(watch, &ctx, "fonts");
        let woken = || {
            let start = Instant::now();
            while !changed_on(watch, &ctx, "fonts") {
                assert!(start.elapsed() < Duration::from_secs(5), "the watch saw nothing");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let mut last = Instant::now();
        for i in 0..4 {
            std::fs::write(list.join(format!("{i}.TMP")), "x").unwrap();
            last = Instant::now();
            std::fs::rename(list.join(format!("{i}.TMP")), list.join(format!("{i}.cache"))).unwrap();
        }
        woken();
        assert!(last.elapsed() >= SETTLED - Duration::from_millis(20), "{:?} after the last file", last.elapsed());
        std::fs::write(settings.join("panel.conf"), "x").unwrap();
        woken();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_text_size_and_a_clock_written_in_settings_are_applied_without_polling() {
        use super::*;
        // a watch of its own on a folder of its own (the environment is the whole test process's)
        let dir = std::env::temp_dir().join(format!("ygg-ui-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let watch = start_watch(std::slice::from_ref(&dir));
        assert!(watch.is_some());
        let ctx = egui::Context::default();
        assert!(changed_on(watch, &ctx, "accessibility"), "the first frame reads");
        assert!(!changed_on(watch, &ctx, "accessibility"), "nothing changed: nothing to read again");
        assert!(changed_on(watch, &ctx, "another reader"), "a reader's first call reads");
        let conf = dir.join("panel.conf");
        std::fs::write(&conf, "clock_24h = no\ntext_scale = 150\n").unwrap();
        let start = std::time::Instant::now();
        while !changed_on(watch, &ctx, "accessibility") {
            assert!(start.elapsed() < std::time::Duration::from_secs(5), "the watch did not see the write");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // the file is made, then written: read again at each change until the write is in
        let zoom = loop {
            apply_settings(&ctx, &yggdrasil_conf::PanelConf::parse(&std::fs::read_to_string(&conf).unwrap()), "");
            // egui takes a new zoom at the start of the next frame
            let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
            out.textures_delta.clear();
            let zoom = ctx.zoom_factor();
            if (zoom - 1.5).abs() < 0.001 || start.elapsed() > std::time::Duration::from_secs(5) {
                break zoom;
            }
            while !changed_on(watch, &ctx, "accessibility") && start.elapsed() < std::time::Duration::from_secs(5) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        std::fs::remove_dir_all(&dir).unwrap();
        assert!((zoom - 1.5).abs() < 0.001, "{zoom}");
        assert_eq!((clock(), clock_of(true)), ("%-I:%M %p", "%H:%M"));
    }

    #[test]
    fn the_text_cursor_stops_blinking_after_ten_quiet_seconds_and_starts_at_a_key() {
        use super::*;
        let ctx = egui::Context::default();
        let frame = |t: f64, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(egui::RawInput { time: Some(t), events, ..Default::default() }, |_| cursor_rest(&ctx));
            out.textures_delta.clear();
            ctx.global_style().visuals.text_cursor.blink
        };
        assert!(frame(0.0, vec![]));
        assert!(frame(9.0, vec![]));
        assert!(!frame(10.5, vec![]), "ten quiet seconds: the cursor stays lit");
        assert!(frame(11.0, vec![egui::Event::Text("1".into())]), "a key: it blinks again");
        assert!(!frame(21.5, vec![]));
    }

    #[test]
    fn a_very_dark_accent_is_lifted_for_text_on_dark() {
        let rosewood = Color32::from_rgb(101, 0, 11);
        let p = palette_for(true, Some([101, 0, 11]));
        assert_eq!(p.accent, Color32::from_rgb(176, 0, 19), "same hue, readable");
        assert_eq!(palette_for(false, Some([101, 0, 11])).accent, rosewood, "the light style keeps it");
        assert_eq!(readable_on_dark(Color32::from_rgb(124, 84, 214)), Color32::from_rgb(124, 84, 214), "bright enough already");
        assert_eq!(readable_on_dark(Color32::BLACK), Color32::BLACK);
        let evergreen = Color32::from_rgb(0, 0x7b, 0x43);
        assert_eq!(readable_on_dark(evergreen), evergreen, "it stands out as it is, and is the panel's and GTK's green too");
    }

    use super::*;

    #[test]
    fn no_accent_gives_the_default_palette() {
        let a = palette(true);
        let b = palette_for(true, None);
        assert_eq!((a.accent, a.tab_active, a.select), (b.accent, b.tab_active, b.select));
    }

    #[test]
    fn a_system_accent_drives_the_highlights_and_stays_readable() {
        let p = palette_for(true, Some([40, 160, 90]));
        assert_eq!(p.accent, Color32::from_rgb(40, 160, 90));
        // The selection and active tab take the accent's hue but stay darker than the accent itself.
        assert!(p.select.g() > p.select.r() && p.select.g() > p.select.b());
        assert!(p.tab_active.g() > p.tab_active.r());
        assert!(p.select.g() < p.accent.g());
        // The background and text are untouched.
        assert_eq!(p.bg, palette(true).bg);
        assert_eq!(p.text, palette(true).text);
    }

    #[test]
    fn controls_of_the_light_style_have_an_edge_and_the_dark_ones_stay_as_they_were() {
        let ctx = egui::Context::default();
        apply_opacity(&ctx, false, None, 100);
        let p = palette_with(false, None, false);
        let v = ctx.global_style().visuals.clone();
        for (what, w) in [("at rest", v.widgets.inactive), ("under the pointer", v.widgets.hovered), ("open", v.widgets.open)] {
            assert!(w.bg_stroke.width >= 1.0 && ![p.bg, p.field].contains(&w.bg_stroke.color), "{what}: {:?}", w.bg_stroke);
        }
        assert!(![p.bg, p.field].contains(&v.widgets.inactive.bg_fill), "a slider's rail");
        for dark in [true, false] {
            let off = palette_with(dark, None, false).switch_off();
            assert!(contrast(off, Color32::WHITE) >= 3.0, "the knob of a switch that is off: {off:?}");
        }
        // changed in an open window: nothing of the other look stays
        for first in [true, false] {
            let new = egui::Context::default();
            apply_opacity(&new, first, None, 100);
            apply_opacity(&ctx, !first, None, 100);
            apply_opacity(&ctx, first, None, 100);
            assert_eq!(ctx.global_style().visuals, new.global_style().visuals, "dark: {first}");
        }
        assert_eq!(palette_with(true, None, false).switch_off(), palette_with(true, None, false).hover);
    }

    #[test]
    fn the_light_palette_gets_lighter_mixes() {
        let p = palette_for(false, Some([110, 70, 200]));
        assert!(p.select.r() > 190, "light selection should be pale, got {:?}", p.select);
    }
}
