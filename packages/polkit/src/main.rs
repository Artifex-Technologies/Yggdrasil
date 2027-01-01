//! yggdrasil-polkit: the desktop's questions that need an answer typed or confirmed, each in a small box of its own: the administrator
//! password (polkit's authentication agent), Wi-Fi and VPN passwords (NetworkManager's secret agent, netagent.rs) and Bluetooth
//! pairing (BlueZ's agent, btagent.rs). It also draws the box of a log-out, restart or shutdown that waits for an update
//! (wait.rs), which must be there without the panel too. Run in the session (autostart):
//!
//!   yggdrasil-polkit                 serve this login session (replaces KDE's polkit agent: only one agent per session can be registered)
//!   yggdrasil-polkit --process PID   serve only that process (for testing: `pkexec` run from PID asks this agent)
//!   yggdrasil-polkit --wait          the box of a waiting restart, for yggdrasil-logout: what it shows comes on stdin (wait.rs)
//!
//! When something asks for administrator rights, polkit calls this program; it shows a password box, hands the password to polkit's
//! own helper (which checks it through PAM and tells polkit the result), and wipes the password from memory. It never decides
//! anything itself.

mod agent;
mod btagent;
mod early;
mod helper;
mod netagent;
mod ui;
mod wait;

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use eframe::egui;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--dialog") {
        return dialog();
    }
    if args.first().map(String::as_str) == Some("--wait") {
        return wait::run();
    }
    let subject = match args.as_slice() {
        [flag, pid] if flag == "--process" => match pid.parse::<u32>() {
            Ok(p) => agent::Subject::Process(p),
            Err(_) => {
                eprintln!("yggdrasil-polkit: --process needs a number");
                std::process::exit(2);
            }
        },
        [] => match std::env::var("XDG_SESSION_ID") {
            Ok(id) if !id.is_empty() => agent::Subject::Session(id),
            _ => {
                eprintln!("yggdrasil-polkit: no XDG_SESSION_ID (run it inside the login session)");
                std::process::exit(2);
            }
        },
        _ => {
            eprintln!("usage: yggdrasil-polkit [--process PID]");
            std::process::exit(2);
        }
    };
    let uid = unsafe { libc::getuid() };
    let polkit = match agent::register(agent::Agent { uid, child: std::sync::Arc::new(Mutex::new(None)) }, subject) {
        Ok(c) => {
            eprintln!("yggdrasil-polkit: registered as the authentication agent");
            Some(c)
        }
        Err(e) if e.contains("already exists") => {
            // another desktop's agent already answers password requests: not a failure; the other questions are still ours
            eprintln!("yggdrasil-polkit: another authentication agent is already running; leaving administrator passwords to it");
            None
        }
        Err(e) => {
            eprintln!("yggdrasil-polkit: could not register as the authentication agent: {e}");
            None
        }
    };
    // Wi-Fi and VPN passwords; Bluetooth pairing. Each may be missing (no NetworkManager, no Bluetooth): then that one is skipped.
    let net = netagent::register().map_err(|e| eprintln!("yggdrasil-polkit: no Wi-Fi/VPN password agent: {e}")).ok();
    let bt = btagent::register().map_err(|e| eprintln!("yggdrasil-polkit: no Bluetooth pairing agent: {e}")).ok();
    if polkit.is_none() && net.is_none() && bt.is_none() {
        std::process::exit(0);
    }
    if net.is_some() {
        eprintln!("yggdrasil-polkit: registered as the Wi-Fi and VPN password agent");
    }
    if bt.is_some() {
        eprintln!("yggdrasil-polkit: registered as the Bluetooth pairing agent");
    }
    let _keep = (polkit, net, bt);
    // no window here: each request opens the password box as a process of its own
    loop {
        std::thread::park();
    }
}

/// Ends the password box's process at once. The box exists for one request; when it is over there is nothing to save, and a normal
/// exit would tear the window's graphics down while the driver's exit handlers run (with NVIDIA's driver that crashed every time).
pub fn quit_now(code: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    // SAFETY: _exit only ends the process; nothing is touched afterwards
    unsafe { libc::_exit(code) }
}

/// The password box for one request: reads what to show from stdin, writes the typed answers to stdout, ends when told.
fn dialog() -> eframe::Result {
    use std::io::{BufRead, Write};
    let (tx, rx) = channel();
    let ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let wake_slot = ctx_slot.clone();
    // (begins with the window: when the graphics driver opens none, the box starts itself once more, and nothing is read before)
    let read = move || {
        let wake = || {
            if let Some(c) = wake_slot.lock().unwrap().as_ref() {
                c.request_repaint();
            }
        };
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let msg = match v.get("t").and_then(|t| t.as_str()).unwrap_or("") {
                "begin" => agent::UiMsg::Begin {
                    kind: text("kind"),
                    title: text("title"),
                    message: text("message"),
                    action_id: text("action_id"),
                    user: text("user"),
                    program: text("program"),
                    command_line: text("command_line"),
                },
                "confirm" => {
                    let (rtx, rrx) = channel::<bool>();
                    std::thread::spawn(move || {
                        let yes = rrx.recv().unwrap_or(false);
                        let mut out = std::io::stdout().lock();
                        let _ = writeln!(out, "{}", serde_json::json!({"answer": yes}));
                        let _ = out.flush();
                    });
                    agent::UiMsg::Confirm { button: text("button"), reply: rtx }
                }
                "prompt" => {
                    let (rtx, rrx) = channel::<Option<String>>();
                    std::thread::spawn(move || {
                        let a = rrx.recv().ok().flatten();
                        let v = match a {
                            Some(mut p) => {
                                let v = serde_json::json!({"answer": p});
                                zeroize::Zeroize::zeroize(&mut p);
                                v
                            }
                            None => serde_json::json!({"answer": null}),
                        };
                        let mut out = std::io::stdout().lock();
                        let _ = writeln!(out, "{v}");
                        let _ = out.flush();
                    });
                    agent::UiMsg::Prompt { text: text("text"), echo: v.get("echo").and_then(|e| e.as_bool()).unwrap_or(false), reply: rtx }
                }
                "message" => agent::UiMsg::Message { text: text("text"), error: v.get("error").and_then(|e| e.as_bool()).unwrap_or(false) },
                "done" => agent::UiMsg::Done,
                _ => continue,
            };
            let _ = tx.send(msg);
            wake();
        }
        // the agent went away: nothing more can be answered
        quit_now(1);
    };
    // opened at about the size it stays at: the compositor centers it by that
    let text = f32::from(yggdrasil_conf::PanelConf::load().text_scale) / 100.0;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([ui::WIDTH * text, ui::HEIGHT * text])
            .with_resizable(false)
            .with_decorations(false)
            .with_title("Authentication required")
            .with_app_id(yggdrasil_conf::password_icon::APP)
            .with_always_on_top(),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        "Authentication required",
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            cc.egui_ctx.set_zoom_factor(text);
            let app = ui::App::new(rx, ctx_slot, &cc.egui_ctx);
            std::thread::spawn(read);
            Ok(Box::new(app))
        }),
    )
}
