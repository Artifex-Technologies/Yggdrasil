//! What a screen reader hears of the cards that hang open: the calendar, an add-on's card, and Fylgja. Each is told whole, with the
//! values it shows as text and what can be pressed on it by name. The rest of the panel's tree is made in a11y.rs, and so are three
//! of Fylgja's parts, which are told whether or not their picture is there yet: the pictures of Wallpaper, the reminders of Today,
//! and Stats' button for Task Manager.

use std::collections::HashMap;

use accesskit::{Action as AkAction, Node, NodeId, Role, TreeUpdate};
use yggdrasil_conf::wallpapers;

use crate::a11y::{adjustable, hashed, id_of, ROOT};
use crate::addons::{Block, View};
use crate::calendar;
use crate::fylgja::{self, FAct, FHit, FyState, Slider, WallMenu};
use crate::notify::NAct;
use crate::shell::{Action, CardHit, Model, PowerAct, StartAct};

/// The open card, and what is on it that the model does not know.
pub enum Card<'a> {
    /// The calendar, this many months from the present one, with what can be pressed on the notifications under it (when they are there).
    Calendar(i32, Vec<NAct>),
    /// An add-on's card, by its index in `Model::addons`, and the field that is typed in, its id and what it holds, and what
    /// the keys have reached.
    Addon(usize, Option<&'a (String, String)>, Option<&'a CardHit>),
    Fylgja(&'a FyState, &'a [FHit]),
}

/// The nodes of one card as they are made.
struct Said<'a> {
    update: &'a mut TreeUpdate,
    table: &'a mut HashMap<u64, Action>,
    kids: Vec<NodeId>,
    /// Which card, for the ids.
    card: String,
}

impl Said<'_> {
    fn node(&mut self, id: NodeId, node: Node) {
        self.update.nodes.push((id, node));
        self.kids.push(id);
    }

    /// Something that is only read. `what` tells it from the card's others, whatever it says now.
    fn text(&mut self, what: &str, says: String) {
        let mut n = Node::new(Role::Label);
        n.set_value(says); // (a label's text is its value)
        self.node(hashed(&format!("{} text {what}", self.card)), n);
    }

    /// Something that can be pressed.
    fn press(&mut self, id: NodeId, role: Role, name: &str, about: &str, action: Action) {
        if self.table.contains_key(&id.0) {
            return;
        }
        let mut n = Node::new(role);
        n.set_label(name);
        if !about.is_empty() {
            n.set_description(about);
        }
        n.add_action(AkAction::Click);
        self.table.insert(id.0, action);
        self.node(id, n);
    }

    /// The group `id`, `name`d, gets these nodes: before those that it has already, when it is there.
    fn into_group(self, id: NodeId, role: Role, name: &str) {
        let Said { update, kids, .. } = self;
        if let Some((_, group)) = update.nodes.iter_mut().find(|(i, _)| *i == id) {
            let all: Vec<NodeId> = kids.into_iter().chain(group.children().iter().copied()).collect();
            group.set_children(all);
            return;
        }
        let mut group = Node::new(role);
        group.set_label(name);
        group.set_children(kids);
        update.nodes.push((id, group));
        if let Some((_, root)) = update.nodes.iter_mut().find(|(i, _)| *i == ROOT) {
            root.push_child(id);
        }
    }
}

/// Puts the open card into the tree. `today` and `stats`: the nodes of Fylgja's groups that the tree may have already.
pub fn say(update: &mut TreeUpdate, table: &mut HashMap<u64, Action>, m: &Model, card: &Card, (today, stats): (NodeId, NodeId)) {
    let name = match card {
        Card::Calendar(..) => "calendar".to_string(),
        Card::Addon(i, ..) => format!("add-on {}", m.addons.get(*i).map_or("", |a| &a.id)),
        Card::Fylgja(..) => "fylgja".into(),
    };
    let said = Said { update, table, kids: vec![], card: name };
    match card {
        Card::Calendar(offset, notes) => month(said, m, *offset, notes),
        Card::Addon(i, field, on) => {
            if let Some(a) = m.addons.get(*i) {
                addon(said, a, m.now_secs, *field, *on);
            }
        }
        Card::Fylgja(st, hits) => section(said, m, st, hits, (today, stats)),
    }
}

