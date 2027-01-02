//! Settings > Security > Distress password. The page talks to the root helper the security integration names as `distress` (through pkexec); nothing is
//! kept on the page's side except what is being edited, and nothing is sent until Save. The account password is held only while
//! the page is open and is wiped when it closes.

use crate::ui;
use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::mpsc::{channel, Receiver};
use yggdrasil_ui::smallwin;
use yggdrasil_ui::theme::Palette;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cfg {
    pub enabled: bool,
    pub hash: String,
    pub count: u32,
    pub window_secs: u32,
    pub expires: i64,
    pub silent_login: bool,
    pub decoy: bool,
    pub in_prompts: bool,
    pub extra: String,
    pub commands: Vec<String>,
    pub wipe_keys: bool,
    pub shutdown: bool,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            enabled: false,
            hash: String::new(),
            count: 1,
            window_secs: 60,
            expires: 0,
            silent_login: true,
            decoy: false,
            in_prompts: false,
            extra: "none".into(),
            commands: vec![],
            wipe_keys: true,
            shutdown: true,
        }
    }
}

#[derive(Default)]
pub struct State {
    /// The account password typed to open the page, then kept (in memory only) while it is open.
    gate: String,
    unlocked: Option<String>,
    cfg: Cfg,
    saved: Cfg,
    events: Vec<Value>,
    new_pw: String,
    new_pw2: String,
    /// Valid for: 0 keep as it is, 1 forever, 2 a day, 3 a week, 4 a month.
    valid: usize,
    commands_text: String,
    /// Turning it on asks "are you sure" and the password.
    confirming_enable: bool,
    enable_pw: String,
    /// Saving with an extra asks again.
    confirming_save: bool,
    second_pw: String,
    plan: Option<Vec<String>>,
    message: String,
    busy: bool,
    /// A preview with made-up settings (for pictures): talks to nothing and saves nothing.
    demo: bool,
    rx: Option<Receiver<(String, Value)>>,
}

const EXTRAS: [(&str, &str); 4] =
    [("none", "None"), ("commands", "Run commands"), ("wipe_keys", "Wipe keys"), ("wipe_system", "Wipe system")];

/// Chosen in an earlier version and still saved on some computers. Not offered: it removes every account, and nothing makes a
/// first one after it.
const FACTORY_RESET: &str = "factory_reset";

/// The root helper, when the security integration names one and it is installed.
pub fn helper() -> Option<std::path::PathBuf> {
    yggdrasil_conf::integrations::security()?.path("distress").filter(|p| p.is_file())
}

fn call(cmd: &'static str, req: Value) -> Receiver<(String, Value)> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        use std::io::Write;
        let out = (|| -> Result<Value, String> {
            let mut child = std::process::Command::new("pkexec")
                .arg(helper().ok_or("The distress helper isn't installed")?)
                .arg(cmd)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|_| "pkexec isn't available".to_string())?;
            child.stdin.take().ok_or("no input")?.write_all(req.to_string().as_bytes()).map_err(|e| e.to_string())?;
            let o = child.wait_with_output().map_err(|e| e.to_string())?;
            serde_json::from_slice(&o.stdout).map_err(|_| "The distress password helper isn't installed or isn't responding".to_string())
        })()
        .unwrap_or_else(|e| json!({"ok": false, "error": e}));
        let _ = tx.send((cmd.to_string(), out));
    });
    rx
}

fn wipe(s: &mut String) {
    // overwrite before dropping
    unsafe { s.as_bytes_mut().iter_mut().for_each(|b| std::ptr::write_volatile(b, 0)) };
    s.clear();
}

