//! The built-in shortcut table (src/shortcuts.rs) on the headless backend: every
//! key that starts a program starts its command line (stand-ins on the compositor's PATH write down how they were
//! called; nothing real runs), the window keys do what the session's yggdrasil-close and yggdrasil-snap do, a modifier tapped on
//! its own (Super: the start menu, Ctrl: Find my mouse) runs on its release and still reaches the program, held volume keys
//! repeat, Super+Shift+M shows the minimized windows, and the control socket lists the bindings with the session's words.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;
use wayland_client::Proxy;

const BLUE: u32 = 0xff0000ff;
const YELLOW: u32 = 0xffffff00;

/// The programs the session's shortcuts start; each stand-in writes its name and arguments to `called` in the test's folder.
const PROGRAMS: [&str; 15] = [
    "yggdrasil-panelctl",
    "yggdrasil-clipboard",
    "minos",
    "yggdrasil-settings",
    "ghostty",
    "loginctl",
    "yggdrasil-taskmanager",
    "yggdrasil-shot",
    "yggdrasil-colorpicker",
    "yggdrasil-zoom",
    "yggdrasil-screen-reader",
    "yggdrasil-osk",
    "yggdrasil-mediakey",
    "yggdrasil-lock",
    "yggdrasil-logout",
];

/// A compositor whose PATH holds only the stand-ins (a command it would find nowhere else does nothing).
fn with_stand_ins(args: &[&str]) -> (Compositor, Called) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let bin = std::env::temp_dir().join(format!("ygg-keys-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin).unwrap();
    let log = bin.join("called");
    for p in PROGRAMS {
        let f = bin.join(p);
        // shell built-ins only: nothing else is on this PATH
        write_script(&f, &format!("#!/bin/sh\necho \"${{0##*/}} $*\" >> '{}'\n", log.display()));
    }
    let comp = Compositor::start_env(args, &[("PATH", bin.to_str().unwrap())], |_| {});
    (comp, Called(log))
}

/// The stand-ins' log; their folder goes when the test is done (the temporary folder is memory).
struct Called(PathBuf);

impl std::ops::Deref for Called {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Called {
    fn drop(&mut self) {
        if let Some(bin) = self.0.parent() {
            let _ = std::fs::remove_dir_all(bin);
        }
    }
}

/// A fontconfig file that finds no fonts (no text drawn: the pictures are the same on every machine), in Cargo's folder for
/// test files; written once, whole (a new file renamed over), as tests running at once read it.
fn no_fonts() -> &'static Path {
    static FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FILE.get_or_init(|| {
        let f = Path::new(env!("CARGO_TARGET_TMPDIR")).join("nofonts.conf");
        let tmp = f.with_extension(format!("conf.{}", std::process::id()));
        std::fs::write(&tmp, "<?xml version=\"1.0\"?><fontconfig></fontconfig>\n").unwrap();
        std::fs::rename(&tmp, &f).unwrap();
        f
    })
}

fn calls(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log).unwrap_or_default().lines().map(|l| l.trim_end().to_string()).collect()
}

