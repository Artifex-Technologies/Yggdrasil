//! Settings > Security > the monitor's page, below "Who connected where": Heimdall's names beside addresses (Heimdall's
//! docs/ARCHITECTURE.md, "Names beside addresses", and its docs/CONTRACTS.md, "Names beside addresses"). Off unless switched
//! on; on, Heimdall reads the names programs look up from the DNS cache's log and keeps each beside its address, in memory
//! only, for its checks of new connections. While on, every name lookup waits for Heimdall to take its line.
//!
//! - **Shown** only with a Heimdall that has the switch (its polkit action
//!   `/usr/share/polkit-1/actions/org.heimdall.dns-names.policy`); without one there is no row at all.
//! - **Read** when the page opens and after each change, never on a timer: on while Heimdall's NetworkManager drop-in
//!   `/etc/systemd/system/NetworkManager.service.d/heimdall-dns-names.conf` is there.
//! - **Switch**: `pkexec /usr/bin/heimdalld dns-names on|off` (argv, no shell), on a thread of its own: one password box with
//!   the message of Heimdall's polkit action `org.heimdall.dns-names`. Exit 0 done; 1 not done, or on but a restart failed
//!   (Heimdall's first error line says which: NetworkManager's DNS is not its dnsmasq cache, for one); the switch then shows
//!   what the drop-in says.
//!
//! A made-up system (fixture) reads both files from its `files` and changes nothing.

use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui::{self, RichText};
use yggdrasil_ui::theme::Palette;

use crate::holds_ui::{self, Outcome, Root, RootStep, HEIMDALLD};
use crate::ui;

/// The switch: Heimdall's NetworkManager drop-in (root's, readable by all).
pub const DROPIN: &str = "/etc/systemd/system/NetworkManager.service.d/heimdall-dns-names.conf";
/// Heimdall's polkit action for `pkexec /usr/bin/heimdalld dns-names ...`: there exactly when Heimdall has the switch.
pub const POLICY: &str = "/usr/share/polkit-1/actions/org.heimdall.dns-names.policy";

pub const TITLE: &str = "Names beside addresses";
pub const SWITCH_TITLE: &str = "Read the names programs look up";
/// What it does, then the risk in one sentence.
pub const ABOUT: &str = "Heimdall keeps each name beside the address it gave, in memory only, for its checks of new \
     connections. While this is on, every name lookup waits for Heimdall: if Heimdall stops reading, lookups stall until it \
     reads again";

fn there(path: &str) -> bool {
    match crate::fixture::get() {
        Some(f) => f.file(path).is_some(),
        None => std::fs::symlink_metadata(path).is_ok(),
    }
}

/// Heimdall is installed with the switch: only then is the group drawn.
pub fn available() -> bool {
    there(POLICY)
}

/// The switch is on.
pub fn is_on() -> bool {
    there(DROPIN)
}

/// `heimdalld dns-names on|off`.
pub fn switch_step(on: bool) -> RootStep {
    RootStep { argv: vec![HEIMDALLD.into(), "dns-names".into(), if on { "on" } else { "off" }.into()], input: None }
}

/// Runs the switch and says how it ended.
pub fn set_switch(root: &Root, on: bool) -> Outcome {
    let r = match root.run(&switch_step(on)) {
        Ok(r) => r,
        Err(e) => return Outcome { ok: false, text: format!("Nothing was changed: {e}"), lines: vec![] },
    };
    if let Some(o) = holds_ui::not_allowed(r.code) {
        return o;
    }
    match r.code {
        Some(0) if on => Outcome { ok: true, text: "On: Heimdall reads the names programs look up, in memory only.".into(), lines: vec![] },
        Some(0) => Outcome { ok: true, text: "Off: Heimdall no longer reads the names programs look up.".into(), lines: vec![] },
        _ => Outcome { ok: false, text: format!("Heimdall did not finish: {}", holds_ui::why(&r)), lines: vec![] },
    }
}

enum Msg {
    Loaded(bool),
    Done(Outcome),
}

/// The group; it reads when made (the page opened) and after each change.
pub struct Panel {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    on: bool,
    busy: bool,
    outcome: Option<Outcome>,
    /// pkexec (a test's panel has a stand-in).
    root: Root,
}

