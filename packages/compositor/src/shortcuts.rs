//! Keyboard shortcuts handled by the compositor itself: the built-in table (`defaults`) with its descriptions, the programs for
//! the keys that start one (`yggdrasil-panelctl ...`, `yggdrasil-shot`, `loginctl lock-session` ...) and the window keys done
//! here as the session's `yggdrasil-close` and `yggdrasil-snap` do them.
//!
//! - A binding on a modifier key itself (Super+Super_L: the start menu; Ctrl+Control_L: a Ctrl tap for Find my mouse) runs when
//!   that key is let go with nothing else pressed in between, and the key still reaches the program.
//! - The volume, brightness and magnifier keys repeat while held, after the keyboard's delay and at its rate (Settings >
//!   Peripherals' input.conf, input.rs; 600 ms and 25 a second when it says nothing).
//! - Only the media keys work on the lock screen, for the programs they start (`works_locked`).
//!
//! `~/.config/yggdrasil/shortcuts.conf` changes the table, one binding per line:
//!
//!     Super+E = exec minos          # a program
//!     Alt+Tab = next-window         # one of the actions below
//!     Super+Q = none                # removes a built-in binding
//!
//! A `#` begins a comment at the start of a line and after a space; one behind a program is its name in the lists. A later line for the same keys counts. Settings > Peripherals >
//! Keyboard > Shortcuts writes the file too (`listed_all` is what it shows, through the control socket's `shortcuts`).
//!
//! Actions: start, clipboard, assistant, calendar, fylgja N, close, maximize, restore, fullscreen, minimize, minimized (show the
//! minimized windows, again: hide them), snap-left, snap-right, next-window, prev-window, task-view (Win+Tab: for now a hint
//! that it is not available yet), toggle-float, workspace N, move-to-workspace N, next-workspace, prev-workspace, lock, osk (the
//! on-screen keyboard: shown, again hidden, through yggdrasil-osk), quit, exec COMMAND, none. Modifiers: Super (or Logo, Win), Ctrl, Alt, Shift.

