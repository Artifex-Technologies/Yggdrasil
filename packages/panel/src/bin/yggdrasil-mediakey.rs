//! yggdrasil-mediakey KEY: what the multimedia keys do, for the session's key bindings: the sound output and the microphone
//! (wpctl), the music player that counts (MPRIS: the one the panel shows) and the screen brightness (brightnessctl). The same
//! calls, output and exit codes as the shell script of the same name, but for the player.

use std::collections::HashMap;
use std::future::Future;
use std::process::{Command, Stdio};
use std::time::Duration;

use async_io::Timer;
use futures_lite::{future, StreamExt};
use zbus::message::Type;
use zbus::{Connection, MessageStream};

#[path = "../players.rs"]
mod players;
use players::{Said, Standing, Status};

const USAGE: &str = "\
# yggdrasil-mediakey KEY: what the multimedia keys do, for the session's key bindings.
#
#   volume-up | volume-down | mute            the sound output (PipeWire, wpctl); the panel shows its own volume pop-up
#   mic-mute                                   the microphone
#   play-pause | next | previous | stop        the music player that plays, or played last (MPRIS): the one the panel shows
#   brightness-up | brightness-down            the screen brightness, 5 % a press (brightnessctl when installed, else
#                                              the backlight through logind, which the person at the computer may set)
#   brightness-set PERCENT                     the screen brightness at that percentage (the same way; quick settings' slider)
#   display                                    the screens' settings (Settings > Displays)
#   airplane                                   every radio off (Wi-Fi, Bluetooth), or all back on (rfkill), and says which
#   notifications                              the notification list
#   favorite                                   the star key: what ~/.config/yggdrasil/keys.conf says (`favorite = ...`):
#                                              sarina (the default), notifications, screenshot, app:DESKTOP-ID or none
# Example (~/.config/yggdrasil/shortcuts.conf):  XF86AudioRaiseVolume = exec yggdrasil-mediakey volume-up
";

fn main() {
    let key = std::env::args().nth(1).unwrap_or_default();
    let code = match key.as_str() {
        "volume-up" => run(&["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "5%+"]),
        "volume-down" => run(&["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"]),
        "mute" => run(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]),
        "mic-mute" => run(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"]),
        "play-pause" => mpris("PlayPause"),
        "next" => mpris("Next"),
        "previous" => mpris("Previous"),
        "stop" => mpris("Stop"),
        "brightness-up" => brightness(Change::Step(5)),
        "brightness-down" => brightness(Change::Step(-5)),
        "brightness-set" => match std::env::args().nth(2).and_then(|p| p.trim_end_matches('%').parse::<u32>().ok()) {
            Some(p) => brightness(Change::To(p.min(100))),
            None => {
                eprint!("{USAGE}");
                2
            }
        },
        "display" => run(&["yggdrasil-settings", "displays"]),
        "airplane" => airplane(),
        "notifications" => run(&["yggdrasil-panelctl", "notifications"]),
        "favorite" => favorite(),
        _ => {
            eprint!("{USAGE}");
            2
        }
    };
    std::process::exit(code)
}

/// A change of the screen brightness: some percent up or down, or to a percentage.
#[derive(Clone, Copy)]
enum Change {
    Step(i32),
    To(u32),
}

/// The screen brightness changed. brightnessctl when it is installed; otherwise the built-in screen's backlight
/// (/sys/class/backlight) set through logind's Session.SetBrightness, which lets the person at the computer change it without a
/// password and needs nothing installed (a laptop had no brightnessctl, so its brightness keys did nothing, 2026-11-13).
fn brightness(change: Change) -> i32 {
    let arg = match change {
        Change::Step(step) => format!("{}%{}", step.abs(), if step >= 0 { "+" } else { "-" }),
        Change::To(p) => format!("{p}%"),
    };
    match Command::new("brightnessctl").args(["set", &arg]).stdout(Stdio::null()).status() {
        Ok(s) if s.success() => return 0,
        Ok(_) | Err(_) => {}
    }
    let Some((name, now, max)) = backlight(std::path::Path::new("/sys/class/backlight")) else {
        eprintln!("yggdrasil-mediakey: no screen backlight to change");
        return 1;
    };
    let value = match change {
        Change::Step(step) => stepped(now, max, step),
        Change::To(p) => at_percent(max, p),
    };
    let mut c = Command::new("busctl");
    c.args([
        "call",
        "org.freedesktop.login1",
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.login1.Session",
        "SetBrightness",
        "ssu",
        "backlight",
        &name,
        &value.to_string(),
    ])
    .stdout(Stdio::null());
    status(&mut c)
}

/// The backlight to change: a laptop panel's own (raw: intel_backlight, amdgpu_bl0...) before the firmware's (acpi_video0),
/// with its brightness now and its most.
fn backlight(root: &std::path::Path) -> Option<(String, u32, u32)> {
    let mut found: Vec<(u8, String, u32, u32)> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let d = e.path();
            let read = |f: &str| std::fs::read_to_string(d.join(f)).ok().map(|s| s.trim().to_string());
            let max: u32 = read("max_brightness")?.parse().ok().filter(|&m| m > 0)?;
            let now: u32 = read("brightness")?.parse().ok()?;
            let rank = match read("type").as_deref() {
                Some("raw") => 0,
                Some("platform") => 1,
                _ => 2,
            };
            Some((rank, e.file_name().to_string_lossy().into_owned(), now, max))
        })
        .collect();
    found.sort();
    found.into_iter().next().map(|(_, n, now, max)| (n, now, max))
}