/// Press `keys` (a combination for the control socket's `key`) and wait until one more call was written down: that call.
fn runs(comp: &Compositor, log: &Path, keys: &str) -> String {
    let before = calls(log).len();
    comp.must(&format!("key {keys}"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = calls(log);
        if now.len() > before {
            std::thread::sleep(Duration::from_millis(30));
            let now = calls(log);
            assert_eq!(now.len(), before + 1, "{keys} ran one command: {:?}", &now[before..]);
            return now[before].clone();
        }
        assert!(Instant::now() < deadline, "{keys} ran nothing");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Press `keys` and make sure nothing ran.
fn runs_nothing(comp: &Compositor, log: &Path, keys: &str) {
    let before = calls(log).len();
    comp.must(&format!("key {keys}"));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(calls(log)[before..], [] as [String; 0], "{keys} runs nothing");
}

#[test]
fn every_key_runs_what_it_runs_in_the_session() {
    let _l = limit(90, "the session's keys");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    for (keys, called) in [
        ("super+n", "yggdrasil-panelctl notifications"),
        ("super+b", "yggdrasil-panelctl keyboard"),
        ("super+s", "yggdrasil-panelctl ask-press"),
        ("ctrl+alt+s", "yggdrasil-panelctl ask-press"),
        ("super+v", "yggdrasil-clipboard"),
        ("super+c", "yggdrasil-panelctl calendar"),
        ("super+e", "minos"),
        ("super+i", "yggdrasil-settings"),
        ("super+Return", "ghostty"),
        ("super+l", "loginctl lock-session"),
        ("ctrl+shift+Escape", "yggdrasil-taskmanager"),
        ("Print", "yggdrasil-shot"),
        ("super+shift+s", "yggdrasil-shot"),
        ("super+shift+t", "yggdrasil-shot --text"),
        ("super+shift+c", "yggdrasil-colorpicker"),
        ("super+ctrl+shift+m", "yggdrasil-colorpicker --ruler"),
        ("super+slash", "yggdrasil-panelctl shortcuts"),
        ("super+alt+equal", "yggdrasil-zoom in"),
        ("super+alt+minus", "yggdrasil-zoom out"),
        ("super+alt+0", "yggdrasil-zoom off"),
        ("super+alt+s", "yggdrasil-screen-reader"),
        // the on-screen keyboard (wvkbd through yggdrasil-osk, which shows it or hides it again: YGG-32)
        ("super+ctrl+o", "yggdrasil-osk"),
        ("super+shift+z", "yggdrasil-panelctl zones"),
        ("XF86AudioRaiseVolume", "yggdrasil-mediakey volume-up"),
        ("XF86AudioLowerVolume", "yggdrasil-mediakey volume-down"),
        ("XF86AudioMute", "yggdrasil-mediakey mute"),
        ("XF86AudioMicMute", "yggdrasil-mediakey mic-mute"),
        ("XF86AudioPlay", "yggdrasil-mediakey play-pause"),
        ("XF86AudioPause", "yggdrasil-mediakey play-pause"),
        ("XF86AudioNext", "yggdrasil-mediakey next"),
        ("XF86AudioPrev", "yggdrasil-mediakey previous"),
        ("XF86AudioStop", "yggdrasil-mediakey stop"),
        ("XF86MonBrightnessUp", "yggdrasil-mediakey brightness-up"),
        ("XF86MonBrightnessDown", "yggdrasil-mediakey brightness-down"),
        ("XF86PowerOff", "yggdrasil-logout power-button"),
        // a modifier on its own: Super is the start menu, either Ctrl a tap of Find my mouse
        ("super", "yggdrasil-panelctl start"),
        ("rsuper", "yggdrasil-panelctl start"),
        ("ctrl", "yggdrasil-panelctl cursor-tap"),
        ("rctrl", "yggdrasil-panelctl cursor-tap"),
    ] {
        assert_eq!(runs(&comp, &log, keys), called, "{keys}");
    }
    // not a tap: another key between the press and the release
    runs_nothing(&comp, &log, "super+ctrl");
    runs_nothing(&comp, &log, "ctrl+a");
    runs_nothing(&comp, &log, "super+x");
}

/// YGG-627: a panel that listens hears a tap of either Super key and the lock itself, and no program is started for it. One that
/// only watches the desktops, as an older panel does, hears neither, and its command is run; so it is once the panel has gone.
#[test]
fn a_listening_panel_hears_super_and_the_lock_itself() {
    use std::io::{BufRead, BufReader, Write};
    let _l = limit(90, "the panel's connection");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let watch = |command: &str| {
        let mut s = std::os::unix::net::UnixStream::connect(&comp.ctl).unwrap();
        s.write_all(command.as_bytes()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        BufReader::new(s)
    };
    let next = |r: &mut BufReader<std::os::unix::net::UnixStream>| {
        let mut line = String::new();
        r.read_line(&mut line).map(|_| line.trim_end().to_string()).unwrap_or_else(|e| format!("nothing: {e}"))
    };
    let mut older = watch("watch\n");
    assert_eq!(next(&mut older), "desktops");
    assert_eq!(runs(&comp, &log, "super"), "yggdrasil-panelctl start", "an older panel");
    let mut panel = watch("watch panel\n");
    assert_eq!(next(&mut panel), "desktops");
    for keys in ["super", "rsuper"] {
        runs_nothing(&comp, &log, keys);
        assert_eq!(next(&mut panel), "start", "{keys}");
    }
    runs_nothing(&comp, &log, "super+x");
    assert_eq!(runs(&comp, &log, "super+n"), "yggdrasil-panelctl notifications");
    let mut l = Locker::ask(&comp);
    assert_eq!(next(&mut panel), "locked", "and nothing for Super with another key");
    let mut late = watch("watch panel\n");
    assert_eq!([next(&mut late), next(&mut late)], ["desktops", "locked"], "a panel that starts meanwhile");
    l.until_told();
    runs_nothing(&comp, &log, "super");
    l.unlock(&comp);
    assert_eq!([next(&mut panel), next(&mut late)], ["unlocked", "unlocked"], "Super opens nothing over the lock");
    older.get_ref().set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    assert!(next(&mut older).starts_with("nothing"), "only the desktops are for others");
    drop((panel, late));
    assert_eq!(runs(&comp, &log, "super"), "yggdrasil-panelctl start", "the panel has gone");
}

/// Ctrl held for a press of the mouse or a finger (to pick one more thing) is not a tap of Ctrl on its own. (The pen's:
/// tests/tablet.rs.)
#[test]
fn ctrl_held_for_a_press_is_no_tap_of_ctrl() {
    let _l = limit(60, "Ctrl and a press");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    for (press, release) in [("press", "release"), ("touch-down 0 400 300", "touch-up 0")] {
        let before = calls(&log).len();
        comp.must("key-down ctrl");
        comp.must(press);
        comp.must(release);
        comp.must("key-up ctrl");
        comp.must("key super+n");
        comp.wait(5, "what Super+N starts", |_| calls(&log)[before..].iter().any(|l| l.ends_with("notifications")));
        assert_eq!(calls(&log)[before..], ["yggdrasil-panelctl notifications"], "{press}: the next thing started");
    }
}

/// The key, click or turn of the wheel that lights dark screens does nothing else, and its release is not heard either; the next one
/// counts. The window knows of a modifier, but what is pressed with it belongs to the same moment. Media keys work in the dark. (The
/// touchscreen's two taps: tests/laptop.rs.)
#[test]
fn what_lights_a_dark_screen_does_nothing_else() {
    let _l = limit(60, "input on a dark screen");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    let at = comp.window("test.w").unwrap().at;
    comp.must(&format!("pointer {} {}", at.0 + 30, at.1 + 40));
    comp.must("click");
    c.until("a click in the light", |s| !s.buttons.is_empty());
    let lit = |comp: &Compositor| !comp.must("outputs").iter().any(|l| l.contains("power=off"));
    // (without Ctrl and Super, in the kernel's numbers)
    let heard = |s: &State| (s.keys.iter().filter(|k| ![29, 125].contains(&k.1)).count(), s.buttons.len(), s.axis.len());
    for (does, next) in [("click", "click"), ("wheel 1", "wheel 1"), ("key b", "key b"), ("key ctrl+b", "key b"), ("key super+n", "key b")]
    {
        comp.must("power HEADLESS-1 off");
        c.roundtrip();
        c.state.keys.clear();
        c.state.buttons.clear();
        c.state.axis.clear();
        comp.must(does);
        assert!(lit(&comp), "{does}: the screen is on");
        c.roundtrip();
        assert_eq!(heard(&c.state), (0, 0, 0), "{does}: heard in the dark");
        comp.must(next);
        c.until(&format!("{next} after {does}"), |s| heard(s) != (0, 0, 0));
    }
    for alone in ["super", "ctrl"] {
        comp.must("power HEADLESS-1 off");
        comp.must(&format!("key {alone}"));
        assert!(lit(&comp), "{alone} lights it");
    }
    comp.must("power HEADLESS-1 off");
    // (the first program that starts at all: no shortcut and no tap before it)
    assert_eq!(runs(&comp, &log, "XF86AudioMute"), "yggdrasil-mediakey mute");
    assert_eq!(calls(&log).len(), 1, "{:?}", calls(&log));
    comp.must("power HEADLESS-1 on");
    assert_eq!(runs(&comp, &log, "super+n"), "yggdrasil-panelctl notifications");
    assert_eq!(runs(&comp, &log, "super"), "yggdrasil-panelctl start");
}

#[test]
fn taps_and_untaken_keys_still_reach_the_program() {
    let _l = limit(60, "taps reach the program");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (300, 200), BLUE);
    c.until("the keyboard", |s| s.kb_focus.is_some());
    assert_eq!(runs(&comp, &log, "super"), "yggdrasil-panelctl start");
    assert_eq!(runs(&comp, &log, "ctrl"), "yggdrasil-panelctl cursor-tap");
    comp.must("key ctrl+c");
    c.roundtrip();
    let keys: Vec<u32> = c.state.keys.iter().map(|(_, k)| *k).collect();
    // Super and Ctrl on their own (their binds do not take the key), then Ctrl+C for the program
    assert_eq!(keys, [125, 29, 29, 46], "{keys:?}");
    // a shortcut takes its key: Super+N's N never reaches the program
    let before = c.state.keys.len();
    assert_eq!(runs(&comp, &log, "super+n"), "yggdrasil-panelctl notifications");
    c.roundtrip();
    let keys: Vec<u32> = c.state.keys[before..].iter().map(|(_, k)| *k).collect();
    assert_eq!(keys, [125]);
}

/// What the control socket's `next-keys` says next, asked by this process (whose window the tests' clients open).
fn next_keys(comp: &Compositor, plain: bool) -> yggdrasil_wm::nextkeys::NextKeys {
    let k = yggdrasil_wm::nextkeys::NextKeys::ask(&comp.ctl, plain, || {}).unwrap();
    // (the compositor takes one connection after the other: this one's turn is over once the next is answered)
    comp.must("focus");
    k
}

/// Settings records a shortcut: keys that would do something, or are a program's, are only told, and the next ones are as ever.
#[test]
fn the_next_shortcut_is_told_and_does_nothing() {
    use yggdrasil_wm::nextkeys::Heard;
    let _l = limit(60, "the next keys");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (300, 200), BLUE);
    c.until("the keyboard", |s| s.kb_focus.is_some());
    let told = |keys: &str, plain: bool| {
        let k = next_keys(&comp, plain);
        assert_eq!(k.heard(), None);
        comp.must(&format!("key {keys}"));
        comp.wait(5, "the answer", |_| k.heard().is_some());
        k.heard().unwrap()
    };
    assert_eq!(told("super+n", false), Heard::Shortcut("Super+n".into()));
    assert_eq!(told("ctrl+shift+alt+a", false), Heard::Shortcut("Ctrl+Alt+Shift+a".into()));
    assert_eq!(told("super+q", false), Heard::Shortcut("Super+q".into()));
    // one key by itself: whatever it is, and what is held with it does not count
    assert_eq!(told("capslock", true), Heard::Key(58));
    assert_eq!(told("super", true), Heard::Key(125));
    assert_eq!(told("escape", true), Heard::Key(1));
    c.roundtrip();
    assert!(c.state.keys.is_empty(), "the program heard {:?}", c.state.keys);
    assert!(!c.state.wins[w.index].close_asked && calls(&log).is_empty(), "{:?}", calls(&log));
    // a modifier alone is no shortcut yet; who asks no longer gets nothing, and the keys work
    let k = next_keys(&comp, false);
    comp.must("key ctrl");
    comp.must("key super");
    assert_eq!(k.heard(), None);
    drop(k);
    assert_eq!(runs(&comp, &log, "super+n"), "yggdrasil-panelctl notifications");
    assert_eq!(calls(&log).len(), 1, "{:?}", calls(&log));
    comp.must("key b");
    c.roundtrip();
    assert_eq!(c.state.keys.last().map(|(_, k)| *k), Some(48));
}

/// Nobody listens in: only the process whose window has the keyboard is told, for as long as it has it.
#[test]
fn the_next_keys_are_only_for_who_has_the_keyboard() {
    use yggdrasil_wm::nextkeys::Heard;
    let _l = limit(60, "whose keys they are");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let nobody = |what: &str| {
        let k = next_keys(&comp, true);
        comp.wait(5, what, |_| k.heard() == Some(Heard::Nothing));
    };
    nobody("no window at all");
    let mut c = comp.connect();
    let w = c.window("test.w", "W");
    c.draw(&w, (300, 200), BLUE);
    comp.wait(5, "the keyboard", |c| c.focus().starts_with("window"));
    // another process (this test's own program for the control socket)
    let mut other = std::process::Command::new(env!("CARGO_BIN_EXE_yggdrasil-compositor"));
    let other = other.args(["ctl", "--socket"]).arg(&comp.ctl).args(["next-keys", "plain"]).output().unwrap();
    assert_eq!(other.status.code(), Some(1), "{}", String::from_utf8_lossy(&other.stderr));
    // a panel takes the keyboard: the key is the panel's, and the question is over
    let k = next_keys(&comp, true);
    let pop = c.layer_with(0, Layer::Overlay, "test-pop", Anchor::Top, (300, 200), 0, KeyboardInteractivity::Exclusive);
    c.draw_layer(&pop, YELLOW);
    comp.wait(5, "the panel has the keyboard", |c| c.focus().starts_with("layer"));
    comp.must("key a");
    comp.wait(5, "nothing for the window", |_| k.heard() == Some(Heard::Nothing));
    pop.layer.destroy();
    pop.surface.destroy();
    c.roundtrip();
    comp.wait(5, "the window again", |c| c.focus().starts_with("window"));
    // the lock
    let k = next_keys(&comp, true);
    let _lock = Locker::ask(&comp);
    comp.wait(5, "locked", |c| c.must("lock")[0] == "locked");
    comp.must("key a");
    comp.wait(5, "nothing on the lock screen", |_| k.heard() == Some(Heard::Nothing));
    nobody("the lock screen's keys");
    assert!(calls(&log).is_empty());
}

#[test]
fn shortcuts_as_settings_changes_them() {
    let _l = limit(60, "the shortcuts that can be changed");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let line = |keys: &str| -> Vec<String> {
        let all = comp.must("shortcuts").into_iter();
        all.filter(|l| l.split('\t').next() == Some(keys)).map(|l| l.split_once('\t').unwrap().1.to_string()).collect()
    };
    assert_eq!(line("Super+e"), ["exec minos\tFiles (Minos)\t-\t-"]);
    assert_eq!(line("Super+Super_L"), ["start\tStart menu\trelease\t-"]);
    let file = comp.dir.join("home/.config/yggdrasil/shortcuts.conf");
    let new = yggdrasil_conf::shortcuts::changed(b"", &[], &[("Super+e".into(), "none".into()), ("Super+y".into(), "exec minos".into())]);
    std::fs::write(&file, new).unwrap();
    comp.must("reload");
    assert_eq!(line("Super+e"), ["exec minos\tFiles (Minos)\t-\toff Super+e"]);
    assert_eq!(line("Super+y"), ["exec minos\tFiles (Minos)\t-\town Super+y"]);
    assert_eq!(runs(&comp, &log, "super+y"), "minos");
}

/// input.conf's `key.N`: a key acts as another for programs and shortcuts, or does nothing, and only while it is set.
#[test]
fn keys_act_as_others() {
    use yggdrasil_wm::nextkeys::Heard;
    let _l = limit(60, "keys that act as others");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let conf = comp.dir.join("home/.config/yggdrasil/input.conf");
    let set = |text: &str| {
        std::fs::write(&conf, text).unwrap();
        comp.must("reload");
    };
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (300, 200), BLUE);
    c.until("the keyboard", |s| s.kb_focus.is_some());
    // what the window hears of these keys (each pressed and let go; B is the last)
    let mut hears = |keys: &str| -> Vec<u32> {
        c.roundtrip();
        c.state.keys.clear();
        comp.must(&format!("key {keys}"));
        comp.must("key b");
        c.until("the last key", |s| s.keys.iter().filter(|k| k.1 == B).count() == 1);
        c.state.keys.iter().map(|k| k.1).filter(|k| *k != B).collect()
    };
    const B: u32 = 48;
    assert_eq!(hears("a"), [30]);
    // A as Q, Caps Lock as the Super key, Print Screen as nothing
    set("key.30 = 16\nkey.58 = 125\nkey.99 = 0\n");
    assert_eq!(hears("a"), [16]);
    assert!(hears("Print").is_empty());
    assert!(calls(&log).is_empty(), "nor does it start anything: {:?}", calls(&log));
    comp.must("key-down capslock");
    comp.must("key e");
    comp.must("key-up capslock");
    comp.wait(5, "Caps Lock + E opens the files", |_| calls(&log).iter().any(|l| l == "minos"));
    // who asks for a key gets the one on the keyboard, not what it acts as
    let k = next_keys(&comp, true);
    comp.must("key a");
    comp.wait(5, "the answer", |_| k.heard().is_some());
    assert_eq!(k.heard(), Some(Heard::Key(30)));
    // set back while one is held: what went down comes up again
    comp.must("key-down capslock");
    set("");
    comp.must("key-up capslock");
    assert!(!comp.must("modifiers").iter().any(|m| m.contains("super")), "{:?}", comp.must("modifiers"));
    assert_eq!(hears("a"), [30]);
    assert_eq!(comp.must("key-names 30 39 1 58"), ["30\tA", "39\t;", "1\tEscape", "58\tCaps_Lock"]);
    assert!(comp.ctl("key-names x").is_err());
}

#[test]
fn held_volume_and_magnifier_keys_repeat() {
    let _l = limit(60, "repeat");
    let (comp, log) = with_stand_ins(&["--size", "800x600"]);
    let count = |what: &str| calls(&log).iter().filter(|l| *l == what).count();
    let hold = |keys: &str, ms: u64| {
        comp.must(&format!("key-down {keys}"));
        std::thread::sleep(Duration::from_millis(ms));
        comp.must(&format!("key-up {keys}"));
        std::thread::sleep(Duration::from_millis(300));
    };
    // 1.5 s: once at once, then after 600 ms 25 times a second (about 23 in all)
    hold("XF86AudioRaiseVolume", 1500);
    let n = count("yggdrasil-mediakey volume-up");
    assert!((12..=30).contains(&n), "volume up ran {n} times");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count("yggdrasil-mediakey volume-up"), n, "and stopped when let go");
    // a short press does not repeat; a key that does not repeat (mute) runs once however long it is held
    hold("XF86AudioLowerVolume", 100);
    assert_eq!(count("yggdrasil-mediakey volume-down"), 1);
    hold("XF86AudioMute", 1200);
    assert_eq!(count("yggdrasil-mediakey mute"), 1);
    // the magnifier's zoom in repeats too; another key pressed meanwhile stops it
    comp.must("key-down super+alt+equal");
    std::thread::sleep(Duration::from_millis(1000));
    comp.must("key a");
    let n = count("yggdrasil-zoom in");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(count("yggdrasil-zoom in"), n, "a key pressed meanwhile ends the repeat");
    comp.must("key-up super+alt+equal");
    assert!(n >= 5, "zoom in ran {n} times");
}