fn month(mut said: Said, m: &Model, offset: i32, notes: &[NAct]) {
    let (ty, tm, td) = m.today;
    let (y, mo) = calendar::shift_month(ty, tm, offset);
    let name = format!("{} {y}", calendar::MONTHS[(mo - 1) as usize]);
    said.text("today", format!("Today is {}", calendar::full_date(ty, tm, td, false)));
    for (by, label) in [(-1, "Previous month"), (1, "Next month")] {
        said.press(id_of(&Action::Month(by)), Role::Button, label, "", Action::Month(by));
    }
    if offset != 0 {
        said.press(id_of(&Action::Month(0)), Role::Button, "Back to this month", "", Action::Month(0));
    }
    let days: Vec<NodeId> = (1..=calendar::days_in_month(y, mo))
        .map(|d| {
            let mut n = Node::new(Role::ListItem);
            let today = if (y, mo, d) == m.today { ", today" } else { "" };
            n.set_label(format!("{}{today}", calendar::day_title(y, mo, d)));
            let id = hashed(&format!("calendar day {d}"));
            said.update.nodes.push((id, n));
            id
        })
        .collect();
    let mut list = Node::new(Role::List);
    list.set_label(name);
    list.set_children(days);
    said.node(hashed("calendar month"), list);
    for a in notes {
        notification(&mut said, m, a);
    }
    said.into_group(hashed("calendar"), Role::Dialog, "Calendar");
}

/// What stands round the notifications in a list. (The notifications themselves are in "Kept notifications", with their buttons.)
fn notification(said: &mut Said, m: &Model, a: &NAct) {
    if !matches!(a, NAct::ToggleDnd | NAct::Focus | NAct::MoveFocus(_) | NAct::ClearAll | NAct::ClearGroup(_) | NAct::Toggle(_)) {
        return;
    }
    // (the notification centre's words: its rows of a group are its own, here the group opens and folds)
    let words = match a {
        NAct::Toggle(key) => m.notifs.groups().into_iter().find(|g| &g.key == key).map(|g| {
            let n = g.items.len();
            (format!("{}, {n} notification{}", g.name, if n == 1 { "" } else { "s" }), "Expands or collapses the group".to_string())
        }),
        a => crate::centre::reader_words(&crate::centre::CAct::N(a.clone()), m, m.now_secs.max(0) as u64),
    };
    if let Some((name, about)) = words {
        let action = Action::Quick(FAct::Notif(a.clone()));
        said.press(id_of(&action), Role::Button, &name, &about, action);
    }
}

fn joined(parts: &[&str]) -> String {
    parts.iter().copied().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", ")
}

