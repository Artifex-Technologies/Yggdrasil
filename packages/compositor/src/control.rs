//! The control socket, on every backend but the nested window: `$XDG_RUNTIME_DIR/yggdrasil-compositor-wayland-N.ctl` (mode
//! 0600, printed as YGGDRASIL_COMPOSITOR_CTL=...), one command per connection, answered with lines and then "ok" or "error: ...".
//! `yggdrasil-compositor ctl COMMAND...` sends one.
//!
//! What every backend answers (here): the desktop commands Yggdrasil's own tools use through yggdrasil-wm (wmctl.rs), and
//!   outputs                      one line per output: NAME WxH scale=S at=X,Y logical=WxH, then " power=off" for one that is
//!                                off (wlr-output-power) and " disabled" for one switched off (Settings, wlr-output-management)
//!                                and last " again" for one that `power NAME again` would take now
//!   scale NAME S                 change an output's scale
//!   power NAME on|off            switch an output on or off (as wlr-output-power does)
//!   power NAME again             switch it off, and on again once it is dark (outputpower.rs): for a screen the driver has left
//!                                frozen. Refused, with the reason, for a virtual screen, one that is off, copied, a copy, recorded
//!                                or streamed, for half a minute after it, and while the session is locked or another terminal
//!                                has the screens
//!   virtual-output add NAME WxH[@S[@HZ]] [alone]   a screen without a monitor, for a program that streams it (Sunshine); one of
//!                                that name takes the new size. alone: the other screens are off while it is there
//!   virtual-output remove NAME   it goes; the screens it kept off are on again, its windows on them (outputs.rs)
//!   shown NAME                   how long an output has shown the session, in milliseconds: 0 while it is off, another terminal's,
//!                                or covered by the lock screen, another program of ours or something the compositor draws over the
//!                                panels, the window switcher for one (outputs.rs `note_shown`)
//!   pointer-look, windows, focus, free, workspace, lock   what is shown and who has the keyboard (headless.rs lists them)
//!   main                         the main screen's name (outputs.rs: windows maximize and the switcher shows there; X11's
//!                                primary)
//!   switcher                     the window switcher while it is open: one line per card, "*" (chosen) or "-", the app ids
//!                                of its windows (comma separated), its place and size (empty when out of sight); tab separated
//!   hint                         the hint's line while one shows (Alt+Tab with no window open, Win+Tab), else nothing
//!   watch [panel]                the connection stays open and gets "desktops" whenever the desktops change. panel: the panel's
//!                                own, which also gets "start" for a tap of Super, "start-open" and "start-close" for three
//!                                fingers up and down on a touchpad, and "locked" and "unlocked"
//!   frame-times NAME             the connection stays open and gets a line for each page flip of the screen NAME, after the
//!                                header `frame-times NAME refresh_mhz=N` (frametimes.rs has the line); "error: no output
//!                                NAME" for a screen there is not
//!   next-keys [plain]            the connection stays open and gets one line when keys are pressed, which do nothing else then:
//!                                `shortcut` and them as shortcuts.conf has them; plain: `key` and the kernel's number of one
//!                                key. Only for the program whose window has the keyboard (nextkeys.rs)
//!   quit                         end the compositor
//! The headless backend adds its test commands (sizes, screens plugged in, screenshots, input made inside the compositor, the
//! clock: headless.rs). The hardware backend makes no input from here: only the devices give input there.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::state::{self, App};

/// A backend's own commands: None when it has no such command (the common ones are tried next).
pub type Extra<'a> = &'a mut dyn FnMut(&[&str], &mut App) -> Option<Result<Vec<String>, String>>;

/// The connections that `watch` the desktops (the panel), and the desktops they were last told of.
#[derive(Default)]
pub struct Control {
    watchers: Vec<Watcher>,
    desktops_seen: Option<(usize, usize, [usize; crate::state::WORKSPACES])>,
    /// Whether the watchers were last told a window is being moved ("move") or not ("moved").
    moving_told: bool,
    locked_told: bool,
}