/// `percent` of `max`, never quite off (1 % at least, as `stepped`).
fn at_percent(max: u32, percent: u32) -> u32 {
    ((max as u64 * percent.min(100) as u64 / 100) as u32).max((max / 100).max(1)).min(max)
}

/// `step` percent of `max` up or down from `now`, never quite off (1 % at least, so a dark screen can be found again).
fn stepped(now: u32, max: u32, step: i32) -> u32 {
    let delta = (max as i64 * step.unsigned_abs() as i64 / 100).max(1);
    let floor = (max as i64 / 100).max(1);
    let v = if step >= 0 { now as i64 + delta } else { now as i64 - delta };
    v.clamp(floor, max as i64) as u32
}

/// What the star key (F12 on a ThinkPad) is set to do, from keys.conf's `favorite = ...` line.
#[derive(Debug, PartialEq)]
enum Favorite {
    Sarina,
    Notifications,
    Screenshot,
    App(String),
    Nothing,
}

fn parse_favorite(conf: &str) -> Favorite {
    let v = conf
        .lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "favorite")
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default();
    match v.as_str() {
        "notifications" => Favorite::Notifications,
        "screenshot" => Favorite::Screenshot,
        "none" => Favorite::Nothing,
        a if a.starts_with("app:") => {
            let id = a[4..].trim().trim_end_matches(".desktop");
            // a desktop file id: letters, digits, dots, dashes and underscores only (it becomes an argument)
            if !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
                Favorite::App(id.to_string())
            } else {
                Favorite::Sarina
            }
        }
        _ => Favorite::Sarina,
    }
}

fn favorite() -> i32 {
    let conf = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .map(|d| std::fs::read_to_string(d.join("yggdrasil/keys.conf")).unwrap_or_default())
        .unwrap_or_default();
    match parse_favorite(&conf) {
        // as a tap of Super+S: a hands-free conversation, and a second press ends it
        Favorite::Sarina => run(&["yggdrasil-panelctl", "ask-press"]),
        Favorite::Notifications => run(&["yggdrasil-panelctl", "notifications"]),
        Favorite::Screenshot => run(&["yggdrasil-shot"]),
        Favorite::App(id) => run(&["gtk-launch", &id]),
        Favorite::Nothing => 0,
    }
}

/// Airplane mode: when any radio is on, every one goes off; when all are off, all come back. `rfkill` (the person at the
/// computer may switch radios), then a notification says which.
fn airplane() -> i32 {
    let list = Command::new("rfkill").args(["-n", "-o", "SOFT"]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string());
    let any_on = list.map(|l| l.lines().any(|s| s.trim() == "unblocked")).unwrap_or(true);
    let code = run(&["rfkill", if any_on { "block" } else { "unblock" }, "all"]);
    let (title, body) = if any_on {
        ("Airplane mode on", "Wi-Fi and Bluetooth are off. Press the key again to turn them back on.")
    } else {
        ("Airplane mode off", "Wi-Fi and Bluetooth are on again.")
    };
    let icon = if any_on { "airplane-mode-symbolic" } else { "network-wireless-symbolic" };
    let _ = Command::new("notify-send").args(["-a", "Airplane mode", "-i", icon, title, body]).stdout(Stdio::null()).status();
    code
}

/// So long is waited for the panel, and for what the players say of themselves: a key acts at once.
const AT_ONCE: Duration = Duration::from_millis(500);
/// And so long for the player to do it.
const DONE: Duration = Duration::from_secs(5);

/// This method of the player that counts: nothing (exit 0) when there is none.
fn mpris(method: &str) -> i32 {
    match zbus::block_on(press(method)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("yggdrasil-mediakey: {e}");
            1
        }
    }
}