#[test]
fn the_window_keys_close_minimize_and_show_the_minimized_windows() {
    let _l = limit(60, "window keys");
    let (comp, _log) = with_stand_ins(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let a = c.window("test.a", "A");
    c.draw(&a, (300, 200), BLUE);
    let b = c.window("test.b", "B");
    c.draw(&b, (300, 200), YELLOW);
    // Super+W, Alt+F4 and Super+Q ask the window in front to close (the session's yggdrasil-close)
    for keys in ["super+w", "alt+F4", "super+q"] {
        c.state.wins[b.index].close_asked = false;
        comp.must(&format!("key {keys}"));
        c.until(keys, |s| s.wins[b.index].close_asked);
        assert!(!c.state.wins[a.index].close_asked);
    }
    // a program that keeps running (keep-running) is minimized instead
    std::fs::write(comp.dir.join("home/.config/yggdrasil/keep-running"), "test.b\n").unwrap();
    c.state.wins[b.index].close_asked = false;
    comp.must("key super+q");
    comp.wait(10, "B minimized", |c| c.window("test.b").is_some_and(|w| w.has("minimized")));
    c.roundtrip();
    assert!(!c.state.wins[b.index].close_asked, "it keeps running");
    // Super+Down minimizes at once, maximized or not (the session's yggdrasil-snap down)
    comp.must("key super+Up");
    // (a program answers the new size with a picture at it)
    c.roundtrip();
    c.draw(&a, (300, 200), BLUE);
    comp.wait(10, "A maximized", |c| c.window("test.a").is_some_and(|w| w.has("maximized")));
    comp.must("key super+Down");
    comp.wait(10, "A minimized", |c| c.window("test.a").is_some_and(|w| w.has("minimized")));
    assert_eq!(comp.focus(), "none");
    // (back, and at its own size again, for the next part: a maximized window would hide the other one)
    let id_of = |app: &str| {
        comp.must("clients").iter().find(|l| l.split('\t').nth(1) == Some(app)).unwrap().split('\t').next().unwrap().to_string()
    };
    comp.must(&format!("activate {}", id_of("test.a")));
    comp.must("key super+Up");
    let deadline = Instant::now() + Duration::from_secs(10);
    while comp.window("test.a").is_some_and(|w| w.has("maximized")) {
        assert!(Instant::now() < deadline, "A back from maximized");
        c.roundtrip();
        c.draw(&a, (300, 200), BLUE);
        std::thread::sleep(Duration::from_millis(20));
    }
    comp.must(&format!("place {} 20 20 300 200", id_of("test.a")));
    c.roundtrip();
    c.draw(&a, (300, 200), BLUE);
    comp.wait(10, "A in the corner", |c| c.window("test.a").is_some_and(|w| w.rect() == (20, 20, 300, 200)));
    comp.must("key super+Down");
    comp.wait(10, "A minimized", |c| c.window("test.a").is_some_and(|w| w.has("minimized")));

    // Super+Shift+M: both shown over the desktop, still minimized; again: out of sight
    comp.must("key super+shift+m");
    let pic = comp.screenshot("HEADLESS-1");
    assert!(pic.count((0, 0, 1280, 720), (0, 0, 255)) > 0 && pic.count((0, 0, 1280, 720), (255, 255, 0)) > 0, "both shown");
    assert!(comp.windows().iter().all(|w| w.has("minimized")), "{:?}", comp.windows());
    assert!(comp.focus().starts_with("window\t"), "one of them has the keyboard: {}", comp.focus());
    comp.must("key super+shift+m");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 1280, 720), (0, 0, 255)) + pic.count((0, 0, 1280, 720), (255, 255, 0)), 0, "both gone");
    // shown again, one brought forward (the dock, activate) stays when the rest go
    comp.must("key super+shift+m");
    comp.must(&format!("activate {}", id_of("test.a")));
    assert!(!comp.window("test.a").unwrap().has("minimized"));
    comp.must("key super+shift+m");
    assert!(!comp.window("test.a").unwrap().has("minimized") && comp.window("test.b").unwrap().has("minimized"));
    let pic = comp.screenshot("HEADLESS-1");
    assert!(pic.count((0, 0, 1280, 720), (0, 0, 255)) > 0 && pic.count((0, 0, 1280, 720), (255, 255, 0)) == 0);
}