impl State {
    /// `yggdrasil-settings security:distress-demo` (or `-warn`): the page filled with sample settings, never reaching the helper.
    pub fn demo(with_warning: bool) -> State {
        let cfg = Cfg {
            enabled: true,
            hash: "set".into(),
            count: 3,
            window_secs: 90,
            expires: 0,
            silent_login: true,
            extra: "wipe_keys".into(),
            wipe_keys: true,
            shutdown: true,
            ..Cfg::default()
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        State {
            unlocked: Some(String::new()),
            saved: cfg.clone(),
            cfg,
            events: vec![
                json!({"time": now - 3 * 86400, "kind": "fired", "detail": "the distress password was used for example at a password prompt"}),
                json!({"time": now - 9 * 86400, "kind": "saved", "detail": "distress password on (extra: WipeKeys)"}),
            ],
            confirming_save: with_warning,
            demo: true,
            ..State::default()
        }
    }

    /// Called when the page is left: nothing secret stays in memory.
    pub fn close(&mut self) {
        for s in [&mut self.gate, &mut self.new_pw, &mut self.new_pw2, &mut self.enable_pw, &mut self.second_pw] {
            wipe(s);
        }
        if let Some(mut p) = self.unlocked.take() {
            wipe(&mut p);
        }
        *self = State::default();
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok((cmd, v)) => {
                self.rx = None;
                self.busy = false;
                let ok = v["ok"].as_bool().unwrap_or(false);
                if !ok {
                    self.message = v["error"].as_str().unwrap_or("That didn't work").to_string();
                    if cmd == "open" {
                        wipe(&mut self.gate);
                    }
                    return;
                }
                match cmd.as_str() {
                    "open" => {
                        self.cfg = serde_json::from_value(v["config"].clone()).unwrap_or_default();
                        self.saved = self.cfg.clone();
                        self.events = v["events"].as_array().cloned().unwrap_or_default();
                        self.commands_text = self.cfg.commands.join("\n");
                        self.unlocked = Some(std::mem::take(&mut self.gate));
                        self.message.clear();
                    }
                    "save" => {
                        self.cfg = serde_json::from_value(v["config"].clone()).unwrap_or_default();
                        self.saved = self.cfg.clone();
                        self.valid = 0;
                        wipe(&mut self.new_pw);
                        wipe(&mut self.new_pw2);
                        wipe(&mut self.second_pw);
                        self.confirming_save = false;
                        self.message = "Saved".into();
                    }
                    "plan" => {
                        self.plan = Some(
                            v["steps"]
                                .as_array()
                                .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                                .unwrap_or_default(),
                        )
                    }
                    _ => {}
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(_) => {
                self.rx = None;
                self.busy = false;
            }
        }
    }

    fn start(&mut self, cmd: &'static str, req: Value) {
        if self.demo {
            self.message = "This is a preview with sample settings; nothing is sent or saved".into();
            self.confirming_save = false;
            return;
        }
        self.busy = true;
        self.message.clear();
        self.rx = Some(call(cmd, req));
    }

    pub fn page(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        self.poll(ctx);
        if self.unlocked.is_none() {
            return self.gate_page(ui, pal);
        }
        let mut dirty = self.cfg != self.saved || self.valid != 0 || !self.new_pw.is_empty();
        dirty |= self.commands_text.lines().map(str::to_string).collect::<Vec<_>>() != self.saved.commands
            && !(self.commands_text.is_empty() && self.saved.commands.is_empty());

        ui::group(ui, pal, None, |ui| {
            ui::row(
                ui,
                pal,
                true,
                "Use a distress password",
                Some(
                    "A second password that does something else when it's typed in place of your real one. Nothing here is saved until you \
                     select Save.",
                ),
                |ui| {
                    let mut on = self.cfg.enabled;
                    if ui::switch(ui, pal, &mut on).changed() {
                        if on {
                            self.confirming_enable = true;
                        } else {
                            self.cfg.enabled = false;
                        }
                    }
                },
            );
        });
        if self.confirming_enable {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Turn on the distress password?"), |ui| {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "When someone types the distress password, your computer does what you choose below without telling them. Make \
                         sure you can remember both passwords, and choose carefully what it does. Enter your account password to continue.",
                    )
                    .size(12.5)
                    .color(pal.dim),
                );
                ui.add_space(6.0);
                ui::field(ui, pal, &mut self.enable_pw, "Your account password", 260.0, true).accessible_name("Your account password");
                ui.add_space(6.0);
                match smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), smallwin::main("Turn on", true)]) {
                    // Checked for real by the helper at Save; here it must at least match the password that opened the page.
                    Some(true) if Some(&self.enable_pw) == self.unlocked.as_ref() => {
                        self.cfg.enabled = true;
                        self.confirming_enable = false;
                        wipe(&mut self.enable_pw);
                        self.message.clear();
                    }
                    Some(true) => self.message = "Incorrect password".into(),
                    Some(false) => {
                        self.confirming_enable = false;
                        wipe(&mut self.enable_pw);
                    }
                    None => {}
                }
                ui.add_space(6.0);
            });
        }
        if self.cfg.enabled && !self.confirming_enable {
            self.body(ui, pal);
        }
        if !self.message.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(&self.message).color(if self.message == "Saved" { pal.green } else { pal.red }));
        }
        let has_extra = self.cfg.enabled && self.cfg.extra != "none";
        if self.confirming_save {
            ui.add_space(8.0);
            ui::group(ui, pal, Some("Save these changes?"), |ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(self.warning()).size(13.0).color(pal.red));
                ui.add_space(6.0);
                ui::field(ui, pal, &mut self.second_pw, "Your account password again", 260.0, true)
                    .accessible_name("Your account password");
                ui.add_space(6.0);
                let save = smallwin::dangerous("Save", true).on(!self.busy && !self.second_pw.is_empty());
                match smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), save]) {
                    Some(true) => self.send_save(),
                    Some(false) => {
                        self.confirming_save = false;
                        wipe(&mut self.second_pw);
                    }
                    None => {}
                }
                ui.add_space(6.0);
            });
        } else if self.unlocked.is_some() && !self.confirming_enable {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_enabled_ui(dirty && !self.busy, |ui| ui::action(ui, pal, "Save")).inner.clicked() {
                    if has_extra && self.cfg.extra == FACTORY_RESET {
                        self.message = "Factory reset is no longer available. Choose something else first.".into();
                    } else if has_extra {
                        self.confirming_save = true;
                    } else {
                        self.send_save();
                    }
                }
                if ui::quiet_if(ui, pal, "Discard changes", dirty).clicked() {
                    self.cfg = self.saved.clone();
                    self.commands_text = self.cfg.commands.join("\n");
                    self.valid = 0;
                    wipe(&mut self.new_pw);
                    wipe(&mut self.new_pw2);
                    self.message.clear();
                }
                if self.busy {
                    ui.spinner();
                }
            });
        }
        self.log_group(ui, pal);
    }

    fn warning(&self) -> String {
        match self.cfg.extra.as_str() {
            "commands" => "When the distress password is used, the commands you wrote run as administrator without asking anyone. A \
                           mistake in one can break your computer."
                .into(),
            "wipe_keys" => "When the distress password is used, the keys that unlock your encrypted disk are erased. After that, the data \
                            on that disk can NEVER be unlocked again, by anyone, including you."
                .into(),
            _ => "When the distress password is used, every internal disk is wiped and your computer shuts down. There will be no \
                  operating system left, and nothing can be recovered."
                .into(),
        }
    }

    fn send_save(&mut self) {
        let mut cfg = self.cfg.clone();
        cfg.commands = self.commands_text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        if self.new_pw != self.new_pw2 {
            self.message = "The distress passwords don't match".into();
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        match self.valid {
            1 => cfg.expires = 0,
            2 => cfg.expires = now + 86_400,
            3 => cfg.expires = now + 7 * 86_400,
            4 => cfg.expires = now + 30 * 86_400,
            _ => {}
        }
        let req = json!({"password": self.unlocked.clone().unwrap_or_default(), "second_password": self.second_pw, "config": cfg, "new_password": self.new_pw});
        self.start("save", req);
    }

    fn gate_page(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui::group(ui, pal, None, |ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Enter your account password to open this page.").size(13.0));
            ui.add_space(6.0);
            let r = ui::field(ui, pal, &mut self.gate, "Your account password", 260.0, true).accessible_name("Your account password");
            let open = !self.busy && !self.gate.is_empty();
            let go = ui.add_enabled_ui(open, |ui| ui::action(ui, pal, "Open")).inner.clicked()
                || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !self.gate.is_empty());
            if go && !self.busy {
                let req = json!({"password": self.gate});
                self.start("open", req);
            }
            if self.busy {
                ui.spinner();
            }
            if !self.message.is_empty() {
                ui.label(RichText::new(&self.message).color(pal.red));
            }
            ui.add_space(6.0);
        });
    }

    fn body(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.add_space(8.0);
        ui::group(ui, pal, Some("The distress password"), |ui| {
            let sub = if self.saved.hash.is_empty() { "Not set" } else { "A distress password is set. Enter a new one to replace it." };
            ui::row(ui, pal, true, "New distress password", Some(sub), |ui| {
                ui::field(ui, pal, &mut self.new_pw, "New password", 200.0, true);
            });
            ui::row(
                ui,
                pal,
                false,
                "Confirm distress password",
                Some("At least 6 characters, and different from your real password"),
                |ui| {
                    ui::field(ui, pal, &mut self.new_pw2, "Confirm password", 200.0, true);
                },
            );
        });
        ui.add_space(8.0);
        ui::group(ui, pal, Some("When it takes effect"), |ui| {
            ui::row(
                ui,
                pal,
                true,
                "How many times it's typed",
                Some("Once, or several times within a set time. Fewer than that looks exactly like a wrong password."),
                |ui| {
                    let mut multi = self.cfg.count > 1;
                    if ui::segmented(ui, pal, &["Once", "Several times"], multi as usize).is_some() {
                        multi = !multi;
                        self.cfg.count = if multi { 3 } else { 1 };
                    }
                },
            );
            if self.cfg.count > 1 {
                ui::row(ui, pal, false, "Entries needed", None, |ui| {
                    let mut v = self.cfg.count as f32;
                    if ui::slider_range(ui, pal, &mut v, 2.0..=10.0, "").changed() {
                        self.cfg.count = v as u32;
                    }
                });
                ui::row(ui, pal, false, "Time limit", None, |ui| {
                    let mut v = self.cfg.window_secs as f32;
                    if ui::slider_range(ui, pal, &mut v, 10.0..=600.0, " s").changed() {
                        self.cfg.window_secs = v as u32;
                    }
                });
            }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
            let cur = if self.saved.expires == 0 {
                "Currently: forever".to_string()
            } else if self.saved.expires > now && self.saved.expires - now < 60 {
                "Currently: less than a minute left".to_string()
            } else if self.saved.expires > now {
                format!("Currently: {} left", time_left(self.saved.expires - now))
            } else {
                "Currently: expired".to_string()
            };
            ui::row(ui, pal, false, "How long it stays active", Some(&cur), |ui| {
                egui::ComboBox::from_id_salt("distress-valid")
                    .selected_text(["Don't change", "Forever", "One day", "One week", "One month"][self.valid])
                    .show_ui(ui, |ui| {
                        for (i, t) in ["Don't change", "Forever", "One day", "One week", "One month"].iter().enumerate() {
                            ui.selectable_value(&mut self.valid, i, *t);
                        }
                    });
            });
        });
        ui.add_space(8.0);
        ui::group(ui, pal, Some("When you enter it"), |ui| {
            let mut pick = if self.cfg.silent_login {
                1
            } else if self.cfg.decoy {
                2
            } else {
                0
            };
            ui::row(
                ui,
                pal,
                true,
                "What it does",
                Some(
                    "Silent login: you're signed in as usual while a hidden alert is raised. Decoy session: your real account is locked \
                     and a decoy one opens.",
                ),
                |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &["Nothing", "Silent login", "Decoy session"], pick) {
                        pick = i;
                    }
                },
            );
            self.cfg.silent_login = pick == 1;
            self.cfg.decoy = pick == 2;
            if self.cfg.decoy {
                ui::row(
                    ui,
                    pal,
                    false,
                    "About the decoy session",
                    Some(
                        "Not available yet because it needs the desktop's own session manager. Until then, choosing it does nothing (your \
                         account is never locked).",
                    ),
                    |_| {},
                );
            }
            ui::row(ui, pal, false, "Also use in terminals and other password prompts", Some("Works with sudo, su, the login screen, and administrator prompts. With Silent login, you're let in. With the other choices, the prompt says the password is wrong, but they still run."), |ui| {
                ui::switch(ui, pal, &mut self.cfg.in_prompts);
            });
        });
        ui.add_space(8.0);
        ui::group(ui, pal, Some("What else happens"), |ui| {
            let cur = EXTRAS.iter().position(|(k, _)| *k == self.cfg.extra);
            let shown = cur.map_or("Factory reset", |i| EXTRAS[i].1);
            ui::row(
                ui,
                pal,
                true,
                "Also do this",
                Some("Happens in addition to the choice above. You'll need your password again to save it."),
                |ui| {
                    egui::ComboBox::from_id_salt("distress-extra").selected_text(shown).show_ui(ui, |ui| {
                        for (i, (k, l)) in EXTRAS.iter().enumerate() {
                            if ui.selectable_label(Some(i) == cur, *l).clicked() {
                                self.cfg.extra = k.to_string();
                                self.plan = None;
                            }
                        }
                    });
                },
            );
            match self.cfg.extra.as_str() {
                "commands" => {
                    ui::row(ui, pal, false, "Commands", Some("One per line, run in order as administrator"), |_| {});
                    ui.add(egui::TextEdit::multiline(&mut self.commands_text).desired_rows(4).desired_width(f32::INFINITY).code_editor())
                        .accessible_name("Commands");
                    ui.add_space(6.0);
                }
                "wipe_keys" => {
                    ui::row(
                        ui,
                        pal,
                        false,
                        "Wipe the keys",
                        Some("Erase the disk encryption keys and your SSH, GPG, and keyring files"),
                        |ui| {
                            ui::switch(ui, pal, &mut self.cfg.wipe_keys);
                        },
                    );
                    ui::row(ui, pal, false, "Shut down", None, |ui| {
                        ui::switch(ui, pal, &mut self.cfg.shutdown);
                    });
                }
                FACTORY_RESET => {
                    ui::row(
                        ui,
                        pal,
                        false,
                        "Factory reset",
                        Some(
                            "No longer available. It removes every account and its files, which leaves no account to sign in with, so the \
                             system has to be reinstalled. It stays set until you choose something else.",
                        ),
                        |_| {},
                    );
                }
                "wipe_system" => {
                    ui::row(
                        ui,
                        pal,
                        false,
                        "Wipe the whole system",
                        Some(
                            "The partition tables and encryption keys of every internal disk are destroyed, and your computer shuts down. \
                             No operating system is left.",
                        ),
                        |_| {},
                    );
                }
                _ => {}
            }
            if self.cfg.extra != "none" {
                ui::row(ui, pal, false, "See exactly what it would do on your computer", None, |ui| {
                    if ui::quiet(ui, pal, "Show").clicked() {
                        let mut c = self.cfg.clone();
                        c.commands = self.commands_text.lines().map(str::to_string).collect();
                        self.start("plan", json!({"config": c}));
                    }
                });
                if let Some(p) = &self.plan {
                    for l in p {
                        ui.label(RichText::new(format!("· {l}")).size(12.0).color(pal.dim));
                    }
                    if p.is_empty() {
                        ui.label(RichText::new("Nothing").size(12.0).color(pal.dim));
                    }
                    ui.add_space(4.0);
                }
            }
        });
    }

    fn log_group(&self, ui: &mut egui::Ui, pal: &Palette) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        ui.add_space(8.0);
        ui::group(ui, pal, Some("History"), |ui| {
            if self.events.is_empty() {
                ui::row(ui, pal, true, "Nothing yet", Some("Changes and each time it's used are listed here"), |_| {});
            }
            for (i, e) in self.events.iter().take(30).enumerate() {
                let (what, outcome) = event_words(e["kind"].as_str().unwrap_or(""), e["detail"].as_str().unwrap_or(""));
                let when = yggdrasil_conf::dates::ago(e["time"].as_i64().unwrap_or(0), now);
                let sub = if outcome.is_empty() { when } else { format!("{outcome} · {when}") };
                ui::row(ui, pal, i == 0, &what, Some(&sub), |_| {});
            }
        });
    }
}