struct Watcher {
    to: UnixStream,
    /// `watch panel`.
    panel: bool,
}

impl Control {
    /// After every pass of the loop: the watchers hear "desktops" when the desktops changed (the one shown, or how many windows
    /// one holds). Nothing is written while they stay as they were; a watcher that has gone (or stopped reading) is dropped.
    /// They also hear "move" when a window starts being moved by the pointer or a finger, and "moved" when that ends (YGG-145).
    /// The panel's own hears a tap of Super and the lock too (YGG-627); with no panel that hears it, its command is run.
    pub fn tell_watchers(&mut self, app: &mut App) {
        for line in std::mem::take(&mut app.for_panel) {
            if !self.tell(format!("{line}\n").as_bytes(), true) && line == "start" {
                app.spawn(crate::state::START);
            }
        }
        if app.locked != self.locked_told {
            self.locked_told = app.locked;
            self.tell(if app.locked { b"locked\n" } else { b"unlocked\n" }, true);
        }
        self.tell_all(app);
        app.panel_hears = self.watchers.iter().any(|w| w.panel);
    }

    /// Whether anybody heard it. A watcher that has gone (or stopped reading) is dropped.
    fn tell(&mut self, line: &[u8], panel_only: bool) -> bool {
        let mut heard = false;
        self.watchers.retain_mut(|w| {
            let mine = w.panel || !panel_only;
            let ok = !mine || w.to.write_all(line).is_ok();
            heard |= mine && ok;
            ok
        });
        heard
    }

    fn tell_all(&mut self, app: &App) {
        if self.watchers.is_empty() {
            return;
        }
        if app.moving != self.moving_told {
            self.moving_told = app.moving;
            let line: &[u8] = if app.moving { b"move\n" } else { b"moved\n" };
            self.tell(line, false);
        }
        let now = app.desktops_key();
        if self.desktops_seen == Some(now) {
            return;
        }
        self.desktops_seen = Some(now);
        self.tell(b"desktops\n", false);
    }

    /// One command from the control socket, answered on it: the backend's own (`extra`) first, then the common ones.
    pub fn serve(&mut self, stream: UnixStream, app: &mut App, extra: Extra, usage: &str) {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let mut line = String::new();
        let mut reader = BufReader::new(&stream).take(4096);
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        // the connection stays open, and gets a line for each flip of the screen (frametimes.rs)
        if let ["frame-times", name] = words[..] {
            match app.head(name).map(|hd| hd.output.current_mode().map_or(0, |m| m.refresh)) {
                Some(mhz) => {
                    app.frame_times.add(name, mhz, stream);
                }
                None => {
                    let mut s = &stream;
                    let _ = s.write_all(format!("error: no output {name}\n").as_bytes());
                }
            }
            return;
        }
        // the connection stays open, and gets a line "desktops" now and whenever they change (the panel's desktops wait on it)
        if let ["watch"] | ["watch", "panel"] = words[..] {
            let panel = words.len() == 2;
            let first: &[u8] = if panel && app.locked { b"desktops\nlocked\n" } else { b"desktops\n" };
            let mut s = &stream;
            if stream.set_nonblocking(true).is_ok() && s.write_all(first).is_ok() {
                if self.watchers.is_empty() {
                    self.desktops_seen = Some(app.desktops_key());
                }
                self.watchers.push(Watcher { to: stream, panel });
                app.panel_hears |= panel;
            }
            return;
        }
        // the connection stays open, and gets one line once keys are pressed (nextkeys.rs)
        if let ["next-keys"] | ["next-keys", "plain"] = words[..] {
            if let Err((mut to, why)) = app.tell_next_keys(stream, words.len() == 2) {
                let _ = to.write_all(format!("error: {why}\n").as_bytes());
            }
            return;
        }
        let answer = match command(&words, app, extra, usage) {
            Ok(lines) => lines.into_iter().map(|l| l + "\n").collect::<String>() + "ok\n",
            Err(e) => format!("error: {e}\n"),
        };
        let mut s = &stream;
        let _ = s.write_all(answer.as_bytes());
    }
}