#[test]
fn the_shortcuts_come_before_a_panel_that_has_the_keyboard() {
    let _l = limit(60, "shortcuts over a panel");
    let (comp, log) = with_stand_ins(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let _input = c.input();
    let a = c.window("test.a", "A");
    c.draw(&a, (300, 200), BLUE);
    let b = c.window("test.b", "B");
    c.draw(&b, (300, 200), YELLOW);
    comp.wait(10, "B has the keyboard", |c| c.focus() == "window\ttest.b\tB");

    // a panel that takes the keyboard exclusively (the start menu): the keys that are no shortcut go to it...
    let menu = c.layer_with(0, Layer::Overlay, "test-menu", Anchor::Top | Anchor::Left, (300, 400), 0, KeyboardInteractivity::Exclusive);
    c.draw_layer(&menu, YELLOW);
    comp.wait(10, "the menu has the keyboard", |c| c.focus() == "layer\ttest-menu\tHEADLESS-1");
    // ...but the compositor's own shortcuts work, on the window that was active under it
    assert_eq!(runs(&comp, &log, "super+Return"), "ghostty");
    comp.must("key super+q");
    c.until("Super+Q closes B under the menu", |s| s.wins[b.index].close_asked);
    assert!(!c.state.wins[a.index].close_asked);
    comp.must("key super+Up");
    // (xdg_toplevel's maximized state is 1)
    c.until("Super+Up maximizes B", |s| s.wins[b.index].states.contains(&1));
    // Alt+Tab switches, and the window it picks gets the keyboard
    comp.must("key alt+Tab");
    comp.wait(10, "A picked", |c| c.focus() == "window\ttest.a\tA");

    // an on-demand panel that was clicked (a pop-up): the same
    menu.layer.destroy();
    menu.surface.destroy();
    let pop = c.layer_with(0, Layer::Overlay, "test-pop", Anchor::Top | Anchor::Right, (300, 200), 0, KeyboardInteractivity::OnDemand);
    c.draw_layer(&pop, YELLOW);
    comp.must("pointer 1200 20");
    comp.must("click");
    comp.wait(10, "the pop-up has the keyboard", |c| c.focus() == "layer\ttest-pop\tHEADLESS-1");
    c.state.wins[a.index].close_asked = false;
    comp.must("key super+q");
    c.until("Super+Q closes A under the pop-up", |s| s.wins[a.index].close_asked);
}

#[test]
fn the_bindings_are_listed_with_the_docs_words() {
    let _l = limit(30, "the bindings' list");
    let comp = Compositor::start(&["--size", "800x600"]);
    let lines = comp.must("binds");
    assert!(lines.contains(&"64\tSuper_L\tStart menu\trelease".to_string()), "{lines:?}");
    assert!(lines.contains(&"0\tXF86AudioRaiseVolume\t\trepeat,locked".to_string()));
    assert!(lines.contains(&"72\tequal\tMagnifier: zoom in around the pointer\trepeat".to_string()));
    assert!(lines.contains(&"64\tmouse:272\tMove the window\t-".to_string()));
    // the lists Settings and the panel's card make from them say what docs/SHORTCUTS.md says (its desktop part, where a run of
    // numbered keys is one line)
    let doc = include_str!("../../../docs/SHORTCUTS.md");
    let doc = &doc[..doc.find(yggdrasil_conf::shortcuts::APPS_HEADING).expect("the apps' part")];
    let mut group = "";
    let mut theirs: Vec<(String, String, &str)> = vec![];
    for line in doc.lines() {
        if let Some(g) = line.strip_prefix("## ") {
            group = g;
        } else if let Some(row) = line.strip_prefix("| ").and_then(|r| r.strip_suffix(" |")) {
            // a `|` inside a cell is written `\|`
            let cells: Vec<String> = row.replace("\\|", "\u{1}").split(" | ").map(|c| c.replace('\u{1}', "|")).collect();
            if cells.len() == 2 && cells[0] != "Keys" && cells[0] != "---" {
                theirs.push((cells[0].clone(), cells[1].clone(), group));
            }
        }
    }
    let run = comp.dir.join("run").into_os_string();
    let display: std::ffi::OsString = comp.wayland.file_name().unwrap().into();
    let desk = yggdrasil_wm::Desk::from_env(|k| match k {
        "XDG_RUNTIME_DIR" => Some(run.clone()),
        "WAYLAND_DISPLAY" => Some(display.clone()),
        _ => None,
    })
    .expect("the compositor is found");
    let binds = desk.binds().expect("the bindings");
    assert!(binds.iter().any(|b| b.key == "Super_L" && b.release));
    let live = yggdrasil_conf::shortcuts::list(&binds);
    assert_eq!(live.len(), 78);
    let mut ours: Vec<(String, String, &str)> =
        yggdrasil_conf::shortcuts::ranges(live).iter().map(|s| (s.keys.clone(), s.what.clone(), s.group)).collect();
    ours.sort();
    theirs.sort();
    assert_eq!(ours, theirs);
}

// ------------------------------------------------------------------ the window switcher (Alt+Tab)

const RED: u32 = 0xffff0000;
const GREEN: u32 = 0xff00ff00;
const MAGENTA: u32 = 0xffff00ff;
const CYAN: u32 = 0xff00ffff;

/// A compositor for the switcher's tests: no fonts (fontconfig finds none, so no text is drawn and the pictures are the same on
/// every machine), Yggdrasil's purple chosen as the accent, and an icon for the app `test.b` (a red square in a ring).
fn switcher_compositor(size: &str) -> Compositor {
    let fonts = no_fonts();
    Compositor::start_env(&["--size", size], &[("FONTCONFIG_FILE", fonts.to_str().unwrap())], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/appearance.conf"), "style = dark\naccent = 124,84,214\n").unwrap();
        let icons = dir.join("home/.local/share/icons/hicolor/scalable/apps");
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(
            icons.join("test.b.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="11" fill="white"/><rect x="6" y="6" width="12" height="12" fill="red"/></svg>"#,
        )
        .unwrap();
    })
}

/// A card of the switcher as the control socket lists it: chosen, the app ids of the card's windows, its place and size.
type CardLine = (bool, String, Option<(i32, i32, i32, i32)>);

fn cards(comp: &Compositor) -> Vec<CardLine> {
    comp.must("switcher")
        .iter()
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let place = (f.len() >= 4 && !f[2].is_empty()).then(|| {
                let (x, y) = pair(f[2], ',');
                let (w, h) = pair(f[3], 'x');
                (x, y, w, h)
            });
            (f[0] == "*", f[1].to_string(), place)
        })
        .collect()
}