impl Default for Panel {
    fn default() -> Panel {
        Panel::new()
    }
}

impl Panel {
    pub fn new() -> Panel {
        let (tx, rx) = channel();
        Panel { tx, rx, on: is_on(), busy: false, outcome: None, root: Root::pkexec() }
    }

    fn act(&mut self, ctx: &egui::Context, on: bool) {
        self.busy = true;
        self.outcome = None;
        let (tx, ctx, root) = (self.tx.clone(), ctx.clone(), self.root.clone());
        std::thread::spawn(move || {
            let o = holds_ui::refused().unwrap_or_else(|| set_switch(&root, on));
            let _ = tx.send(Msg::Done(o));
            let _ = tx.send(Msg::Loaded(is_on()));
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Loaded(on) => self.on = on,
                Msg::Done(o) => {
                    self.busy = false;
                    self.outcome = Some(o);
                }
            }
        }
        let busy = self.busy;
        let mut want = None;
        ui::group(ui, pal, Some(TITLE), |ui| {
            ui::row(ui, pal, true, SWITCH_TITLE, Some(ABOUT), |ui| {
                let mut on = self.on;
                if ui.add_enabled_ui(!busy, |ui| ui::switch(ui, pal, &mut on)).inner.changed() {
                    want = Some(on);
                }
            });
        });
        if busy {
            ui::footnote(ui, pal, "Working… the password box may be open.");
        } else if let Some(o) = self.outcome.as_ref().filter(|o| !o.text.is_empty()) {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.add(egui::Label::new(RichText::new(&o.text).size(12.5).color(if o.ok { pal.green } else { pal.red })).wrap());
            });
        }
        if let Some(on) = want {
            self.act(ctx, on);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder with a stand-in pkexec that writes down its command line and its error line, then ends with `code`.
    fn stand_in(tag: &str, code: i32, err: &str) -> (std::path::PathBuf, Root) {
        let dir = std::env::temp_dir().join(format!("ygg-dnsnames-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("pkexec");
        std::fs::write(dir.join("err"), err).unwrap();
        let (calls, errf) = (dir.join("calls"), dir.join("err"));
        std::fs::write(&script, format!("printf '%s\\n' \"$*\" >> '{}'\ncat '{}' >&2\nexit {code}\n", calls.display(), errf.display()))
            .unwrap();
        (dir.clone(), Root { pkexec: vec!["/bin/sh".into(), script.display().to_string()] })
    }

    #[test]
    fn the_switch_runs_heimdalld_dns_names_through_pkexec() {
        assert_eq!(switch_step(true).argv, ["/usr/bin/heimdalld", "dns-names", "on"]);
        assert_eq!(switch_step(false).argv, ["/usr/bin/heimdalld", "dns-names", "off"]);
        for on in [true, false] {
            let (dir, root) = stand_in(&format!("ok-{on}"), 0, "");
            let o = set_switch(&root, on);
            assert!(o.ok, "{o:?}");
            let want = if on { "/usr/bin/heimdalld dns-names on\n" } else { "/usr/bin/heimdalld dns-names off\n" };
            assert_eq!(std::fs::read_to_string(dir.join("calls")).unwrap(), want);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn heimdalls_reason_is_said_when_it_did_not_finish() {
        let why = "heimdalld dns-names: NetworkManager's DNS is \"systemd-resolved\", not its dnsmasq cache: there is no query log to read; nothing changed";
        let (dir, root) = stand_in("refused", 1, why);
        let o = set_switch(&root, true);
        assert!(!o.ok && o.text.contains("not its dnsmasq cache"), "{o:?}");
        let _ = std::fs::remove_dir_all(&dir);
        // the password box closed: nothing is said; no password accepted: said
        let (dir, root) = stand_in("closed", 126, "");
        assert_eq!(set_switch(&root, true).text, "");
        let _ = std::fs::remove_dir_all(&dir);
        let (dir, root) = stand_in("denied", 127, "");
        assert!(set_switch(&root, true).text.contains("password was not accepted"));
        let _ = std::fs::remove_dir_all(&dir);
        let missing = Root { pkexec: vec!["/nonexistent/pkexec".into()] };
        assert!(set_switch(&missing, false).text.starts_with("Nothing was changed: /nonexistent/pkexec"));
    }
}