use smithay::input::keyboard::{keysyms, xkb, ModifiersState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    ToggleStart,
    Clipboard,
    Assistant,
    Calendar,
    Fylgja(u32),
    Close,
    Maximize,
    Restore,
    Fullscreen,
    Minimize,
    /// Show the minimized windows over the desktop, again: hide them.
    ShowMinimized,
    SnapLeft,
    SnapRight,
    NextWindow,
    PrevWindow,
    /// Alt let go while the switcher is open: activate the chosen window.
    CommitSwitcher,
    /// Escape while the switcher is open.
    CancelSwitcher,
    /// Win+Tab's task view. Not built yet: a hint says so (state.rs, `show_hint`).
    TaskView,
    /// Float or tile the focused window on a tiling workspace.
    ToggleFloat,
    Workspace(usize),
    MoveToWorkspace(usize),
    WorkspaceNext,
    WorkspacePrev,
    Lock,
    /// The on-screen keyboard (wvkbd) shown, or hidden again: yggdrasil-osk (packages/laptop), which the tablet watcher shares.
    Osk,
    Quit,
    Exec(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Mods {
    pub logo: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    pub fn of(m: &ModifiersState) -> Mods {
        Mods { logo: m.logo, ctrl: m.ctrl, alt: m.alt, shift: m.shift }
    }
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub mods: Mods,
    /// Lower-case keysym value.
    pub sym: u32,
    pub action: Action,
    /// What it does, in words (the shortcut lists show it): the session's own words for the built-in table.
    pub desc: String,
    /// Runs again while the key is held.
    pub repeat: bool,
    /// The keys as shortcuts.conf has them, for one of its lines; None: built in.
    pub own: Option<String>,
}

impl Binding {
    /// A binding on a modifier key itself: it runs when the key is let go on its own (a tap), and the key is not taken.
    pub fn tap(&self) -> bool {
        is_modifier(self.sym)
    }
}

pub fn parse_action(s: &str) -> Option<Action> {
    let s = s.trim();
    let (word, rest) = s.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((s, ""));
    Some(match word {
        "none" => Action::None,
        "start" => Action::ToggleStart,
        "clipboard" => Action::Clipboard,
        "assistant" | "sarina" => Action::Assistant, // "sarina": what older config files say
        "calendar" => Action::Calendar,
        "fylgja" => Action::Fylgja(rest.parse().ok()?),
        "close" => Action::Close,
        "maximize" => Action::Maximize,
        "restore" => Action::Restore,
        "fullscreen" => Action::Fullscreen,
        "minimize" => Action::Minimize,
        "minimized" => Action::ShowMinimized,
        "snap-left" => Action::SnapLeft,
        "snap-right" => Action::SnapRight,
        "next-window" => Action::NextWindow,
        "prev-window" => Action::PrevWindow,
        "task-view" => Action::TaskView,
        "toggle-float" => Action::ToggleFloat,
        "workspace" => Action::Workspace(rest.parse::<usize>().ok()?.checked_sub(1)?),
        "move-to-workspace" => Action::MoveToWorkspace(rest.parse::<usize>().ok()?.checked_sub(1)?),
        "next-workspace" => Action::WorkspaceNext,
        "prev-workspace" => Action::WorkspacePrev,
        "lock" => Action::Lock,
        "osk" => Action::Osk,
        "quit" => Action::Quit,
        "exec" if !rest.is_empty() => Action::Exec(rest.to_string()),
        _ => return None,
    })
}

/// `Super+Shift+Left` -> modifiers and the key.
pub fn parse_combo(s: &str) -> Option<(Mods, u32)> {
    let mut mods = Mods::default();
    let mut key = None;
    for part in s.split('+').map(str::trim) {
        match part.to_lowercase().as_str() {
            "super" | "logo" | "win" | "meta" => mods.logo = true,
            "ctrl" | "control" => mods.ctrl = true,
            "alt" => mods.alt = true,
            "shift" => mods.shift = true,
            "" => return None,
            _ => {
                if key.is_some() {
                    return None;
                }
                let sym = xkb::keysym_from_name(part, xkb::KEYSYM_CASE_INSENSITIVE);
                if sym.raw() == keysyms::KEY_NoSymbol {
                    return None;
                }
                key = Some(lower(sym.raw()));
            }
        }
    }
    key.map(|k| (mods, k))
}

/// Letters compare in lower case, so Shift does not change which key a binding means.
pub fn lower(raw: u32) -> u32 {
    if (0x41..=0x5a).contains(&raw) {
        raw + 0x20
    } else {
        raw
    }
}

/// A binding as the shortcut lists read it (Settings > Keyboard Shortcuts, the panel's card): the modifier mask (Shift
/// 1, Ctrl 4, Alt 8, Super 64), the key's xkb name, what it does, and its kind (`release` for a tap, `repeat`, `locked`; comma
/// separated, `-` for none).
pub fn listed(b: &Binding) -> (u32, String, String, String) {
    let m = &b.mods;
    let mask = m.shift as u32 | (m.ctrl as u32) << 2 | (m.alt as u32) << 3 | (m.logo as u32) << 6;
    let kinds: Vec<&str> =
        [(b.tap(), "release"), (b.repeat, "repeat"), (works_locked(b), "locked")].into_iter().filter(|k| k.0).map(|k| k.1).collect();
    let kind = if kinds.is_empty() { "-".to_string() } else { kinds.join(",") };
    (mask, xkb::keysym_get_name(xkb::Keysym::new(b.sym)), b.desc.clone(), kind)
}

/// The mouse's bindings, built in (Super and the left button moves the window under the pointer, Super and the right button
/// resizes it: state.rs's super_drag), as the lists show them: the modifier mask, the button (`mouse:` and its evdev code), what
/// it does.
pub const MOUSE: [(u32, &str, &str); 2] = [(64, "mouse:272", "Move the window"), (64, "mouse:273", "Resize the window")];

/// What an action does, in words.
pub fn describe(a: &Action) -> String {
    match a {
        Action::None => "Nothing".into(),
        Action::ToggleStart => "Start menu".into(),
        Action::Clipboard => "Clipboard history".into(),
        Action::Assistant => "Ask the assistant".into(),
        Action::Calendar => "Calendar".into(),
        Action::Fylgja(n) => format!("Fylgja, section {n}"),
        Action::Close => "Close the window".into(),
        Action::Maximize => "Maximize (again: restore)".into(),
        Action::Restore => "Restore, or minimize".into(),
        Action::Fullscreen => "Full screen".into(),
        Action::Minimize => "Minimize".into(),
        Action::ShowMinimized => "Show minimized windows".into(),
        Action::SnapLeft => "Left half".into(),
        Action::SnapRight => "Right half".into(),
        Action::NextWindow => "Switch windows".into(),
        Action::PrevWindow => "Switch windows, backwards".into(),
        Action::CommitSwitcher | Action::CancelSwitcher => "Window switcher".into(),
        Action::TaskView => "Task view of the windows (not available yet)".into(),
        Action::ToggleFloat => "Float or tile the window".into(),
        Action::Workspace(n) => format!("Desktop {}", n + 1),
        Action::MoveToWorkspace(n) => format!("Move the window to desktop {}", n + 1),
        Action::WorkspaceNext => "Next desktop".into(),
        Action::WorkspacePrev => "Previous desktop".into(),
        Action::Lock => "Lock the screen".into(),
        Action::Osk => OSK.into(),
        Action::Quit => "End the session".into(),
        Action::Exec(cmd) => format!("Run {cmd}"),
    }
}

/// The on-screen keyboard's words (Win+Ctrl+O on Windows too).
const OSK: &str = "On-screen keyboard (again: hides it)";

fn b(combo: &str, action: Action, desc: &str) -> Binding {
    let (mods, sym) = parse_combo(combo).expect("built-in shortcut");
    Binding { mods, sym, action, desc: desc.into(), repeat: false, own: None }
}

fn exec(cmd: &str) -> Action {
    Action::Exec(cmd.into())
}

/// The built-in table: the desktop's shortcuts, in the order the lists show them. docs/SHORTCUTS.md is made from it.
pub fn defaults() -> Vec<Binding> {
    const ASK: &str = "Talk to the assistant (tap to talk hands-free, tap again to end)";
    const CLOSE: &str = "Close the window (programs that keep running: hide it)";
    const SHOT: &str = "Screenshot (area, window or screen)";
    const FIND: &str = "Find my mouse (press Ctrl twice)";
    let mut v = vec![
        b("Super+Super_L", Action::ToggleStart, "Start menu"),
        b("Super+Super_R", Action::ToggleStart, "Start menu"),
        b("Super+S", Action::Assistant, ASK),
        b("Ctrl+Alt+S", Action::Assistant, ASK),
        b("Super+V", Action::Clipboard, "Clipboard history and snippets"),
        b("Super+C", Action::Calendar, "Calendar"),
        b("Super+N", exec("yggdrasil-panelctl notifications"), "Notifications"),
        b("Super+A", exec("yggdrasil-panelctl quick-settings"), "Quick settings (Fylgja's Controls in the macOS-style layout)"),
        b("Super+B", exec("yggdrasil-panelctl keyboard"), "Keyboard to the notification, the dock and the bar (again: to the next)"),
        b("Super+E", exec("minos"), "Files (Minos)"),
        b("Super+I", exec("yggdrasil-settings"), "Settings"),
        b("Super+Return", exec("ghostty"), "Terminal"),
        b("Super+L", Action::Lock, "Lock the screen"),
        b("Ctrl+Shift+Escape", exec("yggdrasil-taskmanager"), "Task Manager (again: brings it to the front)"),
        b("Alt+F4", Action::Close, CLOSE),
        b("Super+Q", Action::Close, CLOSE),
        b("Super+F", Action::Fullscreen, "Full screen"),
        b("Super+Up", Action::Maximize, "Maximize (again: restore), or focus up on a tiling screen"),
        b("Super+Down", Action::Minimize, "Minimize, or focus down on a tiling screen"),
        b("Super+W", Action::Close, "Close the window (as in Omarchy)"),
        b("Super+Shift+M", Action::ShowMinimized, "Show minimized windows"),
        b("Super+Left", Action::SnapLeft, "Left half, or focus left on a tiling screen"),
        b("Super+Right", Action::SnapRight, "Right half, or focus right on a tiling screen"),
        b("Super+T", Action::ToggleFloat, "Tile or float the window"),
        b("Alt+Tab", Action::NextWindow, "Next window"),
        b("Alt+Shift+Tab", Action::PrevWindow, "Previous window"),
        b("Super+Tab", Action::TaskView, "Task view of the windows (not available yet)"),
        b("Super+Ctrl+Left", Action::WorkspacePrev, "Previous desktop"),
        b("Super+Ctrl+Right", Action::WorkspaceNext, "Next desktop"),
    ];
    for n in 1..=crate::tiling::WORKSPACES {
        v.push(b(&format!("Super+Ctrl+{n}"), Action::Workspace(n - 1), &format!("Desktop {n}")));
        v.push(b(&format!("Super+Ctrl+Shift+{n}"), Action::MoveToWorkspace(n - 1), &format!("Move the window to desktop {n}")));
    }
    v.extend([
        b("Print", exec("yggdrasil-shot"), SHOT),
        b("Super+Shift+S", exec("yggdrasil-shot"), SHOT),
        b("Super+Shift+T", exec("yggdrasil-shot --text"), "Copy text from the screen (area, window or screen)"),
        b("Super+Shift+C", exec("yggdrasil-colorpicker"), "Color picker"),
        b("Super+Ctrl+Shift+M", exec("yggdrasil-colorpicker --ruler"), "Screen ruler"),
        b("Super+slash", exec("yggdrasil-panelctl shortcuts"), "Keyboard shortcuts"),
        Binding { repeat: true, ..b("Super+Alt+equal", exec("yggdrasil-zoom in"), "Magnifier: zoom in around the pointer") },
        Binding { repeat: true, ..b("Super+Alt+minus", exec("yggdrasil-zoom out"), "Magnifier: zoom out") },
        b("Super+Alt+0", exec("yggdrasil-zoom off"), "Magnifier off"),
        b("Super+Alt+S", exec("yggdrasil-screen-reader"), "Screen reader (Orca) on or off"),
        b("Super+Ctrl+O", Action::Osk, OSK),
        b("Ctrl+Control_L", exec("yggdrasil-panelctl cursor-tap"), FIND),
        b("Ctrl+Control_R", exec("yggdrasil-panelctl cursor-tap"), FIND),
        b("Super+Shift+Z", exec("yggdrasil-panelctl zones"), "Window zones for the window in front"),
    ]);
    // the multimedia keys (yggdrasil-mediakey: PipeWire volume, the running music player, brightness), also on the lock screen;
    // no words of their own (the lists name them after their key), volume and brightness repeat
    for (key, what) in [
        ("XF86AudioRaiseVolume", "volume-up"),
        ("XF86AudioLowerVolume", "volume-down"),
        ("XF86AudioMute", "mute"),
        ("XF86AudioMicMute", "mic-mute"),
        ("XF86AudioPlay", "play-pause"),
        ("XF86AudioPause", "play-pause"),
        ("XF86AudioNext", "next"),
        ("XF86AudioPrev", "previous"),
        ("XF86AudioStop", "stop"),
        ("XF86MonBrightnessUp", "brightness-up"),
        ("XF86MonBrightnessDown", "brightness-down"),
    ] {
        let repeat = what.contains("volume") || what.contains("brightness");
        v.push(Binding { repeat, ..b(key, exec(&format!("yggdrasil-mediakey {what}")), "") });
    }
    // a laptop's other top-row keys: screens, airplane mode, notifications, the star key
    for (key, what, words) in [
        ("XF86Display", "display", "Screens"),
        ("XF86RFKill", "airplane", "Airplane mode"),
        ("XF86WLAN", "airplane", "Airplane mode"),
        ("XF86NotificationCenter", "notifications", "Notifications"),
        ("XF86Favorites", "favorite", "Star key"),
    ] {
        v.push(b(key, exec(&format!("yggdrasil-mediakey {what}")), words));
    }
    // the computer's own power button, which logind answers by itself: this only says why when an update holds the computer on
    v.push(b("XF86PowerOff", exec("yggdrasil-logout power-button"), "During an update: shut down when it's finished"));
    v
}

/// The built-in table with the user's lines applied. Lines that make no sense are skipped (and listed in the second value).
pub fn load(text: &str) -> (Vec<Binding>, Vec<String>) {
    let built_in = defaults();
    let mut v = built_in.clone();
    let mut bad = vec![];
    for line in text.lines() {
        let command = without_comment(line);
        let comment = line[command.len()..].trim_start_matches('#').trim();
        let line = command.trim();
        if line.is_empty() {
            continue;
        }
        let Some((combo, action)) = line.split_once('=') else {
            bad.push(line.to_string());
            continue;
        };
        match (parse_combo(combo), parse_action(action)) {
            (Some((mods, sym)), Some(action)) => {
                v.retain(|x| !(x.mods == mods && x.sym == sym));
                if action != Action::None {
                    // a built-in shortcut on other keys keeps its words, and goes on repeating
                    let (desc, repeat) = match built_in.iter().find(|x| x.action == action) {
                        Some(x) => (x.desc.clone(), x.repeat && !is_modifier(sym)),
                        None => (Some(comment).filter(|c| !c.is_empty()).map_or_else(|| describe(&action), str::to_string), false),
                    };
                    v.push(Binding { mods, sym, action, desc, repeat, own: Some(combo.trim().to_string()) });
                }
            }
            _ => bad.push(line.to_string()),
        }
    }
    (v, bad)
}

/// A line up to its comment. (In a command, `#` in the middle of a word is a part of it, as in the shell.)
fn without_comment(line: &str) -> &str {
    let at = line.char_indices().find(|(i, c)| *c == '#' && !line[..*i].ends_with(|c: char| !c.is_whitespace())).map(|(i, _)| i);
    &line[..at.unwrap_or(line.len())]
}

/// The keys of a binding as shortcuts.conf has them.
pub fn combo_text(mods: Mods, sym: u32) -> String {
    let held = [(mods.logo, "Super+"), (mods.ctrl, "Ctrl+"), (mods.alt, "Alt+"), (mods.shift, "Shift+")];
    let held: String = held.iter().filter(|m| m.0).map(|m| m.1).collect();
    held + &xkb::keysym_get_name(xkb::Keysym::new(sym))
}

/// An action as shortcuts.conf has it (`parse_action` reads it again).
fn action_text(a: &Action) -> String {
    match a {
        Action::ToggleStart => "start".into(),
        Action::Clipboard => "clipboard".into(),
        Action::Assistant => "assistant".into(),
        Action::Calendar => "calendar".into(),
        Action::Fylgja(n) => format!("fylgja {n}"),
        Action::Close => "close".into(),
        Action::Maximize => "maximize".into(),
        Action::Restore => "restore".into(),
        Action::Fullscreen => "fullscreen".into(),
        Action::Minimize => "minimize".into(),
        Action::ShowMinimized => "minimized".into(),
        Action::SnapLeft => "snap-left".into(),
        Action::SnapRight => "snap-right".into(),
        Action::NextWindow => "next-window".into(),
        Action::PrevWindow => "prev-window".into(),
        Action::TaskView => "task-view".into(),
        Action::ToggleFloat => "toggle-float".into(),
        Action::Workspace(n) => format!("workspace {}", n + 1),
        Action::MoveToWorkspace(n) => format!("move-to-workspace {}", n + 1),
        Action::WorkspaceNext => "next-workspace".into(),
        Action::WorkspacePrev => "prev-workspace".into(),
        Action::Lock => "lock".into(),
        Action::Osk => "osk".into(),
        Action::Quit => "quit".into(),
        Action::Exec(cmd) => format!("exec {cmd}"),
        // (the switcher's own, on no keys)
        Action::None | Action::CommitSwitcher | Action::CancelSwitcher => "none".into(),
    }
}

/// Every shortcut as Settings changes them: the keys and the action as shortcuts.conf has them, what it does, its kinds (as
/// `listed`) and where it comes from: `-` (built in), `own KEYS` (the file's line for KEYS), or a built-in one that does nothing
/// now: `off KEYS` (the file's line KEYS = none) or `taken` (its keys do something else).
pub fn listed_all(bindings: &[Binding], text: &str) -> Vec<[String; 5]> {
    let line = |b: &Binding, from: String| [combo_text(b.mods, b.sym), action_text(&b.action), b.desc.clone(), listed(b).3, from];
    let mut out: Vec<_> = bindings.iter().map(|b| line(b, b.own.as_ref().map_or("-".into(), |k| format!("own {k}")))).collect();
    for b in defaults() {
        match find(bindings, b.mods, b.sym) {
            Some(now) if now.action == b.action => {}
            Some(_) => out.push(line(&b, "taken".into())),
            None => {
                let by = text.lines().rev().find_map(|l| {
                    let keys = without_comment(l).split_once('=')?.0.trim();
                    (parse_combo(keys) == Some((b.mods, b.sym))).then(|| keys.to_string())
                });
                out.push(line(&b, format!("off {}", by.unwrap_or_default())));
            }
        }
    }
    out
}

pub fn config_path() -> std::path::PathBuf {
    if let Some(p) = std::env::var_os("YGGDRASIL_COMPOSITOR_SHORTCUTS") {
        return p.into();
    }
    yggdrasil_conf::dirs::config().join("shortcuts.conf")
}

pub fn find(bindings: &[Binding], mods: Mods, sym: u32) -> Option<&Binding> {
    bindings.iter().find(|x| x.mods == mods && x.sym == sym)
}

pub fn is_super(sym: u32) -> bool {
    sym == keysyms::KEY_Super_L || sym == keysyms::KEY_Super_R
}

/// A modifier key itself (a tap binding's key).
pub fn is_modifier(sym: u32) -> bool {
    use keysyms as k;
    [
        k::KEY_Super_L,
        k::KEY_Super_R,
        k::KEY_Control_L,
        k::KEY_Control_R,
        k::KEY_Alt_L,
        k::KEY_Alt_R,
        k::KEY_Shift_L,
        k::KEY_Shift_R,
        k::KEY_Meta_L,
        k::KEY_Meta_R,
    ]
    .contains(&sym)
}

pub fn is_alt(sym: u32) -> bool {
    sym == keysyms::KEY_Alt_L || sym == keysyms::KEY_Alt_R
}

/// Is this key one of the modifiers that hold the switcher open?
pub fn is_held_modifier(sym: u32, hold: Mods) -> bool {
    (hold.alt && is_alt(sym))
        || (hold.ctrl && (sym == keysyms::KEY_Control_L || sym == keysyms::KEY_Control_R))
        || (hold.logo && is_super(sym))
}

pub fn is_escape(sym: u32) -> bool {
    sym == keysyms::KEY_Escape
}

/// The virtual terminal a key asks for: xkb gives Ctrl+Alt+F1..F12 as XF86Switch_VT_1..12 (the hardware backend switches).
pub fn switch_vt(modified_sym: u32) -> Option<i32> {
    (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12)
        .contains(&modified_sym)
        .then(|| (modified_sym - keysyms::KEY_XF86Switch_VT_1) as i32 + 1)
}

/// The media keys (volume, microphone, player, brightness) start their programs on the lock screen too. No other shortcut runs
/// while the screen is locked, nor a media key's that acts on the windows: the switcher would take the lock screen's keyboard.
pub fn works_locked(b: &Binding) -> bool {
    use keysyms as k;
    let media = [
        k::KEY_XF86AudioRaiseVolume,
        k::KEY_XF86AudioLowerVolume,
        k::KEY_XF86AudioMute,
        k::KEY_XF86AudioMicMute,
        k::KEY_XF86AudioPlay,
        k::KEY_XF86AudioPause,
        k::KEY_XF86AudioNext,
        k::KEY_XF86AudioPrev,
        k::KEY_XF86AudioStop,
        k::KEY_XF86MonBrightnessUp,
        k::KEY_XF86MonBrightnessDown,
    ];
    media.contains(&b.sym) && matches!(b.action, Action::Exec(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_parse() {
        let (m, k) = parse_combo("Super+Shift+Left").unwrap();
        assert!(m.logo && m.shift && !m.ctrl);
        assert_eq!(k, keysyms::KEY_Left);
        assert!(parse_combo("Super+").is_none());
        assert!(parse_combo("Super+Nonsense").is_none());
        assert!(parse_combo("Ctrl+A+B").is_none());
    }

    #[test]
    fn letters_are_case_free() {
        assert_eq!(parse_combo("Super+E"), parse_combo("super+e"));
    }

    #[test]
    fn actions_parse() {
        assert_eq!(parse_action("exec minos /tmp"), Some(Action::Exec("minos /tmp".into())));
        assert_eq!(parse_action("fylgja 4"), Some(Action::Fylgja(4)));
        assert_eq!(parse_action("exec"), None);
        assert_eq!(parse_action("workspace 2"), Some(Action::Workspace(1)));
        assert_eq!(parse_action("task-view"), Some(Action::TaskView));
        assert_eq!(parse_action("osk"), Some(Action::Osk));
        assert_eq!(parse_action("workspace 0"), None);
        assert_eq!(parse_action("dance"), None);
    }

    #[test]
    fn the_user_changes_and_removes_bindings() {
        let (v, bad) = load("Super+E = exec thunar\nSuper+Q = none\nAlt+X = close\nnonsense\n");
        let (m, e) = parse_combo("Super+E").unwrap();
        assert_eq!(find(&v, m, e).unwrap().action, Action::Exec("thunar".into()));
        let (m, q) = parse_combo("Super+Q").unwrap();
        assert!(find(&v, m, q).is_none());
        let (m, x) = parse_combo("Alt+X").unwrap();
        assert_eq!(find(&v, m, x).unwrap().action, Action::Close);
        assert_eq!(bad, vec!["nonsense".to_string()]);
    }

    /// What Settings writes is read again as the same: each built-in shortcut's keys and action.
    #[test]
    fn every_shortcut_is_written_as_it_is_read() {
        for b in defaults() {
            assert_eq!(parse_combo(&combo_text(b.mods, b.sym)), Some((b.mods, b.sym)), "{b:?}");
            assert_eq!(parse_action(&action_text(&b.action)), Some(b.action.clone()), "{b:?}");
        }
        for a in ["fylgja 3", "restore", "quit", "exec a b  c", "move-to-workspace 2"] {
            assert_eq!(action_text(&parse_action(a).unwrap()), a);
        }
    }

    #[test]
    fn a_shortcut_on_other_keys_keeps_its_words() {
        let (v, _) = load("Super+E = none\nSuper+Y = exec minos\nCtrl+F9 = exec yggdrasil-zoom in # closer\nF8 = exec show #a#b\n");
        let on = |keys: &str| parse_combo(keys).and_then(|(m, s)| find(&v, m, s));
        assert!(on("Super+E").is_none());
        assert_eq!(on("Super+Y").map(|b| (b.desc.as_str(), b.repeat)), Some(("Files (Minos)", false)));
        assert_eq!(on("Ctrl+F9").map(|b| b.repeat), Some(true), "the magnifier goes on while held");
        assert_eq!(on("F8").map(|b| (b.action.clone(), b.desc.as_str())), Some((exec("show"), "a#b")));
        let (v, _) = load("F8 = exec show a#b\n");
        assert_eq!(v.last().unwrap().action, exec("show a#b"));
    }

    #[test]
    fn what_was_changed_is_listed_with_its_line() {
        let text = "super + e = none\nWin+Y = exec minos\nSuper+L = close\n";
        let (v, _) = load(text);
        let all = listed_all(&v, text);
        let from =
            |keys: &str| -> Vec<(&str, &str)> { all.iter().filter(|l| l[0] == keys).map(|l| (l[1].as_str(), l[4].as_str())).collect() };
        assert_eq!(from("Super+y"), [("exec minos", "own Win+Y")]);
        assert_eq!(from("Super+e"), [("exec minos", "off super + e")]);
        assert_eq!(from("Super+l"), [("close", "own Super+L"), ("lock", "taken")]);
        assert_eq!(from("Super+q"), [("close", "-")]);
        assert_eq!(all.len(), defaults().len() + 2);
    }

    /// The bindings as the shortcut lists read them: the mouse's two, then the built-in table.
    fn as_listed() -> Vec<yggdrasil_conf::shortcuts::Bind> {
        use yggdrasil_conf::shortcuts::Bind;
        let mut v: Vec<Bind> = MOUSE
            .iter()
            .map(|(mask, key, desc)| Bind { modmask: *mask, key: key.to_string(), desc: desc.to_string(), release: false })
            .collect();
        v.extend(defaults().iter().map(|b| {
            let (modmask, key, desc, kind) = listed(b);
            Bind { modmask, key, desc, release: kind.split(',').any(|x| x == "release") }
        }));
        v
    }

    /// docs/SHORTCUTS.md's desktop part is made from the built-in table, so the table cannot change without the doc showing
    /// it; with YGGDRASIL_WRITE_DOCS=1 this writes it (the apps' part after it is kept as it is), otherwise it fails when it
    /// is stale.
    #[test]
    fn the_shortcuts_doc_is_current() {
        use yggdrasil_conf::shortcuts::{list, markdown, ranges, APPS_HEADING};
        let doc = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SHORTCUTS.md");
        let have = std::fs::read_to_string(&doc).unwrap_or_default();
        let apps = have.find(APPS_HEADING).map(|i| &have[i..]).expect("docs/SHORTCUTS.md has the apps' part (## In the apps)");
        let want = format!("{}\n{}", markdown(&ranges(list(&as_listed()))), apps);
        if std::env::var_os("YGGDRASIL_WRITE_DOCS").is_some() {
            std::fs::write(&doc, &want).unwrap();
        }
        let have = std::fs::read_to_string(&doc).unwrap_or_default();
        assert!(have == want, "docs/SHORTCUTS.md is out of date: YGGDRASIL_WRITE_DOCS=1 cargo test the_shortcuts_doc_is_current");
    }

    /// Win+A, as Windows 11 has it: quick settings through the panel (yggdrasil-panelctl quick-settings, which is Fylgja's
    /// Controls in the macOS-style layout), on a key no other built-in shortcut takes.
    #[test]
    fn win_a_opens_quick_settings() {
        let (mods, sym) = parse_combo("Super+A").unwrap();
        let on_it: Vec<Binding> = defaults().into_iter().filter(|b| b.mods == mods && b.sym == sym).collect();
        assert_eq!(on_it.len(), 1, "one binding on Win+A");
        assert_eq!(on_it[0].action, Action::Exec("yggdrasil-panelctl quick-settings".into()));
    }

    /// The table's size, and the keys that go on while held: the magnifier's two and the volume and brightness keys.
    #[test]
    fn the_table_has_its_size_and_the_keys_that_repeat() {
        assert_eq!(as_listed().len(), 80);
        let mut repeating: Vec<(u32, String)> = defaults().iter().filter(|b| b.repeat).map(listed).map(|(m, k, _, _)| (m, k)).collect();
        repeating.sort();
        let want: Vec<(u32, String)> = [
            (0, "XF86AudioLowerVolume"),
            (0, "XF86AudioRaiseVolume"),
            (0, "XF86MonBrightnessDown"),
            (0, "XF86MonBrightnessUp"),
            (72, "equal"),
            (72, "minus"),
        ]
        .iter()
        .map(|(m, k)| (*m, k.to_string()))
        .collect();
        assert_eq!(repeating, want);
    }

    #[test]
    fn taps_are_the_bindings_on_a_modifier_key() {
        let d = defaults();
        let taps: Vec<String> = d.iter().filter(|b| b.tap()).map(|b| listed(b).1).collect();
        assert_eq!(taps, ["Super_L", "Super_R", "Control_L", "Control_R"]);
        let (m, s) = parse_combo("Super+Super_L").unwrap();
        assert!(m.logo && is_modifier(s));
        let mute = d.iter().find(|b| listed(b).1 == "XF86AudioMute").unwrap();
        assert_eq!(listed(mute).3, "locked");
        let up = d.iter().find(|b| listed(b).1 == "XF86AudioRaiseVolume").unwrap();
        assert_eq!(listed(up).3, "repeat,locked");
        assert_eq!([&d[0], &d[1], &d[2]].map(|b| listed(b).3), ["release", "release", "-"]);
    }

    #[test]
    fn the_built_in_table_has_no_duplicates() {
        let d = defaults();
        for (i, a) in d.iter().enumerate() {
            assert!(!d[i + 1..].iter().any(|x| x.mods == a.mods && x.sym == a.sym), "{:?}", a);
        }
    }

    #[test]
    fn ctrl_alt_f_keys_are_virtual_terminals() {
        assert_eq!(switch_vt(keysyms::KEY_XF86Switch_VT_1), Some(1));
        assert_eq!(switch_vt(keysyms::KEY_XF86Switch_VT_12), Some(12));
        assert_eq!(switch_vt(keysyms::KEY_F1), None, "F1 on its own is a plain key");
        assert_eq!(switch_vt(keysyms::KEY_XF86Switch_VT_12 + 1), None);
    }
}