/// The app ids in the switcher's order, and the chosen card's.
fn order(comp: &Compositor) -> (Vec<String>, String) {
    let c = cards(comp);
    let chosen = c.iter().find(|(on, _, _)| *on).map(|(_, a, _)| a.clone()).unwrap_or_default();
    (c.into_iter().map(|(_, a, _)| a).collect(), chosen)
}

fn focused_app(comp: &Compositor) -> String {
    comp.focus().split('\t').nth(1).unwrap_or("").to_string()
}

fn id_of(comp: &Compositor, app: &str) -> String {
    comp.must("clients").iter().find(|l| l.split('\t').nth(1) == Some(app)).unwrap().split('\t').next().unwrap().to_string()
}

fn frames_drawn(comp: &Compositor) -> u64 {
    comp.must("frames")[0].strip_prefix("drawn ").unwrap().parse().unwrap()
}

/// The frames drawn once the compositor has stopped drawing (two looks 150 ms apart agree).
fn settled_frames(comp: &Compositor) -> u64 {
    let mut last = frames_drawn(comp);
    loop {
        std::thread::sleep(Duration::from_millis(150));
        let now = frames_drawn(comp);
        if now == last {
            return now;
        }
        last = now;
    }
}

#[test]
fn alt_tab_goes_through_the_windows_most_recent_first() {
    let _l = limit(90, "Alt+Tab");
    let comp = switcher_compositor("1280x720");
    let mut c = comp.connect();
    let _input = c.input();
    let mut wins = vec![];
    for (app, colour) in [("test.a", BLUE), ("test.b", YELLOW), ("test.c", RED), ("test.d", GREEN)] {
        let w = c.window(app, app);
        c.draw(&w, (400, 300), colour);
        wins.push(w);
    }
    comp.wait(10, "D has the keyboard", |c| focused_app(c) == "test.d");
    let apps = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    // Alt+Tab: the windows used last first, the one before the window in front chosen
    comp.must("key-down alt");
    comp.must("key Tab");
    assert_eq!(order(&comp), (apps(&["test.d", "test.c", "test.b", "test.a"]), "test.c".into()));
    // Tab moves on and goes round, Shift+Tab goes back (round the start too)
    comp.must("key Tab");
    assert_eq!(order(&comp).1, "test.b");
    comp.must("key Tab");
    comp.must("key Tab");
    assert_eq!(order(&comp).1, "test.d", "round the end");
    comp.must("key shift+Tab");
    assert_eq!(order(&comp).1, "test.a", "Shift+Tab round the start");
    comp.must("key shift+Tab");
    assert_eq!(order(&comp).1, "test.b");
    // the keys go to the switcher, not to the window: no program has the keyboard while it is open (YGG-246)
    assert_eq!(comp.focus(), "none");
    // letting go of Alt switches
    comp.must("key-up alt");
    assert!(cards(&comp).is_empty(), "closed");
    assert_eq!(focused_app(&comp), "test.b");
    assert_eq!(comp.windows().last().unwrap().app_id, "test.b", "raised in front");

    // a quick Alt+Tab goes back to the window used before
    comp.must("key alt+Tab");
    assert_eq!(focused_app(&comp), "test.d");

    // Alt+Shift+Tab opens on the window used longest ago; Escape cancels and nothing changes, also when Alt is let go after
    comp.must("key-down alt");
    comp.must("key shift+Tab");
    assert_eq!(order(&comp), (apps(&["test.d", "test.b", "test.c", "test.a"]), "test.a".into()));
    comp.must("key Escape");
    assert!(cards(&comp).is_empty(), "Escape closes it");
    comp.must("key-up alt");
    assert_eq!(focused_app(&comp), "test.d");

    // the arrows move in the grid, Enter picks
    comp.must("key-down alt");
    comp.must("key Tab");
    comp.must("key Right");
    assert_eq!(order(&comp).1, "test.c");
    comp.must("key Left");
    comp.must("key Left");
    assert_eq!(order(&comp).1, "test.d");
    comp.must("key Left");
    assert_eq!(order(&comp).1, "test.a", "Left round the start");
    comp.must("key Return");
    assert!(cards(&comp).is_empty());
    assert_eq!(focused_app(&comp), "test.a");
    comp.must("key-up alt");
    assert_eq!(focused_app(&comp), "test.a", "Alt let go after Enter switches nothing more");
}