/// "5 min", "1 hour", "3 days": how much is left of `seconds`, in whole ones.
fn time_left(seconds: i64) -> String {
    let (n, unit) = match seconds {
        ..3600 => return format!("{} min", seconds / 60),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// A line of the helper's log in words: what happened, and how it went (empty: there is nothing to add). The helper writes
/// "done: STEP" and "failed: STEP" for each step. A line that is not known here stays as it is.
fn event_words(kind: &str, detail: &str) -> (String, &'static str) {
    if let Some(rest) = detail.strip_prefix("the distress password was used for ").filter(|_| kind == "fired") {
        return match rest.strip_suffix(" at a password prompt") {
            Some(account) => (format!("{account} used the distress password at a password prompt"), ""),
            None => (format!("{rest} used the distress password"), ""),
        };
    }
    if let Some(rest) = detail.strip_prefix("distress password ").filter(|_| kind == "saved") {
        let (state, extra) = rest.split_once(" (extra: ").unwrap_or((rest, ""));
        let saved = match state {
            "on" => "Distress password turned on or changed",
            "off" => "Distress password turned off",
            _ => return (detail.into(), ""),
        };
        let extra = match extra.trim_end_matches(')') {
            _ if state == "off" => "",
            "Commands" => "Runs your commands",
            "WipeKeys" => "Erases the disk encryption keys",
            "WipeSystem" => "Wipes the whole system",
            "FactoryReset" => "Factory reset",
            _ => "",
        };
        return (saved.into(), extra);
    }
    if let Some(why) = detail.strip_prefix("could not change the PAM setup: ") {
        return (format!("Couldn't change how password prompts work: {why}"), "");
    }
    if detail.starts_with("the decoy session is not available") {
        return ("Couldn't open the decoy session. It isn't available on your computer.".into(), "");
    }
    match (detail.strip_prefix("done: "), detail.strip_prefix("failed: ")) {
        (Some(step), _) => (step.into(), "Done"),
        (_, Some(step)) => (step.into(), "Couldn't be done"),
        _ => (detail.into(), ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::headless;

    #[test]
    fn what_is_left_of_it_is_a_length_of_time() {
        let left = [60, 3599, 3600, 7300, 86_400, 3 * 86_400].map(time_left);
        assert_eq!(left, ["1 min", "59 min", "1 hour", "2 hours", "1 day", "3 days"]);
    }

    #[test]
    fn the_history_is_written_in_words() {
        let words = |kind, detail| event_words(kind, detail);
        let used = "the distress password was used for example";
        assert_eq!(words("fired", used), ("example used the distress password".into(), ""));
        let prompt = format!("{used} at a password prompt");
        assert_eq!(words("fired", &prompt), ("example used the distress password at a password prompt".into(), ""));
        let on = words("saved", "distress password on (extra: WipeKeys)");
        assert_eq!(on, ("Distress password turned on or changed".into(), "Erases the disk encryption keys"));
        assert_eq!(words("saved", "distress password on (extra: None)").1, "");
        assert_eq!(words("saved", "distress password off (extra: WipeKeys)"), ("Distress password turned off".into(), ""));
        assert_eq!(words("action", "done: Power off"), ("Power off".into(), "Done"));
        assert_eq!(words("decoy", "failed: Lock the account"), ("Lock the account".into(), "Couldn't be done"));
        assert_eq!(words("new", "something else"), ("something else".into(), ""), "not known here");

        let mut st = State::demo(true);
        let ctx = egui::Context::default();
        frame(&ctx, &mut st, vec![]);
        let texts = frame(&ctx, &mut st, vec![]);
        for raw in ["fired", "WipeKeys", "extra:", "Section"] {
            assert!(!texts.iter().any(|(t, _)| t.contains(raw)), "{raw}: {texts:?}");
        }
        let time = |i: usize| st.events[i]["time"].as_i64().unwrap();
        let days = [0, 1].map(|i| yggdrasil_conf::dates::ago(time(i), time(0) + 3 * 86_400));
        let erases = format!("Erases the disk encryption keys · {}", days[1]);
        for said in [&*days[0], &*erases, "When you enter it", "What else happens"] {
            assert!(texts.iter().any(|(t, _)| t == said), "{said}: {texts:?}");
        }
    }

    /// The two answers of the question are one line: the same height, the one that saves last, and "Save" is its word.
    #[test]
    fn the_answers_of_the_question_stand_on_one_line() {
        let ctx = egui::Context::default();
        let mut st = State::demo(true);
        frame(&ctx, &mut st, vec![]);
        let texts = frame(&ctx, &mut st, vec![]);
        let at = |word: &str| texts.iter().find(|(t, _)| t == word).unwrap_or_else(|| panic!("no {word}: {texts:?}")).1;
        let (cancel, save) = (at("Cancel"), at("Save"));
        assert!((cancel.center().y - save.center().y).abs() < 0.6 && cancel.right() + 28.0 <= save.left(), "{cancel:?} {save:?}");
    }

    fn frame(ctx: &egui::Context, st: &mut State, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        headless::frame(ctx, events, |ui| {
            let c = ui.ctx().clone();
            st.page(ui, &yggdrasil_ui::theme::palette(true), &c)
        })
    }

    /// LAB-113: the choice left no account to sign in with. A computer that has it saved is told what it still does, and Save
    /// asks for another choice instead of the password; turning the distress password off needs none.
    #[test]
    fn factory_reset_is_shown_where_it_is_saved_and_cannot_be_saved_again() {
        assert!(EXTRAS.iter().all(|(k, _)| *k != FACTORY_RESET));
        let ctx = egui::Context::default();
        let saved = Cfg { enabled: true, hash: "set".into(), extra: FACTORY_RESET.into(), ..Cfg::default() };
        let mut st = State { unlocked: Some(String::new()), cfg: Cfg { count: 3, ..saved.clone() }, saved, demo: true, ..State::default() };
        let save = |st: &mut State| {
            frame(&ctx, st, vec![]);
            let texts = frame(&ctx, st, vec![]);
            for events in headless::click(headless::at(&texts, "Save")) {
                frame(&ctx, st, events);
            }
            texts
        };
        let texts = save(&mut st);
        assert_eq!(texts.iter().filter(|(t, _)| t == "Factory reset").count(), 2, "the choice and its row: {texts:?}");
        assert!(texts.iter().any(|(t, _)| t.starts_with("No longer available.") && t.contains("reinstalled")));
        assert!(!st.confirming_save && st.message.contains("no longer available"), "{}", st.message);
        st.cfg.enabled = false;
        save(&mut st);
        assert!(st.message.contains("nothing is sent or saved"), "the preview's own answer to a save: {}", st.message);
    }
}
