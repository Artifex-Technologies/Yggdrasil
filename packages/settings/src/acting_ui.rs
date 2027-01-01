//! Peripherals > Keyboard > Keys that act as another (input.conf's `key.N`, YGG-61): Caps Lock as Ctrl, a key that does nothing.
//! The key to change is pressed: the compositor tells which one it is (`next-keys plain`), whatever it is and whatever it
//! would do.

use std::collections::BTreeMap;

use eframe::egui::{self, RichText};
use yggdrasil_ui::smallwin;
use yggdrasil_wm::acting::{named, NAMED, NOTHING};
use yggdrasil_wm::nextkeys::{Heard, NextKeys};

use crate::theme::Palette;
use crate::{sys, ui};

const NOT_HEARD: &str = "The desktop did not say which key it was. Try again, after the next sign-in if it has just been updated";

type Acting = BTreeMap<u32, u32>;

#[derive(Default)]
pub struct State {
    ask: Option<Ask>,
    /// What keys type on the layout in use, for those whose name depends on it.
    types: BTreeMap<u32, String>,
    asked: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Key,
    Other,
}

/// The window in which a key is chosen, and what it is to act as.
#[derive(Default)]
struct Ask {
    key: Option<u32>,
    other: Option<u32>,
    /// Which of the two the next key pressed is.
    listens: Option<Which>,
    heard: Option<NextKeys>,
    failed: bool,
}

/// What was pressed in it.
enum Press {
    Other,
    Cancel,
    Change,
}

impl Ask {
    fn listen(&mut self, ctx: &egui::Context, which: Which) {
        (self.heard, self.listens, self.failed) = (None, Some(which), false);
        if crate::fixture::get().is_some() {
            return;
        }
        let wake = ctx.clone();
        match sys::desk().ok_or_else(String::new).and_then(|d| d.next_keys(true, move || wake.request_repaint())) {
            Ok(k) => self.heard = Some(k),
            Err(_) => (self.listens, self.failed) = (None, true),
        }
    }

    fn take(&mut self, h: Heard) {
        let which = self.listens.take();
        self.heard = None;
        match (h, which) {
            (Heard::Key(k), Some(Which::Key)) => self.key = Some(k),
            (Heard::Key(k), Some(Which::Other)) => self.other = Some(k),
            _ => self.failed = true,
        }
    }

    /// What is to be written, once both are there.
    fn done(&self) -> Option<(u32, u32)> {
        self.key.zip(self.other).filter(|(a, b)| a != b)
    }
}

/// `now` with one key changed; a key that acts as itself needs no line.
fn with(now: &Acting, key: u32, other: u32) -> Acting {
    let mut n = now.clone();
    n.remove(&key);
    if key != other {
        n.insert(key, other);
    }
    n
}

impl State {
    fn name(&self, key: u32) -> String {
        match named(key) {
            Some(n) => n.into(),
            None => self.types.get(&key).cloned().unwrap_or_else(|| format!("Key {key}")),
        }
    }

    /// Asks what these keys type, once for the same ones.
    fn learn(&mut self, keys: impl Iterator<Item = u32>) {
        let mut keys: Vec<u32> = keys.filter(|k| *k != NOTHING && named(*k).is_none()).collect();
        keys.sort();
        keys.dedup();
        if keys == self.asked {
            return;
        }
        let types = match crate::fixture::get() {
            Some(_) => None,
            None => sys::desk().and_then(|d| d.key_names(&keys)),
        };
        self.types = types.unwrap_or_default().into_iter().map(|(k, n)| (k, yggdrasil_conf::shortcuts::key_name(&n))).collect();
        self.asked = keys;
    }

    /// The group on the page. Some: how the keys are to be from now on.
    pub fn group(&mut self, ui: &mut egui::Ui, pal: &Palette, now: &Acting) -> Option<Acting> {
        let asked = self.ask.as_ref().map(|a| [a.key, a.other]).unwrap_or_default();
        self.learn(now.iter().flat_map(|(k, o)| [*k, *o]).chain(asked.into_iter().flatten()));
        let mut new = None;
        ui::group(ui, pal, Some("Keys that act as another"), |ui| {
            for (i, (key, other)) in now.iter().enumerate() {
                let name = self.name(*key);
                let does = if *other == NOTHING { "Does nothing".into() } else { format!("Acts as {}", self.name(*other)) };
                ui::row(ui, pal, i == 0, &name, Some(&does), |ui| {
                    let back = ui::quiet(ui, pal, "Change back");
                    back.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Change {name} back")));
                    if back.clicked() {
                        new = Some(with(now, *key, *key));
                    }
                });
            }
            let words = "Caps Lock as Ctrl, for instance, or a key that does nothing";
            ui::row(ui, pal, now.is_empty(), "Change a key", Some(words), |ui| {
                if ui::quiet(ui, pal, "Choose…").clicked() {
                    let mut a = Ask::default();
                    a.listen(ui.ctx(), Which::Key);
                    self.ask = Some(a);
                }
            });
        });
        self.question(ui.ctx(), pal, now).or(new)
    }