const ALT: u32 = 56;

/// What the window `w` was told by its keyboard in `log`: entered (with the keys held), left, a key on it (pressed or let go).
fn told(log: &[KbEvent], w: &Window) -> Vec<KbEvent> {
    let id = w.surface.id();
    log.iter()
        .filter(|e| match e {
            KbEvent::Enter(s, _) | KbEvent::Leave(s) => *s == id,
            KbEvent::Key(s, _, _) => s.as_ref() == Some(&id),
            KbEvent::Mods(_) => false,
        })
        .cloned()
        .collect()
}

/// The modifiers told right after `w` was entered last in `log` (xkb's depressed mask).
fn mods_on_entering(log: &[KbEvent], w: &Window) -> u32 {
    let at = log.iter().rposition(|e| matches!(e, KbEvent::Enter(s, _) if *s == w.surface.id())).expect("entered");
    log[at..].iter().find_map(|e| if let KbEvent::Mods(m) = e { Some(*m) } else { None }).expect("the modifiers on entering")
}

/// While the switcher is open no program has the keyboard (YGG-246): the window left gets wl_keyboard.leave as it opens and
/// never Alt's release, which it would take for a lone Alt (an app with a menu bar moves to its menu); the chosen one is
/// entered with Alt up. Escape, a click outside, and the chosen window closing meanwhile give the keyboard back.
#[test]
fn the_switcher_takes_the_keyboard_while_it_is_open() {
    let _l = limit(90, "the switcher and the keyboard");
    let comp = switcher_compositor("1280x720");
    let mut c = comp.connect();
    let _input = c.input();
    let a = c.window("test.a", "test.a");
    c.draw(&a, (400, 300), BLUE);
    let b = c.window("test.b", "test.b");
    c.draw(&b, (400, 300), YELLOW);
    comp.wait(10, "B has the keyboard", |c| focused_app(c) == "test.b");
    c.until("B entered", |s| s.kb_focus == Some(b.surface.id()));
    fn take(c: &mut Client) -> Vec<KbEvent> {
        c.roundtrip();
        std::mem::take(&mut c.state.kb_log)
    }
    take(&mut c);

    // Alt+Tab, Alt let go: B saw Alt go down, then left; A is entered with nothing held and Alt up
    comp.must("key-down alt");
    comp.must("key Tab");
    assert_eq!(comp.focus(), "none", "nobody has the keyboard while the switcher is open");
    c.until("B left", |s| s.kb_focus.is_none());
    comp.must("key-up alt");
    c.until("A entered", |s| s.kb_focus == Some(a.surface.id()));
    let log = take(&mut c);
    assert_eq!(told(&log, &b), [KbEvent::Key(Some(b.surface.id()), ALT, true), KbEvent::Leave(b.surface.id())], "{log:?}");
    assert_eq!(told(&log, &a), [KbEvent::Enter(a.surface.id(), vec![])], "{log:?}");
    assert_eq!(mods_on_entering(&log, &a), 0, "A is told Alt is up: {log:?}");
    assert_eq!(focused_app(&comp), "test.a");

    // Escape gives the keyboard back to the window that had it (Alt still held: it is told so)
    comp.must("key-down alt");
    comp.must("key Tab");
    c.until("A left", |s| s.kb_focus.is_none());
    comp.must("key Escape");
    c.until("A entered again", |s| s.kb_focus == Some(a.surface.id()));
    let log = take(&mut c);
    let back = [KbEvent::Key(Some(a.surface.id()), ALT, true), KbEvent::Leave(a.surface.id()), KbEvent::Enter(a.surface.id(), vec![ALT])];
    assert_eq!(told(&log, &a), back, "{log:?}");
    assert!(told(&log, &b).is_empty(), "B was not given it: {log:?}");
    comp.must("key-up alt");
    assert_eq!(focused_app(&comp), "test.a");

    // a click outside the switcher: the same
    comp.must("key-down alt");
    comp.must("key Tab");
    c.until("A left", |s| s.kb_focus.is_none());
    comp.must("pointer 2 2");
    comp.must("click");
    c.until("A entered again", |s| s.kb_focus == Some(a.surface.id()));
    comp.must("key-up alt");
    assert_eq!(focused_app(&comp), "test.a");
    take(&mut c);

    // Enter picks B while Alt is still held: B is told Alt is down, and hears its release
    comp.must("key-down alt");
    comp.must("key Tab");
    comp.must("key Return");
    c.until("B entered", |s| s.kb_focus == Some(b.surface.id()));
    comp.must("key-up alt");
    let log = take(&mut c);
    assert_eq!(told(&log, &b), [KbEvent::Enter(b.surface.id(), vec![ALT]), KbEvent::Key(Some(b.surface.id()), ALT, false)]);
    assert_eq!(mods_on_entering(&log, &b), 8, "B is told Alt is down: {log:?}");
    assert_eq!(focused_app(&comp), "test.b");

    // the chosen window (A) closes while the switcher is open: the switcher stays on B's card, and Alt let go gives B the
    // keyboard back
    comp.must("key-down alt");
    comp.must("key Tab");
    assert_eq!(order(&comp).1, "test.a");
    c.until("B left", |s| s.kb_focus.is_none());
    a.toplevel.destroy();
    a.xdg.destroy();
    a.surface.destroy();
    c.roundtrip();
    comp.wait(10, "A gone from the switcher", |c| order(c).0 == ["test.b"]);
    assert_eq!(comp.focus(), "none", "still nobody's while it is open");
    comp.must("key-up alt");
    c.until("B entered", |s| s.kb_focus == Some(b.surface.id()));
    assert_eq!(focused_app(&comp), "test.b");

    // the last window closes while the switcher is open: it closes, and the keyboard is nobody's (no window is left)
    comp.must("key-down alt");
    comp.must("key Tab");
    c.until("B left", |s| s.kb_focus.is_none());
    b.toplevel.destroy();
    b.xdg.destroy();
    b.surface.destroy();
    c.roundtrip();
    comp.wait(10, "the switcher closed", |c| cards(c).is_empty());
    comp.must("key-up alt");
    assert_eq!(comp.focus(), "none");
    // with no window, Alt+Tab opens no switcher and gives the keyboard to nobody
    comp.must("key alt+Tab");
    assert!(cards(&comp).is_empty());
}