async fn press(method: &str) -> Result<(), String> {
    // (without a session bus there is no player)
    let Some(Ok(bus)) = within(DONE, Connection::session()).await else { return Ok(()) };
    // the player the panel shows; what the players say themselves when it does not answer, or knows of none
    let panel = "org.yggdrasil.Panel";
    let shown = within(AT_ONCE, bus.call_method(Some(panel), "/Panel", Some(panel), "MediaPlayer", &())).await;
    let shown = shown.and_then(Result::ok).and_then(|m| players::read::<String>(&m)).filter(|p| !p.is_empty());
    let Some(player) = (match shown {
        Some(player) => Some(player),
        None => by_themselves(&bus).await.map_err(|e| e.to_string())?,
    }) else {
        return Ok(());
    };
    let done = bus.call_method(Some(player.as_str()), players::OBJECT, Some(players::PLAYER), method, &());
    match within(DONE, done).await {
        Some(Ok(_)) => Ok(()),
        Some(Err(e)) => Err(format!("{player}: {e}")),
        None => Err(format!("{player}: no answer")),
    }
}

/// The player that counts by what they say of themselves. All are asked at once, and one that does not answer comes last.
async fn by_themselves(bus: &Connection) -> zbus::Result<Option<String>> {
    let driver = "org.freedesktop.DBus";
    let list = bus.call_method(Some(driver), "/org/freedesktop/DBus", Some(driver), "ListNames", &());
    let Some(list) = within(AT_ONCE, list).await else { return Ok(None) };
    let names: Vec<String> = players::read(&list?).unwrap_or_default();
    let mut heard = MessageStream::from(bus);
    let (mut all, mut asked) = (vec![], HashMap::new());
    for name in names.into_iter().filter(|n| players::is_player(n)).take(players::CROWD) {
        let question = players::question(&name)?;
        asked.insert(question.primary_header().serial_num(), all.len());
        all.push((Standing::default(), name));
        bus.send(&question).await?;
    }
    let answers = async {
        while !asked.is_empty() {
            let Some(Ok(m)) = heard.next().await else { return };
            let head = m.header();
            let Some(n) = head.reply_serial().and_then(|number| asked.remove(&number)) else { continue };
            let said = players::read::<Said>(&m).filter(|_| m.message_type() == Type::MethodReturn);
            if let (Some(said), Some(from)) = (said, head.sender()) {
                all[n].0 = Standing::new(said.status == Some(Status::Playing), &said.track.unwrap_or_default().title, 0, from);
            }
        }
    };
    within(AT_ONCE, answers).await;
    Ok(players::counts(all))
}

/// What comes of this in that time.
async fn within<T>(time: Duration, what: impl Future<Output = T>) -> Option<T> {
    let late = async {
        Timer::after(time).await;
        None
    };
    future::or(async { Some(what.await) }, late).await
}

fn run(argv: &[&str]) -> i32 {
    status(Command::new(argv[0]).args(&argv[1..]))
}

/// The exit status as the shell gives it: the code, 128 + a signal, 127 when the program is not there.
fn status(c: &mut Command) -> i32 {
    match c.status() {
        Ok(s) => s.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&s).unwrap_or(0)),
        Err(e) => {
            let prog = c.get_program().to_string_lossy().into_owned();
            if e.kind() == std::io::ErrorKind::NotFound {
                eprintln!("yggdrasil-mediakey: {prog}: not found");
                127
            } else {
                eprintln!("yggdrasil-mediakey: {prog}: {e}");
                126
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_steps_and_never_goes_quite_dark() {
        assert_eq!(stepped(48000, 96000, 5), 52800);
        assert_eq!(stepped(48000, 96000, -5), 43200);
        assert_eq!(stepped(96000, 96000, 5), 96000);
        assert_eq!(stepped(2000, 96000, -5), 960, "1 % at least");
        assert_eq!(stepped(0, 7, 5), 1);
        assert_eq!(at_percent(96000, 40), 38400, "quick settings' slider");
        assert_eq!(at_percent(96000, 0), 960, "1 % at least");
        assert_eq!(at_percent(7, 100), 7);
    }

    #[test]
    fn the_panels_own_backlight_comes_first() {
        let root = std::env::temp_dir().join(format!("ygg-bl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (n, t, now, max) in [("acpi_video0", "firmware", "50", "100"), ("intel_backlight", "raw", "48000", "96000")] {
            let d = root.join(n);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("type"), t).unwrap();
            std::fs::write(d.join("brightness"), now).unwrap();
            std::fs::write(d.join("max_brightness"), max).unwrap();
        }
        assert_eq!(backlight(&root), Some(("intel_backlight".into(), 48000, 96000)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_star_key_does_what_keys_conf_says() {
        assert_eq!(parse_favorite(""), Favorite::Sarina);
        assert_eq!(parse_favorite("# x\nfavorite = notifications\n"), Favorite::Notifications);
        assert_eq!(parse_favorite("favorite=screenshot"), Favorite::Screenshot);
        assert_eq!(parse_favorite("favorite = app:icarus.desktop"), Favorite::App("icarus".into()));
        assert_eq!(parse_favorite("favorite = app:--exec=boom;rm"), Favorite::Sarina, "not a desktop id");
        assert_eq!(parse_favorite("favorite = app:-x"), Favorite::Sarina, "not an option");
        assert_eq!(parse_favorite("favorite = none"), Favorite::Nothing);
    }
}