fn addon(mut said: Said, a: &View, now: i64, typed: Option<&(String, String)>, on: Option<&CardHit>) {
    // a card's button is told by its place and its name: when the add-on puts another one there, a reader's click on the one that
    // was read finds nothing
    let mut place = 0;
    let mut press = |said: &mut Said, role: Role, name: &str, about: &str, hit: CardHit| {
        place += 1;
        let id = hashed(&format!("{} {place} {name} {hit:?}", said.card));
        // the reader follows the keys
        if on == Some(&hit) {
            said.update.focus = id;
        }
        said.press(id, role, name, about, Action::Card(hit));
        id
    };
    let chosen = a.tab.min(a.tabs.len().saturating_sub(1));
    for (i, t) in a.tabs.iter().enumerate() {
        let id = press(&mut said, Role::Tab, &t.label, "", CardHit::Tab(i));
        if let Some((_, n)) = said.update.nodes.iter_mut().find(|(j, _)| *j == id) {
            n.set_selected(i == chosen);
        }
    }
    let (lines, blocks) = a.face();
    for (i, l) in lines.iter().enumerate() {
        let percent = l.percent.filter(|_| !l.value.contains('%')).map(|p| format!("{p:.0}%")).unwrap_or_default();
        if l.more.is_empty() {
            said.text(&format!("line {i}"), joined(&[&l.title, &l.value, &percent, &l.note]));
            continue;
        }
        let rows = a.rows(l);
        let id = press(&mut said, Role::Button, &joined(&[&l.title, &l.value, &percent]), &l.note, CardHit::Fold(l.title.clone()));
        if let Some((_, n)) = said.update.nodes.iter_mut().find(|(j, _)| *j == id) {
            n.set_expanded(!rows.is_empty());
        }
        for (r, row) in rows.iter().enumerate() {
            said.text(&format!("line {i} row {r}"), joined(&[&row.title, &row.value]));
        }
    }
    for (i, b) in blocks.into_iter().enumerate() {
        let what = format!("block {i}");
        match b {
            Block::Big { text, caption, .. } => said.text(&what, joined(&[&a.calm(text, now), caption])),
            Block::Section(label) => said.text(&what, label.clone()),
            Block::Text { text, .. } => said.text(&what, text.clone()),
            Block::Buttons { items, .. } => {
                for it in items.iter().filter(|it| !it.id.is_empty()) {
                    press(&mut said, Role::Button, &it.label, "", CardHit::Press { id: it.id.clone(), close: it.close });
                }
            }
            Block::Stepper { label, value, minus, plus } => {
                said.text(&what, joined(&[label, value]));
                for (id, name) in [(minus, "Less"), (plus, "More")] {
                    if !id.is_empty() {
                        press(&mut said, Role::Button, &format!("{name}, {label}"), value, CardHit::Press { id: id.clone(), close: false });
                    }
                }
            }
            Block::Field { id, hint, value, .. } => {
                if id.is_empty() {
                    continue;
                }
                let name = if hint.is_empty() { "Text" } else { hint };
                let node = press(&mut said, Role::TextInput, name, "", CardHit::Field(id.clone()));
                let here = typed.filter(|(f, _)| f == id);
                if let Some((_, n)) = said.update.nodes.iter_mut().find(|(j, _)| *j == node) {
                    n.set_value(here.map_or(value.as_str(), |(_, t)| t.as_str()));
                }
                // and the typing
                if here.is_some() && on.is_none() {
                    said.update.focus = node;
                }
            }
            Block::List(rows) => {
                for (r, row) in rows.iter().enumerate() {
                    let name = joined(&[&row.title, &row.value, if row.on { "on" } else { "" }]);
                    if row.id.is_empty() {
                        said.text(&format!("{what} row {r}"), joined(&[&name, &row.note]));
                    } else {
                        press(&mut said, Role::Button, &name, &row.note, CardHit::Press { id: row.id.clone(), close: row.close });
                    }
                }
            }
        }
    }
    if !a.help.is_empty() {
        said.text("help", a.help.clone());
    }
    if a.settings.is_some() {
        press(&mut said, Role::Button, "Settings", "Opens its settings", CardHit::Settings);
    }
    let id = hashed(&said.card);
    said.into_group(id, Role::Dialog, a.card_title());
}