/// Make the control socket (only this user may open it) and print its path. Its connections are served by the caller.
pub fn listen(runtime: &Path, socket: &str) -> Result<(UnixListener, PathBuf), String> {
    let ctl = runtime.join(format!("yggdrasil-compositor-{socket}.ctl"));
    let _ = std::fs::remove_file(&ctl);
    let listener = UnixListener::bind(&ctl).map_err(|e| format!("cannot make the control socket {}: {e}", ctl.display()))?;
    std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    println!("YGGDRASIL_COMPOSITOR_CTL={}", ctl.display());
    let _ = std::io::stdout().flush();
    Ok((listener, ctl))
}

/// The answer to one command: the tools' desktop commands (wmctl.rs), the backend's own, then the common ones.
fn command(words: &[&str], app: &mut App, extra: Extra, usage: &str) -> Result<Vec<String>, String> {
    if let Some(r) = crate::wmctl::command(words, app) {
        return r;
    }
    if let Some(r) = extra(words, app) {
        return r;
    }
    let output = |name: &str, app: &App| app.head(name).map(|hd| hd.output.clone()).ok_or_else(|| format!("no output {name}"));
    match words {
        ["outputs"] => Ok(app
            .heads
            .list
            .iter()
            .map(|hd| {
                let o = &hd.output;
                let m = o.current_mode().map(|m| m.size).unwrap_or_default();
                let l = state::logical_size(o);
                let at = o.current_location();
                format!(
                    "{} {}x{} scale={} at={},{} logical={}x{}{}{}{}",
                    o.name(),
                    m.w,
                    m.h,
                    o.current_scale().fractional_scale(),
                    at.x,
                    at.y,
                    l.w,
                    l.h,
                    if app.power.is_on(app.copied_by(o).unwrap_or(o)) { "" } else { " power=off" },
                    match hd.copies() {
                        Some(of) => format!(" copies={}", of.name()),
                        None if hd.enabled => String::new(),
                        None => " disabled".into(),
                    } + &hd.vrr.map(|v| format!(" vrr={}", v.word())).unwrap_or_default(),
                    if app.again_refused(&o.name()).is_none() { " again" } else { "" }
                )
            })
            .collect()),
        ["scale", name, s] => {
            let v = crate::headless::parse_scale(s).ok_or_else(|| format!("{s}: give a number from 0.25 to 8"))?;
            let mut want = app.head(name).ok_or_else(|| format!("no output {name}"))?.now();
            want.scale = v;
            app.configure_outputs(vec![(name.to_string(), want)], false)?;
            Ok(vec![])
        }
        ["pointer-look"] => Ok(vec![app.pointer_look()]),
        ["windows"] => Ok(app
            .window_infos()
            .into_iter()
            .map(|i| {
                let (title, app_id) = state::title_app(&i.window);
                let size = state::window_size(&i.window);
                let (title, app_id) = (crate::wmctl::field(&title), crate::wmctl::field(&app_id));
                format!("{app_id}\t{title}\t{},{}\t{}x{}\t{}\t{}", i.at.x, i.at.y, size.w, size.h, i.workspace + 1, i.states.join(","))
            })
            .collect()),
        ["focus"] => Ok(vec![app.focus_info()]),
        ["main"] => Ok(vec![app.output.name()]),
        ["switcher"] => Ok(app.switcher_info()),
        ["hint"] => Ok(app.hint_info()),
        ["held"] => Ok(app.held_sign.iter().flat_map(|s| s.words()).collect()),
        ["free"] => Ok(app
            .space
            .outputs()
            .map(|o| {
                let r = app.free_area(o);
                format!("{}\t{},{}\t{}x{}", o.name(), r.loc.x, r.loc.y, r.size.w, r.size.h)
            })
            .collect()),
        ["workspace"] => Ok(vec![(app.workspace() + 1).to_string()]),
        ["lock"] => {
            let mut lines = vec![if app.locked { "locked" } else { "unlocked" }.to_string()];
            for (o, size) in app.lock_infos() {
                let (w, hh) = size.map(|s| (s.w, s.h)).unwrap_or((0, 0));
                lines.push(format!("{}\t{w}x{hh}", o.name()));
            }
            Ok(lines)
        }
        ["power", name, "again"] => {
            app.turn_again(name)?;
            Ok(vec![])
        }
        ["power", name, on] => {
            let o = output(name, app)?;
            let on = match *on {
                "on" => true,
                "off" => false,
                v => return Err(format!("{v}: on, off or again")),
            };
            app.set_output_power(&o, on);
            Ok(vec![])
        }
        ["virtual-output", "add", name, spec, rest @ ..] if rest.is_empty() || rest == ["alone"] => {
            let s = crate::headless::parse_output(spec);
            let s = s.ok_or_else(|| format!("{spec}: give WIDTHxHEIGHT, WIDTHxHEIGHT@SCALE or WIDTHxHEIGHT@SCALE@HZ"))?;
            app.add_virtual(name, &s, !rest.is_empty())?;
            Ok(vec![])
        }
        ["virtual-output", "remove", name] => {
            app.remove_virtual(name)?;
            Ok(vec![])
        }
        ["shown", name] => {
            // (a command before this one, in the same pass of the loop, may have changed it)
            app.note_shown();
            let since = app.head(name).ok_or_else(|| format!("no output {name}"))?.shown_since;
            Ok(vec![since.map_or(0, |t| t.elapsed().as_millis()).to_string()])
        }
        ["quit"] => {
            app.quit();
            Ok(vec![])
        }
        [] => Err("no command".into()),
        _ => Err(format!("unknown command {:?} ({usage})", words.join(" "))),
    }
}