#[test]
fn alt_tab_brings_back_a_minimized_window_and_takes_a_click() {
    let _l = limit(90, "Alt+Tab, minimized and clicked");
    let comp = switcher_compositor("1280x720");
    let mut c = comp.connect();
    let _input = c.input();
    for (app, colour) in [("test.a", BLUE), ("test.b", YELLOW), ("test.c", RED)] {
        let w = c.window(app, app);
        c.draw(&w, (400, 300), colour);
    }
    comp.wait(10, "C has the keyboard", |c| focused_app(c) == "test.c");
    comp.must(&format!("minimize {}", id_of(&comp, "test.a")));
    comp.wait(10, "A minimized", |c| c.window("test.a").is_some_and(|w| w.has("minimized")));

    // a minimized window is a card too; choosing it brings it back with the keyboard
    comp.must("key-down alt");
    comp.must("key Tab");
    let (apps, _) = order(&comp);
    assert!(apps.contains(&"test.a".to_string()), "{apps:?}");
    while order(&comp).1 != "test.a" {
        comp.must("key Tab");
    }
    comp.must("key-up alt");
    comp.wait(10, "A back", |c| c.window("test.a").is_some_and(|w| !w.has("minimized")));
    assert_eq!(focused_app(&comp), "test.a");
    let pic = comp.screenshot("HEADLESS-1");
    assert!(pic.count((0, 0, 1280, 720), (0, 0, 255)) > 100_000, "A is drawn again");

    // a click on a card switches to it (Alt still held: letting go after switches nothing more)
    comp.must("key-down alt");
    comp.must("key Tab");
    let cs = cards(&comp);
    let (_, _, place) = cs.iter().find(|(_, a, _)| a == "test.b").expect("B's card").clone();
    let (x, y, w, h) = place.expect("B's card is shown");
    comp.must(&format!("pointer {} {}", x + w / 2, y + h / 2));
    comp.must("click");
    assert!(cards(&comp).is_empty(), "the click closed it");
    assert_eq!(focused_app(&comp), "test.b");
    comp.must("key-up alt");
    assert_eq!(focused_app(&comp), "test.b");
    // a click outside the panel closes it and switches nothing
    comp.must("key-down alt");
    comp.must("key Tab");
    comp.must("pointer 2 2");
    comp.must("click");
    assert!(cards(&comp).is_empty());
    comp.must("key-up alt");
    assert_eq!(focused_app(&comp), "test.b");
}

#[test]
fn snapped_windows_are_one_group_card_and_come_forward_together() {
    let _l = limit(90, "group cards");
    let comp = switcher_compositor("1280x720");
    let mut c = comp.connect();
    let _input = c.input();
    let a = c.window("test.a", "Calculator");
    c.draw(&a, (400, 300), BLUE);
    let b = c.window("test.b", "Notes");
    c.draw(&b, (400, 300), YELLOW);
    let cc = c.window("test.c", "Terminal");
    c.draw(&cc, (500, 300), RED);
    let d = c.window("test.d", "Tall");
    c.draw(&d, (220, 420), MAGENTA);
    let e = c.window("test.e", "Wide");
    c.draw(&e, (640, 220), CYAN);
    // A to the left half, B to the right one: a group
    let snap = |c: &mut common::Client, w: &common::Window, app: &str, keys: &str, colour: u32| {
        comp.must(&format!("activate {}", id_of(&comp, app)));
        comp.must(&format!("key {keys}"));
        c.roundtrip();
        c.draw(w, (400, 300), colour);
        let side = if keys.ends_with("Left") { "left" } else { "right" };
        comp.wait(10, side, |comp| comp.window(app).is_some_and(|w| w.has(side)));
    };
    snap(&mut c, &a, "test.a", "super+Left", BLUE);
    snap(&mut c, &b, "test.b", "super+Right", YELLOW);
    comp.must(&format!("activate {}", id_of(&comp, "test.e")));
    comp.wait(10, "E in front", |c| focused_app(c) == "test.e");

    comp.must("key-down alt");
    comp.must("key Tab");
    let (apps, chosen) = order(&comp);
    assert_eq!(apps, ["test.e", "test.b,test.a", "test.d", "test.c"], "the snapped pair is one card, B (used last) first");
    assert_eq!(chosen, "test.b,test.a");
    let cs = cards(&comp);
    let group = cs[1].2.unwrap();
    assert!(group.2 > cs[2].2.unwrap().2, "the group's card is wider than a tall window's: {cs:?}");
    // the live pictures: each window's own colour on its card, the group's two side by side
    let pic = comp.screenshot("HEADLESS-1");
    let inside = |p: (i32, i32, i32, i32)| (p.0 + 8, p.1 + 8 + 28, p.2 - 16, p.3 - 16 - 28);
    let (gx, gy, gw, gh) = inside(group);
    assert!(pic.count((gx, gy, gw / 2, gh), (0, 0, 255)) > 500, "A on the left of the group's card");
    assert!(pic.count((gx + gw / 2, gy, gw / 2, gh), (255, 255, 0)) > 500, "B on the right");
    assert!(pic.count(inside(cs[2].2.unwrap()), (255, 0, 255)) > 500, "D on its card");
    snapshot!(pic, "switcher-grid");

    // choosing the group brings both forward, B with the keyboard
    comp.must("key-up alt");
    comp.wait(10, "B in front", |c| focused_app(c) == "test.b");
    let mut ws: Vec<String> = comp.windows().iter().rev().take(2).map(|w| w.app_id.clone()).collect();
    ws.sort();
    assert_eq!(ws, ["test.a", "test.b"], "the two in front: {:?}", comp.windows());
}

#[test]
fn the_switcher_draws_only_when_something_changes_and_nothing_once_closed() {
    let _l = limit(90, "the switcher's frames");
    let comp = switcher_compositor("1280x720");
    let mut c = comp.connect();
    let _input = c.input();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    let b = c.window("test.b", "B");
    c.draw(&b, (400, 300), YELLOW);
    comp.wait(10, "B has the keyboard", |c| focused_app(c) == "test.b");
    let settle = || settled_frames(&comp);
    let idle = settle();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(frames_drawn(&comp), idle, "nothing drawn while nothing changes");

    // open: drawn once, then nothing while the windows stay as they are
    comp.must("key-down alt");
    comp.must("key Tab");
    let open = settle();
    assert!(open > idle, "the switcher was drawn");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(frames_drawn(&comp), open, "an open switcher over still windows draws nothing more");
    // a window that draws anew shows on its card (live)
    let card = cards(&comp).into_iter().find(|(_, a, _)| a == "test.a").unwrap().2.unwrap();
    let inside = (card.0 + 8, card.1 + 36, card.2 - 16, card.3 - 44);
    assert!(comp.screenshot("HEADLESS-1").count(inside, (0, 0, 255)) > 500);
    c.draw(&a, (400, 300), GREEN);
    comp.wait(10, "A's card green", |comp| comp.screenshot("HEADLESS-1").count(inside, (0, 255, 0)) > 500);
    let after = settle();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(frames_drawn(&comp), after);

    // closed (Escape, then Alt let go): one frame to take it away, then nothing
    comp.must("key Escape");
    comp.must("key-up alt");
    let closed = settle();
    assert!(closed > after, "drawn once more to take it away");
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(frames_drawn(&comp), closed, "nothing drawn once closed");
}

/// The switcher's dark panel (switcher.rs, `Tones::of`): what the hint is drawn in.
const PANEL: (u8, u8, u8) = (18, 18, 26);