fn section(mut said: Said, m: &Model, st: &FyState, hits: &[FHit], (today, stats): (NodeId, NodeId)) {
    let d = &m.fylgja;
    if !st.open {
        if let Some(md) = &d.media {
            let title = if md.title.is_empty() { "Playing" } else { &md.title };
            said.text("playing", joined(&[title, &md.artist]));
        }
    } else if st.section == fylgja::TODAY {
        let (y, mo, day) = m.today;
        said.text("date", calendar::full_date(y, mo, day, false));
        let open = m.wins.iter().filter(|w| w.listed()).count();
        said.text("windows", format!("{open} window{} open", if open == 1 { "" } else { "s" }));
    } else if st.section == fylgja::STATS {
        for (what, says) in crate::stats::reader_lines(m) {
            said.text(what, says);
        }
    }
    // left to right, line by line; what is behind an open drop-down is left out as a click cannot reach it either
    let mut hits: Vec<&FHit> = hits.iter().collect();
    hits.sort_by(|a, b| (a.rect.1, a.rect.0).partial_cmp(&(b.rect.1, b.rect.0)).unwrap_or(std::cmp::Ordering::Equal));
    for h in hits {
        if let FAct::Notif(a) = &h.act {
            notification(&mut said, m, a);
            continue;
        }
        // (told already: Today's and Wallpaper's lists, Task Manager's button)
        if matches!(h.act, FAct::Remind(_) | FAct::Wall(_) | FAct::TaskManager) {
            continue;
        }
        let Some((name, about)) = words(&h.act, m, st) else { continue };
        let action = Action::Quick(h.act.clone());
        let id = id_of(&action);
        if let FAct::Slide(who) = &h.act {
            let Some(level) = crate::quick::level(m, who).filter(|_| !said.table.contains_key(&id.0)) else { continue };
            let mut n = adjustable(level);
            n.set_label(name);
            said.table.insert(id.0, action);
            said.node(id, n);
        } else {
            said.press(id, Role::Button, &name, &about, action);
        }
    }
    let (id, name) = match st.section {
        _ if !st.open => (hashed("fylgja card"), "Now playing".to_string()),
        fylgja::TODAY => (today, "Fylgja, Today".into()),
        fylgja::STATS => (stats, "Fylgja, Stats".into()),
        // (its pictures are a list of their own, by the section's name)
        fylgja::WALLPAPER => (hashed("fylgja card"), "Fylgja, Slideshow and folders".into()),
        i => (hashed("fylgja card"), format!("Fylgja, {}", fylgja::SECTIONS.get(i).copied().unwrap_or("section"))),
    };
    if !said.kids.is_empty() {
        said.into_group(id, Role::Group, &name);
    }
}