/// `yggdrasil-compositor ctl [--socket PATH] COMMAND...`: send one command to a running compositor and print the answer. The
/// socket is --socket, else $YGGDRASIL_COMPOSITOR_CTL, else the only one in $XDG_RUNTIME_DIR. Exit 0 on "ok", 1 on an error,
/// 2 when no compositor was found. The streams (`frame-times NAME`, `watch`) print each line as it comes until the compositor
/// ends them (or the reader goes), with no time limit.
pub fn ctl(args: &[String]) -> i32 {
    let (path, words): (Option<PathBuf>, &[String]) = match args {
        [flag, p, rest @ ..] if flag == "--socket" => (Some(PathBuf::from(p)), rest),
        _ => (None, args),
    };
    let path = path.or_else(|| std::env::var_os("YGGDRASIL_COMPOSITOR_CTL").map(PathBuf::from)).or_else(|| {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
        let found: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("yggdrasil-compositor-") && n.ends_with(".ctl"))
            })
            .collect();
        (found.len() == 1).then(|| found[0].clone())
    });
    let Some(path) = path else {
        eprintln!("yggdrasil-compositor ctl: no compositor found (give --socket PATH or YGGDRASIL_COMPOSITOR_CTL)");
        return 2;
    };
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("yggdrasil-compositor ctl: {}: {e}", path.display());
            return 2;
        }
    };
    let streams = matches!(words.first().map(String::as_str), Some("frame-times" | "watch" | "next-keys"));
    let _ = stream.set_read_timeout((!streams).then_some(Duration::from_secs(30)));
    if stream.write_all(format!("{}\n", words.join(" ")).as_bytes()).is_err() {
        return 2;
    }
    if streams {
        let mut out = std::io::stdout().lock();
        for line in BufReader::new(&stream).lines() {
            let Ok(line) = line else { break };
            if let Some(e) = line.strip_prefix("error: ") {
                eprintln!("yggdrasil-compositor ctl: {e}");
                return 1;
            }
            if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
        return 0;
    }
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    let mut lines: Vec<&str> = answer.lines().collect();
    match lines.pop() {
        Some("ok") => {
            for l in lines {
                println!("{l}");
            }
            0
        }
        Some(e) => {
            eprintln!("yggdrasil-compositor ctl: {}", e.trim_start_matches("error: "));
            1
        }
        None => {
            eprintln!("yggdrasil-compositor ctl: no answer");
            1
        }
    }
}
