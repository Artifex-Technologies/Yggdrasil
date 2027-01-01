//! The top bar's pills at its clock end: what there is and how long each is, which the plan gives its places (barplan.rs), and how
//! each is drawn, in full and small. What the plan folded is behind the arrow, in the list it opens (foldlist.rs). The taskbar's far
//! end holds the same things and takes from here what the two have in common.

use resvg::tiny_skia::Pixmap;
use yggdrasil_conf::signs;

use crate::addons::{self, Level, View};
use crate::barplan::{plan, Item, Plan, Show, Which};
use crate::drawn::Key;
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::shell::{self, Action, Hit, Look, Model};
use crate::tray::TrayItem;
use crate::vpn;

/// Between two pills, and beside the screen's edge and the notch.
pub const GAP: f32 = 6.0;
pub const END: f32 = 8.0;
/// The arrow's length, on the taskbar too: a finger must hit it.
pub const ARROW: f32 = 24.0;
/// Beside a pill's text.
const PAD: f32 = 10.0;
const TRAY: f32 = 26.0;
/// Bluetooth's and the network's.
const ICON_PILL: f32 = 28.0;
/// The icon in a pill, and that with the room up to the text after it.
const ICON: f32 = 14.0;
const ICON_SLOT: f32 = 20.0;
/// The battery with its nub (`shell::draw_battery`).
const CELL: f32 = 25.0;
/// More tray icons than this never stand on a bar.
const TRAY_MOST: usize = 8;

/// The room for pills on each side of the notch of a bar `w` units long. The notch counts as closed, also while Fylgja is open and
/// covers more of the bar: nothing jumps when it opens.
pub fn half(w: f32) -> f32 {
    (w - shell::NOTCH_W) / 2.0 - 2.0 * END
}

/// What the pills are drawn with, and what is already on the bar to be clicked.
pub struct Bar<'a> {
    pub pix: &'a mut Pixmap,
    pub s: f32,
    pub m: &'a Model,
    pub lk: Look,
    pub fonts: &'a Fonts,
    pub icons: &'a mut Icons,
    pub hover: Option<usize>,
    pub hits: &'a mut Vec<Hit>,
}

/// The tray icons that belong on a bar, `len` long: first the ones their apps show, then (away, behind the arrow) the ones they
/// hide and those past the eighth. An icon a bar add-on stands in for is not among them: its entries are on that add-on's card.
pub fn tray_items(m: &Model, len: f32) -> impl Iterator<Item = Item> + '_ {
    let ours = |t: &&TrayItem| addons::stands_for(&m.addons, &t.id).is_none();
    let (shown, hidden): (Vec<&TrayItem>, Vec<&TrayItem>) = m.tray.iter().filter(ours).partition(|t| t.shown());
    let away = move |i: usize, t: &TrayItem| i >= TRAY_MOST || !t.shown();
    shown.into_iter().chain(hidden).enumerate().map(move |(i, t)| Item { away: away(i, t), ..Item::new(Which::Tray(t.key.clone()), len) })
}

/// The add-ons with a pill, from the clock's side: the last of the list is nearest to it. The battery is not one of them, it has a
/// place of its own.
pub fn with_pill(m: &Model) -> impl Iterator<Item = &View> {
    m.addons.iter().rev().filter(|a| a.id != shell::BATTERY_ADDON && a.has_pill())
}

/// An add-on for the plan.
pub fn addon_item(a: &View, full: f32, small: Option<f32>) -> Item {
    Item {
        small,
        sign: signs::of(&a.id).is_some(),
        alert: a.level == Level::Alert,
        counts: a.counts(),
        ..Item::new(Which::Addon(a.id.clone()), full)
    }
}

/// The text an add-on's length is measured by: while it counts down every digit is the widest there is, or everything beside it
/// would move every second.
pub fn measured(a: &View, now: i64, font: &paint::Face) -> String {
    let text = a.display(now);
    if a.counts().is_none() {
        return text;
    }
    let w = paint::Width::new(font, 12.0);
    let widest = ('0'..='9').max_by(|a, b| w.with(*a).total_cmp(&w.with(*b))).unwrap_or('0');
    text.chars().map(|c| if c.is_ascii_digit() { widest } else { c }).collect()
}

/// The add-on with this id and its place in the model.
pub fn addon<'a>(m: &'a Model, id: &str) -> Option<(usize, &'a View)> {
    m.addons.iter().enumerate().find(|(_, a)| a.id == id)
}

/// The battery's add-on, its place in the model, its level and whether it charges, when there is a battery to show.
pub fn battery(m: &Model) -> Option<(usize, &View, f32, bool)> {
    let (i, a) = m.addons.iter().enumerate().find(|(_, a)| a.id == shell::BATTERY_ADDON && shell::battery_pill(a).is_some())?;
    shell::battery_pill(a).map(|(pct, charging)| (i, a, pct, charging))
}

/// What a bar shows at its clock end, a taskbar at its far end and the arrow's list draw from. Of an add-on that counts down it is the
/// text, not the seconds.
pub fn key(k: &mut Key, m: &Model) {
    k.add((&m.clock, &m.date, m.notifs.unread_count(), &m.tray, m.status.net.icon(), m.status.bt.icon()));
    k.add((m.status.bt == crate::status::Bt::Missing, vpn::shown(m)));
    for a in &m.addons {
        k.add((&a.id, &a.name, a.display(m.now_secs), a.counts(), a.level, &a.icon, a.off, a.ring, &a.tray, shell::battery_pill(a)));
    }
}