    fn question(&mut self, ctx: &egui::Context, pal: &Palette, now: &Acting) -> Option<Acting> {
        let mut ask = self.ask.take()?;
        if let Some(h) = ask.heard.as_ref().and_then(NextKeys::heard) {
            ask.take(h);
        }
        let (mut close, mut new) = (false, None);
        let escaped = ui::dialog("Change a key").width(420.0).show(ctx, |ui| {
            let listens = ask.listens;
            let shown = |which: Which, key: Option<u32>, none: &str| match key {
                _ if listens == Some(which) => "Press the key".to_string(),
                Some(NOTHING) => "Nothing".into(),
                Some(k) => self.name(k),
                None => none.into(),
            };
            ui.label("This key");
            if ui::press_keys(ui, pal, &shown(Which::Key, ask.key, "Press a key"), listens == Some(Which::Key), true).clicked() {
                ask.listen(ctx, Which::Key);
            }
            ui.add_space(4.0);
            ui.label("acts as");
            let text = shown(Which::Other, ask.other, "Choose or press a key");
            egui::ComboBox::from_id_salt("acts-as")
                .selected_text(&text)
                .width(ui.available_width().min(420.0))
                .height(320.0)
                .show_ui(ui, |ui| {
                    ui::long_names(ui);
                    ui.selectable_value(&mut ask.other, Some(NOTHING), "Nothing");
                    ui.separator();
                    for (k, name) in NAMED {
                        ui.selectable_value(&mut ask.other, Some(*k), *name);
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, format!("Acts as: {text}")));
            let words = match (ask.failed, listens) {
                (true, _) => NOT_HEARD,
                (_, Some(_)) => "Any key counts, Esc too, but most keyboards do not report Fn",
                _ => "In every program, on the lock screen and in shortcuts. The sign-in screen has the keys as they are",
            };
            ui.add(egui::Label::new(RichText::new(words).color(pal.dim)).wrap());
            let other = (listens != Some(Which::Other) && ask.key.is_some()).then(|| smallwin::aside("Press the other key", Press::Other));
            let change = smallwin::main("Change it", Press::Change).on(ask.done().is_some());
            match smallwin::answers(ui, pal, other.into_iter().chain([smallwin::quiet("Cancel", Press::Cancel), change])) {
                Some(Press::Other) => ask.listen(ctx, Which::Other),
                Some(Press::Change) => new = ask.done().map(|(key, other)| with(now, key, other)),
                Some(Press::Cancel) => close = true,
                None => {}
            }
        });
        // (while it listens Escape is a key as any other)
        close |= escaped && ask.listens.is_none();
        if !close && new.is_none() {
            self.ask = Some(ask);
        }
        new
    }

    /// For the size test: both keys chosen, with the longest names.
    #[cfg(test)]
    pub fn chosen(&mut self) {
        self.ask = Some(Ask { key: Some(228), other: Some(96), ..Ask::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_chosen_and_changed_back() {
        let mut a = Ask { listens: Some(Which::Key), ..Ask::default() };
        a.take(Heard::Key(58));
        assert_eq!((a.key, a.done()), (Some(58), None));
        a.listens = Some(Which::Other);
        a.take(Heard::Key(58));
        assert_eq!(a.done(), None, "a key is itself anyway");
        a.other = Some(29);
        assert_eq!(a.done(), Some((58, 29)));
        let one = with(&Acting::new(), 58, 29);
        assert_eq!(one, Acting::from([(58, 29)]));
        assert_eq!(with(&one, 58, NOTHING), Acting::from([(58, NOTHING)]), "one line for a key");
        assert!(with(&one, 58, 58).is_empty());
        a.listens = Some(Which::Key);
        a.take(Heard::Nothing);
        assert!(a.failed && a.key == Some(58), "what was chosen stays");
    }
}
