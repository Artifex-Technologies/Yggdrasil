//! Settings > Wi-Fi & network > a saved Wi-Fi network, below its Heimdall card: whether updates in the background wait on an
//! untrusted Wi-Fi network without a VPN (docs/GAME_TIME.md, "On an untrusted Wi-Fi network"). One switch for all such networks, on unless
//! switched off.
//!
//! - **Shown** only with Heimdall's guard, which says what is untrusted, and with a game time that has the switch (its polkit
//!   action [`POLICY`]).
//! - **Read** from the settings file when the page opens and after each change, never on a timer.
//! - **Switch**: `pkexec /usr/bin/yggdrasil-gametime network wait|run` on a thread of its own: one password box.
//!
//! A made-up system (fixture) reads both files from its `files` and changes nothing.

use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui::{self, RichText};
use yggdrasil_gametime::{network, CONFIG};
use yggdrasil_ui::theme::Palette;

use crate::holds_ui::{self, Outcome, Root};
use crate::ui;

const GAMETIME: &str = "/usr/bin/yggdrasil-gametime";
/// There exactly when game time has the switch.
pub const POLICY: &str = "/usr/share/polkit-1/actions/org.yggdrasil.gametime.network.policy";

pub const TITLE: &str = "Untrusted networks";
pub const SWITCH_TITLE: &str = "Wait for a VPN before updating";
pub const ABOUT: &str = "On any Wi-Fi network you haven't trusted, background updates wait for a VPN or a better network, for a day at \
                         most. Updates you start yourself never wait";

fn read(path: &str) -> Option<String> {
    match crate::fixture::get() {
        Some(f) => f.file(path).map(|t| t.to_string()),
        None => std::fs::read_to_string(path).ok(),
    }
}

/// Heimdall and a game time with the switch are both installed: only then is the group drawn.
pub fn available() -> bool {
    crate::wifitrust::installed() && read(POLICY).is_some()
}

/// Updates wait.
fn is_on() -> bool {
    !network::switched_off(&read(CONFIG).unwrap_or_default())
}

fn switch_step(on: bool) -> Vec<String> {
    vec![GAMETIME.into(), "network".into(), if on { "wait" } else { "run" }.into()]
}

/// Runs the switch and says how it ended; nothing when it went well, the switch shows it.
fn set_switch(root: &Root, on: bool) -> Outcome {
    let r = match root.run(&switch_step(on)) {
        Ok(r) => r,
        Err(e) => return Outcome { ok: false, text: format!("Nothing was changed: {e}"), lines: vec![] },
    };
    if let Some(o) = holds_ui::not_allowed(r.code) {
        return o;
    }
    match r.code {
        Some(0) => Outcome { ok: true, ..Outcome::default() },
        _ => Outcome { ok: false, text: format!("Nothing was changed: {}", holds_ui::why(&r)), lines: vec![] },
    }
}

pub struct Panel {
    tx: Sender<(Outcome, bool)>,
    rx: Receiver<(Outcome, bool)>,
    on: bool,
    busy: bool,
    outcome: Outcome,
}

impl Default for Panel {
    fn default() -> Panel {
        let (tx, rx) = channel();
        Panel { tx, rx, on: is_on(), busy: false, outcome: Outcome::default() }
    }
}

impl Panel {
    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        while let Ok((outcome, on)) = self.rx.try_recv() {
            (self.outcome, self.on, self.busy) = (outcome, on, false);
        }
        let mut on = self.on;
        let mut changed = false;
        ui::group(ui, pal, Some(TITLE), |ui| {
            ui::row(ui, pal, true, SWITCH_TITLE, Some(ABOUT), |ui| {
                changed = ui.add_enabled_ui(!self.busy, |ui| ui::switch(ui, pal, &mut on)).inner.changed();
                if self.busy {
                    ui.label(RichText::new("Waiting...").color(pal.dim));
                }
            });
        });
        if !self.outcome.text.is_empty() {
            ui::footnote(ui, pal, &self.outcome.text);
        }
        if changed {
            (self.busy, self.outcome) = (true, Outcome::default());
            let (tx, ctx) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let o = holds_ui::refused().unwrap_or_else(|| set_switch(&Root::pkexec(), on));
                let _ = tx.send((o, is_on()));
                ctx.request_repaint();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_asks_for_the_password_and_says_what_went_wrong() {
        let dir = std::env::temp_dir().join(format!("ygg-netwait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (script, calls) = (dir.join("pkexec"), dir.join("calls"));
        let root = Root { pkexec: vec!["/bin/sh".into(), script.display().to_string()] };
        let answer = |code: i32, err: &str| {
            let text = format!("echo \"$*\" >> '{}'\necho '{err}' >&2\nexit {code}\n", calls.display());
            std::fs::write(&script, text).unwrap();
        };
        answer(0, "");
        assert_eq!(
            (set_switch(&root, true), set_switch(&root, false)),
            (Outcome { ok: true, ..Outcome::default() }, Outcome { ok: true, ..Outcome::default() })
        );
        let said = std::fs::read_to_string(&calls).unwrap();
        assert_eq!(said, "/usr/bin/yggdrasil-gametime network wait\n/usr/bin/yggdrasil-gametime network run\n");
        // the password box closed: nothing to say
        answer(126, "");
        assert_eq!(set_switch(&root, true).text, "");
        answer(1, "yggdrasil-gametime network: /etc/yggdrasil/gametime.conf was not changed: Read-only file system");
        let o = set_switch(&root, true);
        assert!(!o.ok && o.text.ends_with("was not changed: Read-only file system"), "{o:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