/// What a reader hears of something in Fylgja: its name with its state, and what a press does. None: nothing of its own (a press
/// beside an open drop-down only closes it).
fn words(a: &FAct, m: &Model, st: &FyState) -> Option<(String, String)> {
    let d = &m.fylgja;
    let on = |b: bool| if b { "on" } else { "off" };
    let shows = |open: bool| if open { "Hides them" } else { "Shows them" }.to_string();
    let plain = |name: &str| (name.to_string(), String::new());
    Some(match a {
        FAct::Expand => ("Open Fylgja".into(), String::new()),
        FAct::WifiMore => ("Wi-Fi settings".into(), "Opens Settings".into()),
        FAct::BtMore => ("Bluetooth settings".into(), "Opens Settings".into()),
        FAct::Picker => ("Sound outputs".into(), shows(st.picker)),
        FAct::Mixer => ("Volume of each app".into(), shows(st.mixer)),
        FAct::NightMore => ("Night light temperature".into(), if st.night { "Hides it" } else { "Shows it" }.into()),
        FAct::NightSettings => ("Night light settings".into(), "Opens Settings".into()),
        FAct::Slide(Slider::Night) => (format!("Night light temperature, {} kelvin", d.night.temp), String::new()),
        FAct::Slideshow => (format!("Slideshow, {}", on(d.wall_conf.slideshow)), String::new()),
        FAct::WallMenu(WallMenu::Every) => {
            (format!("Next picture: {}", wallpapers::every_label(d.wall_conf.every)), shows(st.wall_menu == Some(WallMenu::Every)))
        }
        FAct::WallMenu(WallMenu::Folders) => ("Folders".into(), shows(st.wall_menu == Some(WallMenu::Folders))),
        FAct::WallPage(by) => {
            let pages = d.walls.len().div_ceil(fylgja::WALL_PAGE).max(1);
            let at = format!("Page {} of {pages}", d.wall_page.min(pages - 1) + 1);
            (if *by < 0 { "Previous pictures" } else { "Next pictures" }.into(), at)
        }
        FAct::Every(minutes) => {
            let now = if *minutes == d.wall_conf.every { ", chosen" } else { "" };
            (format!("{}{now}", wallpapers::every_label(*minutes)), String::new())
        }
        FAct::AddFolder => plain("Add a folder"),
        FAct::RemoveFolder(f) => (format!("Remove {}", wallpapers::folder_label(f)), "The pictures aren't deleted".into()),
        FAct::InSlideshow(f) => {
            let name = f.as_deref().map_or("Built-in pictures".into(), wallpapers::folder_label);
            (format!("{name} in the slideshow, {}", on(d.wall_conf.in_slideshow(f.as_deref()))), String::new())
        }
        FAct::TopToggle => {
            let (now, other) = if d.top_ram { ("memory", "processor") } else { ("processor", "memory") };
            (format!("Top apps by {now}"), format!("Shows top apps by {other}"))
        }
        FAct::SpeedTest => plain("Run speed test"),
        FAct::Start(StartAct::Power(act)) => plain(match act {
            PowerAct::Lock => "Lock",
            PowerAct::Sleep => "Sleep",
            PowerAct::Hibernate => "Hibernate",
            PowerAct::Logout => "Log out",
            PowerAct::Restart => "Restart",
            PowerAct::Shutdown => "Shut down",
        }),
        a => return crate::quick::reader_words(a, m),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::addons::{Button, Line, Row, Tab};

    /// What a reader finds of `card`: each node under its groups as "role name = value - description", and what a press on each does.
    fn told(m: &Model, card: &Card) -> (Vec<String>, HashMap<String, Action>, TreeUpdate) {
        let (mut update, mut table) = crate::a11y::tree(m, &[], None);
        let before: Vec<NodeId> = update.nodes.iter().map(|(i, _)| *i).collect();
        say(&mut update, &mut table, m, card, (NodeId(16), NodeId(11)));
        let mut ids: Vec<u64> = update.nodes.iter().map(|(i, _)| i.0).collect();
        ids.sort_unstable();
        assert!(ids.windows(2).all(|w| w[0] != w[1]), "every node once");
        let known = |i: &NodeId| update.nodes.iter().any(|(j, _)| i == j);
        assert!(update.nodes.iter().all(|(_, n)| n.children().iter().all(known)), "no child without its node");
        let (mut says, mut does) = (vec![], HashMap::new());
        for (id, n) in update.nodes.iter().filter(|(i, _)| !before.contains(i)) {
            let name = n.label().or(n.value()).unwrap_or_default().to_string();
            says.push(format!("{:?} {name}", n.role()));
            if n.supports_action(AkAction::Click) {
                does.insert(name, table[&id.0].clone());
            }
        }
        (says, does, update)
    }

    #[test]
    fn the_calendar_is_told_with_its_days() {
        let mut m = crate::quick::tests_model();
        m.today = (2026, 12, 30);
        let (says, does, _) = told(&m, &Card::Calendar(0, vec![]));
        for want in if yggdrasil_conf::dates::month_first() {
            ["Label Today is Wednesday, December 30, 2026", "ListItem Tuesday, December 1", "ListItem Wednesday, December 30, today"]
        } else {
            ["Label Today is Wednesday, 30 December 2026", "ListItem Tuesday, 1 December", "ListItem Wednesday, 30 December, today"]
        } {
            assert!(says.iter().any(|s| s == want), "{want}: {says:?}");
        }
        assert_eq!(says.iter().filter(|s| s.starts_with("ListItem")).count(), 31);
        assert!(says.contains(&"List December 2026".into()) && says.contains(&"Dialog Calendar".into()));
        assert_eq!((does.get("Next month"), does.get("Back to this month")), (Some(&Action::Month(1)), None));
        // another month: the way back, and no day of it is today
        let (says, does, _) = told(&m, &Card::Calendar(2, vec![NAct::ToggleDnd, NAct::Open(3)]));
        assert!(says.contains(&"List February 2027".into()) && !says.iter().any(|s| s.ends_with(", today")));
        assert_eq!(does.get("Back to this month"), Some(&Action::Month(0)));
        // under it, what stands round the notifications: they are told in their own list
        assert_eq!(does.get("Do not disturb, off"), Some(&Action::Quick(FAct::Notif(NAct::ToggleDnd))));
    }

    #[test]
    fn a_line_with_rows_is_a_button_that_opens_them() {
        let mut m = crate::quick::tests_model();
        let rain = r#"{"title":"Rain","value":"0 to 2 mm/h","note":"3 mm in all","more":[{"title":"13:00","value":"2 mm","percent":20}]}"#;
        m.addons = vec![crate::addons::parse("weather", "Weather", &format!(r#"{{"text":"1","lines":[{rain}]}}"#))];
        for open in [false, true] {
            m.addons[0].opened = open.then(|| "Rain".into());
            let (says, does, update) = told(&m, &Card::Addon(0, None, None));
            assert_eq!(does.get("Rain, 0 to 2 mm/h"), Some(&Action::Card(CardHit::Fold("Rain".into()))), "{says:?}");
            let button = update.nodes.iter().find(|(_, n)| n.label() == Some("Rain, 0 to 2 mm/h")).unwrap();
            assert_eq!((button.1.is_expanded(), button.1.description()), (Some(open), Some("3 mm in all")));
            assert_eq!(says.iter().any(|s| s == "Label 13:00, 2 mm"), open, "{says:?}");
        }
    }

    #[test]
    fn an_add_ons_card_is_told_with_its_values_and_controls() {
        let mut m = crate::quick::tests_model();
        m.now_secs = 1000;
        let press = |id: &str| CardHit::Press { id: id.into(), close: false };
        let button = |id: &str, label: &str| Button { id: id.into(), label: label.into(), ..Default::default() };
        m.addons = vec![View {
            id: "timer".into(),
            name: "Timer".into(),
            until: Some(1090),
            lines: vec![Line { title: "This week".into(), value: "3 h".into(), percent: Some(40.0), ..Default::default() }],
            tabs: vec![Tab { label: "Now".into(), ..Default::default() }, Tab { label: "Past".into(), ..Default::default() }],
            card: vec![
                Block::Big { text: "{countdown}".into(), caption: "Tea".into(), progress: None },
                Block::Buttons { items: vec![button("stop", "Stop"), button("stop", "Stop"), button("", "A sign")], columns: 2 },
                Block::Stepper { label: "Minutes".into(), value: "5".into(), minus: "less".into(), plus: "more".into() },
                Block::Field { id: "name".into(), hint: "Its name".into(), value: "Tea".into(), submit: String::new() },
                Block::List(vec![
                    Row { id: "bell".into(), title: "Bell".into(), on: true, ..Default::default() },
                    Row { title: "Only read".into(), note: "a note".into(), ..Default::default() },
                ]),
            ],
            help: "Counts down.".into(),
            settings: Some(vec!["true".into()]),
            ..Default::default()
        }];
        let (says, does, update) = told(&m, &Card::Addon(0, None, None));
        for want in [
            "Label This week, 3 h, 40%",
            "Label 2 minutes left, Tea",
            "Label Minutes, 5",
            "Label Only read, a note",
            "Label Counts down.",
            "Tab Past",
            "Dialog Timer",
        ] {
            assert!(says.iter().any(|s| s == want), "{want}: {says:?}");
        }
        assert!(!says.iter().any(|s| s.contains("A sign")), "a button that does nothing is none");
        for (name, act) in [
            ("Stop", press("stop")),
            ("Less, Minutes", press("less")),
            ("More, Minutes", press("more")),
            ("Bell, on", press("bell")),
            ("Its name", CardHit::Field("name".into())),
            ("Past", CardHit::Tab(1)),
            ("Settings", CardHit::Settings),
        ] {
            assert_eq!(does.get(name), Some(&Action::Card(act)), "{name}");
        }
        let field = |u: &TreeUpdate| {
            let (id, n) = u.nodes.iter().find(|(_, n)| n.role() == Role::TextInput).unwrap();
            (n.value().map(str::to_owned), u.focus == *id)
        };
        assert_eq!(field(&update), (Some("Tea".into()), false));
        // typed in: what stands there now, and the reader's focus
        let typed = ("name".to_string(), "Gre".to_string());
        assert_eq!(field(&told(&m, &Card::Addon(0, Some(&typed), None)).2), (Some("Gre".into()), true));
        // the keys went on from there, to the settings
        let (_, _, update) = told(&m, &Card::Addon(0, Some(&typed), Some(&CardHit::Settings)));
        let focus = update.nodes.iter().find(|(id, _)| *id == update.focus).unwrap();
        assert_eq!(focus.1.label(), Some("Settings"));
        // a card that went meanwhile
        assert!(told(&m, &Card::Addon(4, None, None)).0.is_empty());
    }

    /// Every part of Fylgja as it is drawn: whatever can be pressed there has a name, or is told elsewhere.
    #[test]
    fn everything_in_fylgja_has_a_name() {
        let Some(fonts) = crate::paint::Fonts::load() else { return };
        let mut m = crate::quick::tests_model();
        let d = &mut m.fylgja;
        d.snap.wifi = Some((true, "Example".into()));
        d.snap.bt = Some((true, String::new()));
        d.snap.master = Some((40, false));
        d.snap.sinks = vec![("one".into(), "Speakers".into()), ("two".into(), "Headphones".into())];
        d.snap.apps = vec![fylgja::AppVol { id: 7, name: "Player".into(), percent: 30 }];
        d.walls = (0..20).map(|i| std::path::PathBuf::from(format!("/none/{i}.png"))).collect::<Vec<_>>().into();
        d.wall_names = (0..20).map(|i| format!("Picture {i}")).collect();
        d.wall_conf.slideshow = true;
        d.wall_conf.folders = vec!["/none/Mine".into()];
        d.stats.ready = true;
        d.stats.cpu_percent = 12;
        d.task_manager = true;
        m.hibernate = true;
        let icons = &mut crate::paint::Icons::new();
        let mut names = vec![];
        for section in 0..fylgja::SECTIONS.len() {
            for (picker, mixer, night, wall_menu) in
                [(false, false, false, None), (true, true, false, Some(WallMenu::Every)), (false, false, true, Some(WallMenu::Folders))]
            {
                let st = FyState { section, open: true, picker, mixer, night, wall_menu, ..Default::default() };
                m.notch_tab = Some(section);
                let mut pix = resvg::tiny_skia::Pixmap::new(900, 700).unwrap();
                let now = crate::drawn::Moment::now();
                let (_, hits) = fylgja::paint(&mut pix, 1.0, &m, &st, 1.0, (-1.0, -1.0), &now, &fonts, icons);
                let elsewhere = |a: &FAct| {
                    matches!(
                        a,
                        FAct::Remind(_)
                            | FAct::Wall(_)
                            | FAct::TaskManager
                            | FAct::Notif(_)
                            | FAct::WallMenuClose
                            | FAct::PickerClose
                            | FAct::NightClose
                    )
                };
                for h in hits.iter().filter(|h| !elsewhere(&h.act)) {
                    assert!(words(&h.act, &m, &st).is_some_and(|(name, _)| !name.is_empty()), "{:?}", h.act);
                }
                names.extend(told(&m, &Card::Fylgja(&st, &hits)).0);
            }
        }
        for want in [
            "Button Wi-Fi, on, connected to Example",
            "Slider Volume, 40%",
            "Slider Player volume, 30%",
            "Button Headphones",
            "Button Slideshow, on",
            "Button Mine in the slideshow, on",
            "Button Remove Mine",
            "Button Hibernate",
            "Button Run speed test",
            "Group Fylgja, Power",
        ] {
            assert!(names.iter().any(|n| n == want), "{want}: {names:?}");
        }
        assert!(names.iter().any(|n| n.starts_with("Label Processor 12%")));
        assert!(names.iter().any(|n| n.starts_with("Slider Night light temperature")));
    }
}