/// Draws an add-on's ring, if it has one, around `at` (pixels) with the radius `r` (units): all of it faint in `ink`, and as far as it
/// is filled in `col`.
pub fn draw_ring(pix: &mut Pixmap, s: f32, a: &View, (x, y): (f32, f32), r: f32, ink: Rgba, col: Rgba) {
    let Some(filled) = a.ring else { return };
    paint::stroke_arc(pix, x, y, r * s, 2.2 * s, 1.0, (ink.0, ink.1, ink.2, 60));
    paint::stroke_arc(pix, x, y, r * s, 2.2 * s, filled / 100.0, col);
}

/// Draws an add-on's icon, `size` units across, from `x` on and around the line `cy` (pixels); false when there is none to draw. A
/// sign has the panel's own picture, whatever the icon pack.
pub fn draw_icon(pix: &mut Pixmap, s: f32, icons: &mut Icons, a: &View, (x, cy): (i32, f32), size: f32, c: Rgba) -> bool {
    if let Some(sign) = signs::of(&a.id) {
        return crate::quick::glyph(pix, s, sign.icon, (x as f32 / s + size / 2.0, cy / s), size / 18.0, c);
    }
    let px = (size * s) as u32;
    let Some(ic) = icons.get_tinted(&a.icon, px, c) else { return false };
    paint::draw_pixmap(pix, ic, x, (cy - px as f32 / 2.0).round() as i32);
    true
}

/// Whether an add-on has an icon that can be drawn, without which it does not get smaller: it would be an empty pill.
pub fn icon_there(a: &View, s: f32, icons: &mut Icons, size: f32, c: Rgba) -> bool {
    signs::of(&a.id).is_some() || !a.icon.is_empty() && icons.get_tinted(&a.icon, (size * s) as u32, c).is_some()
}

/// Whether something asks for attention: only an add-on does.
pub fn level(m: &Model, which: &Which) -> Level {
    match which {
        Which::Addon(id) => addon(m, id).map(|(_, a)| a.level),
        Which::Battery => battery(m).map(|(_, a, _, _)| a.level),
        _ => None,
    }
    .unwrap_or_default()
}

/// The arrow's dot at (x, y): red when something behind it is in "alert", amber for "warn".
pub fn draw_dot(pix: &mut Pixmap, s: f32, m: &Model, plan: &Plan, (x, y): (f32, f32)) {
    let worst = plan.folded().map(|w| level(m, w)).max().unwrap_or_default();
    if worst != Level::Ok {
        paint::fill_circle(pix, x * s, y * s, 3.0 * s, worst.colour((0, 0, 0, 0), m.dark));
    }
}

fn stamp(m: &Model) -> String {
    format!("{}   {}", m.date, m.clock)
}

fn percent(pct: f32) -> String {
    format!("{}%", pct.round() as u32)
}

fn count(unread: usize) -> String {
    if unread > 9 {
        "9+".into()
    } else {
        unread.to_string()
    }
}