#[test]
fn alt_tab_with_no_window_says_so_for_a_moment() {
    let _l = limit(60, "Alt+Tab with no window");
    let comp = switcher_compositor("1280x720");
    let hint = |c: &Compositor| c.must("hint");
    // the hint's panel in the middle of the screen (no fonts here: the panel alone, 180 x 44)
    let panel = |c: &Compositor| c.screenshot("HEADLESS-1").count((540, 330, 200, 60), PANEL);
    assert!(hint(&comp).is_empty(), "no hint at the start");
    let idle = settled_frames(&comp);

    // Alt+Tab with no window: no switcher, a hint, drawn once
    let shown = Instant::now();
    comp.must("key alt+Tab");
    assert_eq!(hint(&comp), ["No windows open"]);
    assert!(cards(&comp).is_empty(), "no switcher");
    let drawn = settled_frames(&comp);
    assert!(drawn > idle, "the hint was drawn");
    std::thread::sleep(Duration::from_millis(300));
    // (a machine slow enough to have reached its end meanwhile has drawn the frame that took it away)
    if !hint(&comp).is_empty() {
        assert_eq!(frames_drawn(&comp), drawn, "nothing more drawn while it shows");
        assert!(panel(&comp) > 6000, "the panel in the middle of the screen");
    }
    // gone after its time: drawn once more to take it away, then nothing
    comp.wait(5, "the hint gone", |c| c.must("hint").is_empty());
    let took = shown.elapsed();
    assert!(took >= Duration::from_millis(1400) && took < Duration::from_secs(4), "it showed {took:?}");
    let gone = settled_frames(&comp);
    assert!(gone > drawn, "drawn once more to take it away");
    assert_eq!(panel(&comp), 0, "nothing left of it");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(frames_drawn(&comp), gone, "nothing drawn once it has gone");

    // Alt+Shift+Tab says the same; the switcher opening takes its place at once
    comp.must("key alt+shift+Tab");
    assert_eq!(hint(&comp), ["No windows open"]);
    let mut c = comp.connect();
    let _input = c.input();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    comp.wait(10, "A has the keyboard", |c| focused_app(c) == "test.a");
    comp.must("key-down alt");
    comp.must("key Tab");
    assert!(hint(&comp).is_empty(), "the switcher took its place");
    assert_eq!(cards(&comp).len(), 1);
    comp.must("key-up alt");
}

#[test]
fn alt_tab_with_one_window_shows_its_card() {
    let _l = limit(60, "Alt+Tab with one window");
    let comp = switcher_compositor("1280x720");
    let mut c = comp.connect();
    let _input = c.input();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    comp.wait(10, "A has the keyboard", |c| focused_app(c) == "test.a");
    let only_a = (vec!["test.a".to_string()], "test.a".to_string());

    // Alt+Tab and Alt+Shift+Tab: the switcher with A's card, chosen; Tab stays on it; letting go of Alt keeps A
    for keys in ["Tab", "shift+Tab"] {
        comp.must("key-down alt");
        comp.must(&format!("key {keys}"));
        let cs = cards(&comp);
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert!(cs[0].2.is_some(), "the card is shown: {cs:?}");
        assert_eq!(order(&comp), only_a);
        assert!(comp.must("hint").is_empty(), "no hint");
        comp.must("key Tab");
        assert_eq!(order(&comp), only_a, "Tab goes round to the same card");
        comp.must("key-up alt");
        assert!(cards(&comp).is_empty(), "closed");
        assert_eq!(focused_app(&comp), "test.a");
    }

    // minimized: Alt+Tab brings it back with the keyboard
    comp.must(&format!("minimize {}", id_of(&comp, "test.a")));
    comp.wait(10, "A minimized", |c| c.window("test.a").is_some_and(|w| w.has("minimized")));
    comp.must("key alt+Tab");
    comp.wait(10, "A back", |c| c.window("test.a").is_some_and(|w| !w.has("minimized")));
    assert_eq!(focused_app(&comp), "test.a");

    // the window closes while the switcher is open: nothing is left to choose, the switcher closes too
    comp.must("key-down alt");
    comp.must("key Tab");
    assert_eq!(cards(&comp).len(), 1);
    a.toplevel.destroy();
    a.xdg.destroy();
    a.surface.destroy();
    c.roundtrip();
    comp.wait(10, "the switcher closed", |c| cards(c).is_empty());
    comp.must("key-up alt");
    assert!(comp.windows().is_empty());
}

#[test]
fn win_tab_says_the_task_view_is_not_available_yet() {
    let _l = limit(60, "Win+Tab");
    let (comp, log) = with_stand_ins(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (300, 200), BLUE);
    c.until("the keyboard", |s| s.kb_focus.is_some());
    let before = c.state.keys.len();
    // Win+Tab: a hint, no switcher; Tab coming between keeps Win from opening the start menu
    runs_nothing(&comp, &log, "super+Tab");
    assert_eq!(comp.must("hint"), ["Task view is not available yet"]);
    assert!(comp.must("switcher").is_empty());
    // Win reaches the program (a modifier always does), Tab does not
    c.roundtrip();
    let keys: Vec<u32> = c.state.keys[before..].iter().map(|(_, k)| *k).collect();
    assert_eq!(keys, [125]);
    comp.wait(5, "the hint gone", |c| c.must("hint").is_empty());
}

#[test]
fn a_steam_games_card_shows_its_shortcuts_icon() {
    let _l = limit(60, "a Steam game's card");
    let fonts = no_fonts();
    // the shortcut Steam makes for a game, and the game's icon Steam saves (magenta here)
    let comp = Compositor::start_env(&["--size", "1280x720"], &[("FONTCONFIG_FILE", fonts.to_str().unwrap())], |dir| {
        let apps = dir.join("home/.local/share/applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            apps.join("Fallout 4.desktop"),
            "[Desktop Entry]\nType=Application\nName=Fallout 4\nExec=steam steam://rungameid/377160\nIcon=steam_icon_377160\n",
        )
        .unwrap();
        let icons = dir.join("home/.local/share/icons/hicolor/scalable/apps");
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(
            icons.join("steam_icon_377160.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="magenta"/></svg>"#,
        )
        .unwrap();
    });
    let mut c = comp.connect();
    let _input = c.input();
    // a game under Proton: its window class is steam_app_<number>
    let game = c.window("steam_app_377160", "Fallout4");
    c.draw(&game, (400, 300), BLUE);
    let other = c.window("test.a", "A");
    c.draw(&other, (400, 300), GREEN);
    comp.wait(10, "A has the keyboard", |c| focused_app(c) == "test.a");
    comp.must("key-down alt");
    comp.must("key Tab");
    assert_eq!(order(&comp).0, ["test.a", "steam_app_377160"]);
    let pic = comp.screenshot("HEADLESS-1");
    let all = (0, 0, pic.w as i32, pic.h as i32);
    assert!(pic.count(all, (255, 0, 255)) > 100, "the game's card has the shortcut's icon");
    comp.must("key-up alt");
}

/// Writes an executable script with `install -m 755`, a program of its own, so that no thread of this test process ever holds
/// it open for writing: another test's program started meanwhile would inherit that handle until its exec, and running the
/// script then fails with "Text file busy" (ETXTBSY).
fn write_script(path: &std::path::Path, text: &str) {
    let src = path.with_extension("script-text");
    std::fs::write(&src, text).unwrap();
    let ok = std::process::Command::new("install").args(["-m", "755"]).arg(&src).arg(path).status().is_ok_and(|s| s.success());
    let _ = std::fs::remove_file(&src);
    assert!(ok, "install could not write {}", path.display());
}