impl Bar<'_> {
    fn wide(&self, size: f32, text: &str) -> f32 {
        paint::text_width(&self.fonts.regular, size, text)
    }

    /// An add-on's length: its icon, its ring (how far a limit is used, say) and its text.
    fn addon_len(&self, a: &View) -> f32 {
        let text = measured(a, self.m.now_secs, &self.fonts.regular);
        self.wide(12.0, &text) + 2.0 * PAD + Self::before_text(a, &text)
    }

    fn before_text(a: &View, text: &str) -> f32 {
        let icon = match (a.icon.is_empty(), text.is_empty()) {
            (true, _) => 0.0,
            (_, true) => ICON,
            _ => ICON_SLOT,
        };
        icon + if a.ring.is_some() { ICON_SLOT } else { 0.0 }
    }

    fn addon_items(&mut self, which: impl Fn(&&View) -> bool) -> Vec<Item> {
        let m = self.m;
        with_pill(m)
            .filter(which)
            .map(|a| {
                let small = !a.text.is_empty() && icon_there(a, self.s, self.icons, ICON, a.level.colour(self.lk.text, m.dark));
                addon_item(a, self.addon_len(a), small.then_some(ICON + 2.0 * PAD))
            })
            .collect()
    }

    /// Everything at the bar's clock end, from the screen's edge inwards.
    fn items(&mut self) -> Vec<Item> {
        let m = self.m;
        let mut v = vec![Item {
            small: Some(self.wide(12.5, &m.clock) + 2.0 * PAD),
            ..Item::new(Which::Clock, self.wide(12.5, &stamp(m)) + 2.0 * PAD)
        }];
        if let Some((_, _, pct, _)) = battery(m) {
            let full = self.wide(12.5, &percent(pct)) + 6.0 + CELL + 2.0 * PAD;
            v.push(Item { small: Some(CELL + 2.0 * PAD), ..Item::new(Which::Battery, full) });
        }
        let unread = m.notifs.unread_count();
        if unread > 0 {
            v.push(Item::new(Which::Unread, (paint::text_width(&self.fonts.bold, 11.5, &count(unread)) + 16.0).max(24.0)));
        }
        v.extend(tray_items(m, TRAY));
        v.push(Item::new(Which::Arrow, ARROW));
        v.extend(self.addon_items(|_| true));
        if m.status.bt != crate::status::Bt::Missing {
            v.push(Item::new(Which::Bluetooth, ICON_PILL));
        }
        v.extend(vpn::shown(m).map(|state| match self.wide(12.0, state.short()) {
            0.0 => Item::new(Which::Vpn, ICON_PILL),
            text => Item { small: Some(ICON_PILL), ..Item::new(Which::Vpn, text + ICON_SLOT + 2.0 * PAD) },
        }));
        v.push(Item::new(Which::Network, ICON_PILL));
        v
    }

    /// Draws the pills at the bar's clock end; `before` is the plan it was last drawn with.
    pub fn draw_end(&mut self, before: &Plan) -> Plan {
        let room = half(self.pix.width() as f32 / self.s);
        let items = self.items();
        self.draw(plan(&items, room, room, GAP, before))
    }

    /// Draws the signs alone, at the right end of a tiling screen's slim bar, where its clock leaves them this `room`.
    pub fn draw_signs(&mut self, room: f32, before: &Plan) -> Plan {
        let items = self.addon_items(|a| signs::of(&a.id).is_some());
        self.draw(plan(&items, room, room, GAP, before))
    }

    fn draw(&mut self, plan: Plan) -> Plan {
        for slot in plan.shown() {
            let x = self.pix.width() as f32 - (END + slot.at + slot.len) * self.s;
            self.pill(x, slot.len * self.s, &slot.which, slot.show == Show::Small, &plan);
        }
        plan
    }

    /// One pill, `wd` long from `x` on (pixels).
    fn pill(&mut self, x: f32, wd: f32, which: &Which, small: bool, plan: &Plan) {
        let (s, m, lk) = (self.s, self.m, self.lk);
        let (h, ph) = (self.pix.height() as f32, 22.0 * s);
        let (cy, py, r) = (h / 2.0, (h - ph) / 2.0, 7.0 * s);
        let ground = match which {
            // (a dark text needs all of the accent under it)
            Which::Unread => paint::accent(if paint::high_contrast() || paint::on_accent() != crate::tones::WHITE { 255 } else { 235 }),
            _ => lk.bg,
        };
        if ground.3 > 0 {
            paint::fill_rounded(self.pix, x, py, wd, ph, r, ground);
        }
        if self.hover == Some(self.hits.len()) && *which != Which::Unread {
            paint::fill_rounded(self.pix, x, py, wd, ph, r, lk.hover);
        }
        let action = match which {
            Which::Clock => {
                let text = if small { m.clock.clone() } else { stamp(m) };
                // in its middle where the plan had to make it narrower than it would like
                let from = x + ((wd - self.wide(12.5, &text) * s) / 2.0).min(PAD * s);
                paint::draw_text(self.pix, &self.fonts.regular, 12.5 * s, from, cy, lk.text, &text);
                Action::Clock
            }
            Which::Battery => {
                let Some((i, a, pct, charging)) = battery(m) else { return };
                let mut from = x + PAD * s;
                if !small {
                    from += paint::draw_text(self.pix, &self.fonts.regular, 12.5 * s, from, cy, lk.text, &percent(pct)) + 6.0 * s;
                }
                shell::draw_battery(self.pix, s, from / s, cy / s, pct, charging, a.level, (lk.text, m.dark));
                Action::Addon(i)
            }
            Which::Unread => {
                let label = count(m.notifs.unread_count());
                let from = x + (wd - paint::text_width(&self.fonts.bold, 11.5 * s, &label)) / 2.0;
                let ink = paint::on_accent();
                paint::draw_text(self.pix, &self.fonts.bold, 11.5 * s, from, cy, ink, &label);
                Action::Notifications
            }
            Which::Tray(key) => {
                let Some(it) = m.tray.iter().find(|t| &t.key == key) else { return };
                let px = (16.0 * s) as u32;
                match crate::tray::icon_pixmap(it, self.icons, px) {
                    Some(pm) => {
                        let (ix, iy) = ((x + (wd - px as f32) / 2.0) as i32, (cy - px as f32 / 2.0).round() as i32);
                        paint::draw_pixmap(self.pix, &pm, ix, iy);
                    }
                    None => self.letter(x + wd / 2.0, cy, 11.0, lk.text, &it.letter()),
                }
                Action::Tray(key.clone())
            }
            Which::Arrow => {
                self.letter(x + wd / 2.0, cy - s, 13.0, lk.dim, "‹");
                draw_dot(self.pix, s, m, plan, ((x + wd) / s - 6.0, cy / s - 5.5));
                Action::Fold
            }
            Which::Addon(id) => {
                let Some((i, a)) = addon(m, id) else { return };
                self.addon(x, wd, cy, a, small);
                Action::Addon(i)
            }
            Which::Bluetooth | Which::Network => {
                let net = *which == Which::Network;
                let name = if net { m.status.net.icon() } else { m.status.bt.icon() };
                let px = (ICON * s) as u32;
                if let Some(ic) = self.icons.get_tinted(name, px, lk.text) {
                    paint::draw_pixmap(self.pix, ic, (x + (wd - px as f32) / 2.0) as i32, (cy - px as f32 / 2.0).round() as i32);
                }
                if net {
                    Action::Network
                } else {
                    Action::Bluetooth
                }
            }
            Which::Vpn => {
                let Some(state) = vpn::shown(m) else { return };
                let text = if small { "" } else { state.short() };
                let px = (ICON * s) as u32;
                let from = if text.is_empty() { x + (wd - px as f32) / 2.0 } else { x + PAD * s };
                if let Some(ic) = self.icons.get_tinted(state.icon(), px, lk.text) {
                    paint::draw_pixmap(self.pix, ic, from as i32, (cy - px as f32 / 2.0).round() as i32);
                }
                paint::draw_text(self.pix, &self.fonts.regular, 12.0 * s, from + ICON_SLOT * s, cy, lk.text, text);
                Action::Vpn
            }
            // these stand elsewhere
            Which::Start | Which::Desktops | Which::Name | Which::Status => return,
        };
        self.hits.push(Hit { rect: (x, 0.0, wd, h), action });
    }

    /// An add-on's pill: its icon, its ring and its text, red or amber when it says something needs attention. Small it is its icon in
    /// that colour.
    fn addon(&mut self, x: f32, wd: f32, cy: f32, a: &View, small: bool) {
        let (s, ink) = (self.s, self.lk.text);
        let col = a.level.colour(ink, self.m.dark);
        if small {
            draw_icon(self.pix, s, self.icons, a, ((x + (wd - ICON * s) / 2.0) as i32, cy), ICON, col);
            return;
        }
        let text = a.display(self.m.now_secs);
        let before = Self::before_text(a, &text);
        let from = x + PAD * s;
        let sign = signs::of(&a.id).is_some();
        if !a.icon.is_empty() {
            draw_icon(self.pix, s, self.icons, a, (from as i32, cy), ICON, if sign { col } else { ink });
        }
        draw_ring(self.pix, s, a, (from + (before - ICON_SLOT + ICON / 2.0) * s, cy), ICON / 2.0 - 1.5, ink, col);
        paint::draw_text(self.pix, &self.fonts.regular, 12.0 * s, from + before * s, cy, col, &text);
    }

    /// A few letters in the middle of `cx`.
    fn letter(&mut self, cx: f32, cy: f32, size: f32, c: Rgba, text: &str) {
        let w = paint::text_width(&self.fonts.bold, size * self.s, text);
        paint::draw_text(self.pix, &self.fonts.bold, size * self.s, cx - w / 2.0, cy, c, text);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::barplan::Fold;
    use crate::shell::Rect;
    use crate::status::{Bt, Desktop, Net, Status};
    use yggdrasil_conf::PanelConf;

    pub const TEXT_SIZES: [u16; 4] = [100, 125, 150, 175];

    /// An add-on with its icon by the file, as the computer that runs this may not have our icon pack.
    pub fn addon(id: &str, name: &str, json: &str, icon: &str) -> View {
        let file = |icon: &str| format!("{}/../liki/share/symbolic/{icon}-symbolic.svg", env!("CARGO_MANIFEST_DIR"));
        View { icon: if icon.is_empty() { String::new() } else { file(icon) }, ..addons::parse(id, name, json) }
    }

    pub fn sharing() -> View {
        let sign = signs::of("screen-sharing").unwrap();
        View { icon: sign.icon.into(), ..addon(sign.id, "Screen sharing", r#"{"text":"Sharing","state":"alert"}"#, "") }
    }

    fn battery() -> View {
        let json = r#"{"text":"72 %","lines":[{"title":"Battery","value":"72 %","percent":72}]}"#;
        addon(shell::BATTERY_ADDON, "Battery", json, "")
    }

    fn calm() -> Vec<View> {
        vec![
            addon("agents", "Agents", r#"{"text":"31% · 2d","ring":31}"#, ""),
            addon("authenticator", "Authenticator", "{}", "authenticator"),
            addon("health", "Health", r#"{"text":"24:59"}"#, "timer"),
            addon("timer", "Timer", "{}", "timer"),
            addon("weather", "Weather", r#"{"text":"12°C"}"#, "weather-few-clouds"),
            battery(),
        ]
    }

    pub fn busy() -> Vec<View> {
        vec![
            addon("agents", "Agents", r#"{"text":"78% · 2d","state":"warn","ring":78}"#, ""),
            addon("authenticator", "Authenticator", "{}", "authenticator"),
            addon("controllers", "Controllers", r#"{"text":"40% · charging"}"#, "input-gaming"),
            addon("health", "Health", r#"{"text":"Break","state":"alert"}"#, "timer"),
            addon("yggdrasil-osk", "On-screen keyboard", "{}", "input-gaming"),
            sharing(),
            addon("timer", "Timer", r#"{"text":"Tea {countdown} +1","until":299}"#, "timer"),
            addon("weather", "Weather", r#"{"text":"12°C · rain in 40 min"}"#, "weather-showers-scattered"),
            battery(),
        ]
    }

    /// Calm: a usual day. Busy: every add-on there is. Overfull: more of all than any bar has room for. Each with its tray icons.
    pub fn sets() -> [(&'static str, Vec<View>, usize); 3] {
        let twice = busy().into_iter().filter(|v| v.id != "screen-sharing" && v.id != shell::BATTERY_ADDON);
        let twice = twice.map(|v| View { id: format!("{}-2", v.id), ..v });
        [("calm", calm(), 4), ("busy", busy(), 6), ("overfull", twice.chain(busy()).collect(), 24)]
    }

    pub fn model(conf: PanelConf, addons: Vec<View>, trays: usize) -> Model {
        let mut m = crate::quick::tests_model();
        (m.clock, m.date) = ("22:34".into(), "Wed 23 Dec".into());
        (m.conf, m.addons) = (conf, addons);
        m.pinned = ["mail", "files", "music", "photos", "maps", "notes"].map(String::from).to_vec();
        *m.apps = m.pinned.iter().map(|id| crate::apps::App { id: id.clone(), name: id.clone(), ..Default::default() }).collect();
        m.proton_vpn = true;
        m.status = Status {
            desktops: (1..=4).map(|i| Desktop { id: i.to_string(), ..Default::default() }).collect(),
            net: Net::Wifi(80),
            bt: Bt::On,
            vpn: vpn::Vpn::On(vpn::country("CH#1")),
            ..Default::default()
        };
        *m.tray = (0..trays)
            .map(|i| {
                let mut dot = Pixmap::new(24, 24).unwrap();
                paint::fill_rounded(&mut dot, 2.0, 2.0, 20.0, 20.0, 6.0, (60 + 20 * (i % 8) as u8, 140, 200, 255));
                TrayItem {
                    key: format!(":1.{i}/StatusNotifierItem"),
                    bus: format!(":1.{i}"),
                    path: "/StatusNotifierItem".into(),
                    id: format!("app{i}"),
                    title: format!("App {i}"),
                    icon_name: String::new(),
                    theme_path: String::new(),
                    own: vec![],
                    pixmap: Some(dot),
                    status: "Active".into(),
                    menu_path: String::new(),
                }
            })
            .collect();
        for id in [1, 2] {
            m.notifs.add(crate::notify::Notif {
                id,
                app: format!("Mail {id}"),
                entry: String::new(),
                icon: String::new(),
                summary: "Letter".into(),
                body: String::new(),
                urgency: 1,
                time: 0,
                actions: vec![],
                link: String::new(),
                image: String::new(),
                sound: String::new(),
                asks: None,
                from: None,
                reply: String::new(),
            });
        }
        m
    }

    /// What is wrong with the click areas of a bar: one past its end, one over another, an arrow too small for a finger, a thing that
    /// is neither on the bar nor in its list.
    pub fn faults(m: &Model, hits: &[Hit], fold: &Plan, pix: &Pixmap, everything: &[Action]) -> Vec<String> {
        let over = |a: Rect, b: Rect| a.0 + 0.01 < b.0 + b.2 && b.0 + 0.01 < a.0 + a.2 && a.1 + 0.01 < b.1 + b.3 && b.1 + 0.01 < a.1 + a.3;
        let mut bad = vec![];
        for (i, Hit { rect: r, action }) in hits.iter().enumerate() {
            if r.0 < -0.01 || r.1 < -0.01 || r.0 + r.2 > pix.width() as f32 + 0.01 || r.1 + r.3 > pix.height() as f32 + 0.01 {
                bad.push(format!("{action:?} is not on the surface: {r:?}"));
            }
            for b in &hits[i + 1..] {
                // the status button's battery is a part of it
                let part = matches!((action, &b.action), (Action::QuickBattery(_), Action::QuickSettings));
                if !part && over(*r, b.rect) {
                    bad.push(format!("{action:?} and {:?} are on the same place", b.action));
                }
            }
            if *action == Action::Fold && r.2.min(r.3) < 24.0 * paint::zoom(&m.conf) - 0.01 {
                bad.push(format!("the arrow is only {} x {} pixels", r.2, r.3));
            }
        }
        let rows = crate::foldlist::rows(fold.folded(), m);
        if hits.iter().any(|h| h.action == Action::Fold) == rows.is_empty() {
            bad.push(format!("{} things are folded, and the arrow does not say so", rows.len()));
        }
        for a in everything {
            let n = hits.iter().filter(|h| h.action == *a).count() + rows.iter().filter(|r| r.act == *a).count();
            if n != 1 {
                bad.push(format!("{a:?} is there {n} times"));
            }
        }
        bad
    }

    /// What can be clicked at the clock's end of the bar, on it or in the list.
    fn everything(m: &Model) -> Vec<Action> {
        let mut v = vec![Action::Clock, Action::Notifications, Action::Bluetooth, Action::Vpn, Action::Network];
        v.extend((0..m.addons.len()).map(Action::Addon));
        v.extend(m.tray.iter().map(|t| Action::Tray(t.key.clone())));
        v
    }

    fn draw(m: &Model, w: u32, slim: bool, fonts: &Fonts, icons: &mut Icons, fold: &mut Fold) -> (Pixmap, Vec<Hit>) {
        let mut pix = Pixmap::new(w, shell::bar_h(&m.conf)).unwrap();
        let hits = shell::paint_bar(&mut pix, paint::zoom(&m.conf), slim, m, fonts, icons, None, fold);
        (pix, hits)
    }

    fn conf(text_scale: u16) -> PanelConf {
        PanelConf { text_scale, ..PanelConf::default() }
    }

    /// What only the eye sees: which pill is under the pointer, and how far a limit is used. Ten unread notifications are "9+".
    #[test]
    fn a_pill_shows_the_pointer_and_its_ring() {
        assert_eq!([count(1), count(9), count(10), count(99)], ["1", "9", "9+", "9+"]);
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut bar = |ring: u8, hover: Option<usize>| {
            let m = model(conf(100), vec![addon("agents", "Agents", &format!(r#"{{"text":"2d","ring":{ring}}}"#), "")], 0);
            let mut pix = Pixmap::new(1920, shell::bar_h(&m.conf)).unwrap();
            let hits = shell::paint_bar(&mut pix, 1.0, false, &m, &fonts, &mut icons, hover, &mut Fold::default());
            (pix, hits)
        };
        // the columns in which two bars differ, as the pills they belong to (a pill's soft edge reaches into the next pixel)
        let differ = |a: &Pixmap, b: &Pixmap, hits: &[Hit]| {
            let at = |i: usize| (i as u32 % a.width()) as f32 + 0.5;
            let columns = a.pixels().iter().zip(b.pixels()).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| at(i));
            let pill = |x: f32| hits.iter().position(|h| h.rect.0 - 1.0 < x && x < h.rect.0 + h.rect.2 + 1.0);
            columns.map(pill).collect::<std::collections::HashSet<_>>()
        };
        let (plain, hits) = bar(10, None);
        let limit = hits.iter().position(|h| h.action == Action::Addon(0));
        assert!(limit.is_some());
        assert_eq!(differ(&plain, &bar(10, limit).0, &hits), [limit].into(), "the pill under the pointer is lit, and no other");
        assert_eq!(differ(&plain, &bar(90, None).0, &hits), [limit].into(), "the ring is as long as the limit is used");
    }

    /// YGG-585: the add-ons, Bluetooth and the network were drawn on under the notch, which took their clicks, the red sign of a shared
    /// screen among them.
    #[test]
    fn nothing_on_the_bar_is_under_the_notch_or_over_another() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut bad = vec![];
        for (name, addons, trays) in sets() {
            for text in TEXT_SIZES {
                let m = model(conf(text), addons.clone(), trays);
                for w in [800, 1024, 1280, 1366, 1536, 1920, 2560, 3440, 3840] {
                    let mut fold = Fold::default();
                    let (pix, hits) = draw(&m, w, false, &fonts, &mut icons, &mut fold);
                    let mut all = everything(&m);
                    all.extend([Action::Logo, Action::Notch]);
                    let found = faults(&m, &hits, &fold.end, &pix, &all);
                    bad.extend(found.into_iter().map(|f| format!("{name}, {w} px at {text} %: {f}")));
                    let n = |of: fn(&Action) -> bool| hits.iter().filter(|h| of(&h.action)).count();
                    let desktops = n(|a| matches!(a, Action::Workspace(_) | Action::NewWorkspace));
                    if (desktops, n(|a| *a == Action::Desktops)) != (5, 0) && (desktops, n(|a| *a == Action::Desktops)) != (0, 1) {
                        bad.push(format!("{name}, {w} px at {text} %: {desktops} desktops"));
                    }
                    let sign = m.addons.iter().position(|a| signs::of(&a.id).is_some());
                    if sign.is_some_and(|i| !hits.iter().any(|h| h.action == Action::Addon(i))) {
                        bad.push(format!("{name}, {w} px at {text} %: the sign is not on the bar"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} faults, the first: {}", bad.len(), bad[0]);
    }

    /// The battery's room was counted twice: tray icons went behind the arrow though there was room for them.
    #[test]
    fn with_just_the_room_it_needs_everything_is_on_the_bar() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let m = model(conf(100), calm(), 4);
        let mut wide = Fold::default();
        draw(&m, 3840, false, &fonts, &mut icons, &mut wide);
        let just = (2.0 * (wide.end.used + 2.0 * END) + shell::NOTCH_W).ceil() as u32;
        let mut folded = |w: u32| {
            let mut fold = Fold::default();
            draw(&m, w, false, &fonts, &mut icons, &mut fold);
            fold.end.folded().cloned().collect::<Vec<_>>()
        };
        assert_eq!(folded(just), [], "{just} px");
        let less = folded(just - 4);
        assert!(!less.is_empty() && less.iter().all(|w| matches!(w, Which::Tray(_))), "tray icons are the first to go: {less:?}");
    }

    /// From the screen's edge inwards, as ever: the clock, the battery, the unread count, the tray (eight at most, none that its app hides
    /// or an add-on stands in for), the arrow, the add-ons with the last nearest to it, Bluetooth, Proton VPN and the network.
    #[test]
    fn everything_stands_where_it_always_stood() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model(conf(100), calm(), 11);
        m.tray[1].status = "Passive".into();
        m.addons[0].tray = vec!["app2".into()];
        let mut fold = Fold::default();
        let (_, hits) = draw(&m, 3840, false, &fonts, &mut icons, &mut fold);
        let tray = |i: usize| Action::Tray(m.tray[i].key.clone());
        let mut want = vec![Action::Clock, Action::Addon(5), Action::Notifications];
        want.extend([0, 3, 4, 5, 6, 7, 8, 9].map(tray));
        want.push(Action::Fold);
        want.extend([4, 3, 2, 1, 0].map(Action::Addon));
        want.extend([Action::Bluetooth, Action::Vpn, Action::Network]);
        let right: Vec<Action> = hits.into_iter().filter(|h| h.rect.0 > 2000.0).map(|h| h.action).collect();
        assert_eq!(right, want);
        let behind = crate::foldlist::rows(fold.end.folded(), &m);
        assert_eq!(behind.into_iter().map(|r| r.act).collect::<Vec<_>>(), [tray(10), tray(1)]);
    }

    /// Proton VPN on the bar and the taskbar: the country only while it is connected, its icon alone where there is no room, and
    /// nothing at all without the app.
    #[test]
    fn proton_vpn_is_there_with_its_app_and_says_the_country_once_connected() {
        use yggdrasil_conf::TaskbarEdge;
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model(conf(100), vec![], 0);
        let mut wide = |m: &Model, edge: Option<TaskbarEdge>| {
            let (w, h) = if edge.is_some_and(TaskbarEdge::vertical) { (crate::taskbar::thickness(&m.conf), 900) } else { (1920, 48) };
            let mut pix = Pixmap::new(w, h).unwrap();
            let hits = match edge {
                Some(edge) => crate::taskbar::paint(&mut pix, 1.0, m, edge, &fonts, &mut icons, None, &mut Plan::default()),
                None => draw(m, w, false, &fonts, &mut icons, &mut Fold::default()).1,
            };
            hits.iter().find(|h| h.action == Action::Vpn).map(|h| if edge.is_some_and(TaskbarEdge::vertical) { h.rect.3 } else { h.rect.2 })
        };
        for edge in [None, Some(TaskbarEdge::Bottom), Some(TaskbarEdge::Left)] {
            m.status.vpn = vpn::Vpn::Off;
            let off = wide(&m, edge).unwrap();
            m.status.vpn = vpn::Vpn::Wait;
            assert_eq!(wide(&m, edge), Some(off), "{edge:?}");
            m.status.vpn = vpn::Vpn::On(vpn::country("CH#1"));
            assert_eq!(wide(&m, edge).unwrap() > off, edge != Some(TaskbarEdge::Left), "{edge:?}: a side taskbar has the icon alone");
            m.proton_vpn = false;
            assert_eq!(wide(&m, edge), None, "{edge:?}");
            m.proton_vpn = true;
        }
        // drawn again for each state that looks different
        let key = |m: &Model| {
            let mut k = Key::new();
            super::key(&mut k, m);
            k.done()
        };
        let on = key(&m);
        m.status.vpn = vpn::Vpn::Off;
        assert_ne!(key(&m), on);
    }

    /// An add-on whose icon the pack does not have has nothing to show without its text: it goes behind the arrow, never small.
    #[test]
    fn an_add_on_without_a_picture_does_not_get_small() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let bare = |id: &str| View { icon: "no-such-icon".into(), ..addon(id, id, r#"{"text":"quite a long text"}"#, "") };
        let m = model(conf(100), ["a", "b", "c", "d", "e"].map(bare).to_vec(), 0);
        for w in (800..1500).step_by(20) {
            let mut fold = Fold::default();
            draw(&m, w, false, &fonts, &mut icons, &mut fold);
            assert!(fold.end.slots.iter().all(|s| s.show != Show::Small || !matches!(s.which, Which::Addon(_))), "{w} px");
        }
    }

    /// Where everything is but the notch.
    fn places(hits: Vec<Hit>) -> Vec<(Action, Rect)> {
        let notch = |h: &Hit| matches!(h.action, Action::Notch | Action::NotchSection(_));
        hits.into_iter().filter(|h| !notch(h)).map(|h| (h.action, h.rect)).collect()
    }

    #[test]
    fn fylgja_opens_without_moving_a_pill() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for (name, addons, trays) in sets() {
            for w in [1280, 1920, 3440] {
                let mut m = model(conf(100), addons.clone(), trays);
                let mut fold = Fold::default();
                let (_, closed) = draw(&m, w, false, &fonts, &mut icons, &mut fold);
                (m.notch_open, m.notch_w, m.notch_tab) = (true, 620.0, Some(0));
                let (_, open) = draw(&m, w, false, &fonts, &mut icons, &mut fold);
                assert_eq!(places(closed), places(open), "{name}, {w} px");
            }
        }
    }

    /// A timer that runs is measured by its widest digits, and stays as long as it was when a digit goes: with the real font nothing on
    /// the bar moves until it is over.
    #[test]
    fn a_countdown_moves_nothing_on_the_bar() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model(conf(100), busy(), 6);
        let timer = m.addons.iter_mut().find(|a| a.id == "timer").unwrap();
        timer.until = Some(3601);
        for w in (1280..=3440).step_by(120) {
            let mut fold = Fold::default();
            let mut first = None;
            for left in [3601, 3600, 3599, 3591, 3542, 3541, 3540, 601, 600, 599, 71, 60, 59, 11, 10, 9, 1, 0] {
                m.now_secs = 3601 - left;
                let now = places(draw(&m, w, false, &fonts, &mut icons, &mut fold).1);
                assert_eq!(first.get_or_insert_with(|| now.clone()), &now, "{w} px, {left} s left");
            }
        }
    }

    /// How many pixels of a place on the bar have this colour.
    fn count_of(pix: &Pixmap, r: Rect, c: Rgba) -> usize {
        let near = |a: u8, b: u8| a.abs_diff(b) < 24;
        let at = |x: u32, y: u32| pix.pixel(x, y).is_some_and(|p| near(p.red(), c.0) && near(p.green(), c.1) && near(p.blue(), c.2));
        let (xs, ys) = (r.0 as u32..(r.0 + r.2) as u32, r.1 as u32..(r.1 + r.3) as u32);
        ys.map(|y| xs.clone().filter(|&x| at(x, y)).count()).sum()
    }

    /// The red screen of a shared screen is the panel's own picture: an icon pack without it, or with an empty one, takes nothing away.
    #[test]
    fn a_sign_is_drawn_whatever_the_icon_pack() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for (text, w) in [(100, 1920), (100, 1280), (175, 1024), (175, 800)] {
            let m = model(conf(text), vec![sharing()], 0);
            let (pix, hits) = draw(&m, w, false, &fonts, &mut icons, &mut Fold::default());
            let r = hits.iter().find(|h| h.action == Action::Addon(0)).unwrap().rect;
            let s = paint::zoom(&m.conf);
            // in full its icon stands before the word, small it is in the middle
            let from = if r.2 > 40.0 * s { r.0 + PAD * s } else { r.0 + (r.2 - ICON * s) / 2.0 };
            let red = count_of(&pix, (from, 0.0, ICON * s, r.3), Level::Alert.colour(m_ink(&m), m.dark));
            assert!(red > 20, "{w} px at {text} %: {red} red pixels in its icon");
        }
    }

    fn m_ink(m: &Model) -> Rgba {
        shell::look(m.conf.bar_color, m.conf.bar_opacity, m.dark).text
    }

    /// The arrow's dot has the colour of the worst that is behind it, and there is none when nothing there asks for attention.
    #[test]
    fn the_arrow_has_a_dot_for_what_asks_for_attention() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let states = |s: [&str; 2]| {
            s.iter().zip(["a", "b"]).map(|(s, id)| addon(id, id, &format!(r#"{{"text":"x","state":"{s}"}}"#), "")).collect::<Vec<_>>()
        };
        for (behind, dot) in [(["ok", "ok"], None), (["warn", "ok"], Some(Level::Warn)), (["warn", "alert"], Some(Level::Alert))] {
            let m = model(conf(175), states(behind), 1);
            let mut fold = Fold::default();
            let (pix, hits) = draw(&m, 800, false, &fonts, &mut icons, &mut fold);
            assert!(["a", "b"].iter().all(|id| fold.end.folded().any(|w| *w == Which::Addon(id.to_string()))), "there is no room for them");
            let r = hits.iter().find(|h| h.action == Action::Fold).unwrap().rect;
            for level in [Level::Warn, Level::Alert] {
                let n = count_of(&pix, r, level.colour(m_ink(&m), m.dark));
                assert_eq!(n > 20, dot == Some(level), "{behind:?}: {n} pixels in the colour of {level:?}");
            }
        }
    }

    /// The bar of a tiling screen has the app's name, the clock and, at its right end, the signs: nothing of the rest.
    #[test]
    fn the_slim_bar_shows_the_signs_at_its_right_end() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for (name, addons, trays) in sets() {
            for text in TEXT_SIZES {
                for w in [800, 1280, 1920, 3440] {
                    let m = model(conf(text), addons.clone(), trays);
                    let (pix, hits) = draw(&m, w, true, &fonts, &mut icons, &mut Fold::default());
                    let sign = m.addons.iter().position(|a| signs::of(&a.id).is_some());
                    let want: Vec<Action> = std::iter::once(Action::Clock).chain(sign.map(Action::Addon)).collect();
                    let what = format!("{name}, {w} px at {text} %");
                    assert_eq!(hits.iter().map(|h| h.action.clone()).collect::<Vec<_>>(), want, "{what}");
                    assert_eq!(faults(&m, &hits, &Plan::default(), &pix, &want), [""; 0], "{what}");
                    if let Some(h) = hits.get(1) {
                        let end = h.rect.0 + h.rect.2;
                        assert!((end - (w as f32 - END * paint::zoom(&m.conf))).abs() < 0.5, "{what}: it ends at {end}");
                    }
                }
            }
        }
    }

    /// With no room for all the desktops there is the one that is shown, and the start button beside it.
    #[test]
    fn the_desktops_shrink_to_the_one_that_is_shown() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut left = |text: u16, w: u32| {
            let m = model(conf(text), vec![], 0);
            let (_, hits) = draw(&m, w, false, &fonts, &mut icons, &mut Fold::default());
            let on_left = |h: &Hit| h.rect.0 < w as f32 / 2.0 && h.action != Action::Notch;
            hits.into_iter().filter(on_left).map(|h| h.action).collect::<Vec<_>>()
        };
        let all =
            [Action::Logo, Action::Workspace(0), Action::Workspace(1), Action::Workspace(2), Action::Workspace(3), Action::NewWorkspace];
        assert_eq!(left(100, 1280), all);
        assert_eq!(left(175, 800), [Action::Logo, Action::Desktops]);
    }

    /// Writes every set at a few sizes into the folder that BAR_PNG_DIR names, to look at them.
    #[test]
    fn the_bars_can_be_looked_at() {
        let (Some(dir), Some(fonts)) = (std::env::var_os("BAR_PNG_DIR"), Fonts::load()) else { return };
        let mut icons = Icons::new();
        let save = |pix: Pixmap, what: &str, m: &Model, w: u32, name: &str| {
            let look = if m.dark { "dark" } else { "light" };
            let file = format!("{what}-{w}-{}-{look}-{name}.png", m.conf.text_scale);
            pix.save_png(std::path::Path::new(&dir).join(file)).unwrap();
        };
        let states = [("off", vpn::Vpn::Off), ("waits", vpn::Vpn::Wait), ("on", vpn::Vpn::On(vpn::country("CH-US#1")))];
        for (state, vpn) in states {
            for dark in [true, false] {
                let mut m = model(conf(100), calm(), 2);
                (m.status.vpn, m.dark) = (vpn, dark);
                let name = format!("vpn-{state}");
                save(draw(&m, 1920, false, &fonts, &mut icons, &mut Fold::default()).0, "bar", &m, 1920, &name);
                save(draw(&m, 1024, false, &fonts, &mut icons, &mut Fold::default()).0, "bar", &m, 1024, &name);
                for edge in [yggdrasil_conf::TaskbarEdge::Bottom, yggdrasil_conf::TaskbarEdge::Left] {
                    let thick = crate::taskbar::thickness(&m.conf);
                    let (w, h) = if edge.vertical() { (thick, 900) } else { (1280, thick) };
                    let mut pix = Pixmap::new(w, h).unwrap();
                    crate::taskbar::paint(&mut pix, 1.0, &m, edge, &fonts, &mut icons, None, &mut Plan::default());
                    save(pix, "taskbar", &m, w, &name);
                }
            }
        }
        for (name, addons, trays) in sets() {
            for (text, dark) in [(100, true), (100, false), (150, true), (150, false)] {
                let mut m = model(conf(text), addons.clone(), trays);
                m.dark = dark;
                for w in [1280, 1366, 1920, 3440] {
                    save(draw(&m, w, false, &fonts, &mut icons, &mut Fold::default()).0, "bar", &m, w, name);
                    save(draw(&m, w, true, &fonts, &mut icons, &mut Fold::default()).0, "slim", &m, w, name);
                    let mut pix = Pixmap::new(w, crate::taskbar::thickness(&m.conf)).unwrap();
                    let edge = yggdrasil_conf::TaskbarEdge::Bottom;
                    crate::taskbar::paint(&mut pix, paint::zoom(&m.conf), &m, edge, &fonts, &mut icons, None, &mut Plan::default());
                    save(pix, "taskbar", &m, w, name);
                }
            }
        }
    }
}
