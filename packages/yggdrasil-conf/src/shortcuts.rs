//! The keyboard shortcuts as people read them ("Win + Shift + S", "Screenshots"), shared by Settings > Peripherals > Keyboard > Shortcuts, the panel's
//! cheat sheet (Super+/) and docs/SHORTCUTS.md. The binds come from the compositor (its control socket's `binds`, through yggdrasil-wm,
//! parsed by the caller into `Bind`); the doc is made from the compositor's built-in table (`markdown`), and a test there keeps it current
//! (packages/compositor/src/shortcuts.rs).

/// One bind as the compositor reports it: the modifier mask (Shift 1, Ctrl 4, Alt 8, Super 64), the key and its description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bind {
    pub modmask: u32,
    pub key: String,
    pub desc: String,
    pub release: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub keys: String,
    pub what: String,
    pub group: &'static str,
}

/// A shortcut as it can be changed: a line of the compositor's `shortcuts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The keys and what they do, as ~/.config/yggdrasil/shortcuts.conf has them ("Super+Shift+s", "exec yggdrasil-shot").
    pub keys: String,
    pub action: String,
    pub what: String,
    /// A modifier pressed and let go by itself (Win for the start menu).
    pub tap: bool,
    pub from: Origin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    BuiltIn,
    /// A line of the person's, and its keys as they are written there.
    Own(String),
    /// Built in, and does nothing: the person's line "KEYS = none".
    Off(String),
    /// Built in, and does nothing: its keys do something else now.
    Taken,
}

impl Line {
    pub fn parse(line: &str) -> Option<Line> {
        let p: Vec<&str> = line.split('\t').collect();
        let [keys, action, what, kind, from] = p.as_slice() else { return None };
        let from = match from.split_once(' ').unwrap_or((from, "")) {
            ("-", _) => Origin::BuiltIn,
            ("own", w) => Origin::Own(w.into()),
            ("off", w) => Origin::Off(w.into()),
            ("taken", _) => Origin::Taken,
            _ => return None,
        };
        let tap = kind.split(',').any(|k| k == "release");
        Some(Line { keys: keys.to_string(), action: action.to_string(), what: what.to_string(), tap, from })
    }

    /// As the lists have it.
    pub fn bind(&self) -> Bind {
        Bind { desc: self.what.clone(), release: self.tap, ..bind_of(&self.keys) }
    }

    pub fn works(&self) -> bool {
        matches!(self.from, Origin::BuiltIn | Origin::Own(_))
    }
}

/// Keys as shortcuts.conf has them ("Super+Shift+s") as a bind that does nothing yet.
pub fn bind_of(combo: &str) -> Bind {
    let mut parts = combo.split('+').rev();
    let key = parts.next().unwrap_or_default().to_string();
    let modmask = parts.fold(0, |m, p| {
        m | match p {
            "Super" => 64,
            "Ctrl" => 4,
            "Alt" => 8,
            "Shift" => 1,
            _ => 0,
        }
    });
    Bind { modmask, key, desc: String::new(), release: false }
}

/// shortcuts.conf without its lines for the keys `gone` (as they are written there) and with a line for each of `new`: keys and
/// what they do. Every other line, comments too, stays as it is.
pub fn changed(old: &[u8], gone: &[String], new: &[(String, String)]) -> Vec<u8> {
    let end = crate::conffile::end_of(old);
    let is_gone = |line: &[u8]| {
        let line = String::from_utf8_lossy(line);
        let keys = line.split_once('=').map(|(k, _)| k.trim());
        keys.is_some_and(|k| !k.starts_with('#') && (gone.iter().any(|g| g == k) || new.iter().any(|(n, _)| n == k)))
    };
    let mut out: Vec<u8> = crate::conffile::lines(old).filter(|l| !is_gone(l)).flatten().copied().collect();
    if old.is_empty() && !new.is_empty() {
        out.extend(HEAD.replace('\n', end).as_bytes());
    }
    for (keys, action) in new {
        crate::conffile::add(&mut out, &format!("{keys} = {action}"), end);
    }
    out
}

/// What a new shortcuts.conf starts with: how to write a line (the compositor's own words, packages/compositor/src/shortcuts.rs).
pub const HEAD: &str =
    "# Your own keyboard shortcuts, one per line (they change Yggdrasil's built-in ones). Settings > Peripherals > Keyboard > Shortcuts\n\
# writes them too. Lines that make no sense are skipped. # starts a comment; behind a program it is the name in the lists.\n\
#\n\
#   Super+E = exec minos          a program\n\
#   Alt+Tab = next-window         one of the actions below\n\
#   Super+Q = none                removes a built-in shortcut\n\
#\n\
# Actions: start, clipboard, assistant, calendar, fylgja N, close, maximize, restore, fullscreen, minimize, minimized,\n\
# snap-left, snap-right, next-window, prev-window, task-view, toggle-float, workspace N, move-to-workspace N,\n\
# next-workspace, prev-workspace, lock, osk, quit, exec COMMAND, none. Modifiers: Super (or Win), Ctrl, Alt, Shift.\n";

/// Where the hand-written part of docs/SHORTCUTS.md starts: the apps' own keys.
pub const APPS_HEADING: &str = "## In the apps";

/// The groups, in the order they are shown.
pub const GROUPS: [&str; 8] = ["Windows", "Desktops", "Apps", "System", "Mouse", "Screenshots", "Media keys", "Other"];

/// A key's name as written on the keyboard ("Esc", "←", "/"); empty for a modifier pressed on its own (Super for the start menu).
pub fn key_name(key: &str) -> String {
    let named = match key.to_ascii_uppercase().as_str() {
        "CODE:10" => "1",
        "CODE:11" => "2",
        "CODE:12" => "3",
        "CODE:13" => "4",
        "CODE:14" => "5",
        "RETURN" => "Return",
        "ESCAPE" => "Esc",
        "PRINT" => "Print Screen",
        "SPACE" => "Space",
        "TAB" => "Tab",
        "UP" => "↑",
        "DOWN" => "↓",
        "LEFT" => "←",
        "RIGHT" => "→",
        "PRIOR" | "PAGE_UP" => "Page Up",
        "NEXT" | "PAGE_DOWN" => "Page Down",
        "BACKSPACE" => "Backspace",
        "COMMA" => ",",
        "PERIOD" => ".",
        "SEMICOLON" => ";",
        "APOSTROPHE" => "'",
        "BRACKETLEFT" => "[",
        "BRACKETRIGHT" => "]",
        "BACKSLASH" => "\\",
        "PLUS" => "+",
        "NUMBERSIGN" => "#",
        "SLASH" => "/",
        "GRAVE" => "`",
        "MINUS" => "−",
        "EQUAL" => "=",
        "SUPER_L" | "SUPER_R" | "CONTROL_L" | "CONTROL_R" | "ALT_L" | "ALT_R" | "SHIFT_L" | "SHIFT_R" => return String::new(),
        "MOUSE:272" => "Left drag",
        "MOUSE:273" => "Right drag",
        "MOUSE:274" => "Middle click",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    if let Some(rest) = key.strip_prefix("XF86") {
        return media_name(rest).unwrap_or(rest).to_string();
    }
    let mut c = key.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()).unwrap_or_default()
}

fn media_name(k: &str) -> Option<&'static str> {
    Some(match k {
        "AudioRaiseVolume" => "Volume up",
        "AudioLowerVolume" => "Volume down",
        "AudioMute" => "Mute",
        "AudioMicMute" => "Microphone mute",
        "AudioPlay" => "Play",
        "AudioPause" => "Pause",
        "AudioNext" => "Next track",
        "AudioPrev" => "Previous track",
        "AudioStop" => "Stop",
        "MonBrightnessUp" => "Brightness up",
        "MonBrightnessDown" => "Brightness down",
        "PowerOff" => "Power button",
        _ => return None,
    })
}

/// A bind's keys, as on Windows ("Win + Shift + Q"). A modifier on its own reads as itself ("Win", "Ctrl").
pub fn keys(modmask: u32, key: &str) -> String {
    let mut parts: Vec<String> = vec![];
    for (bit, name) in [(64, "Win"), (4, "Ctrl"), (8, "Alt"), (1, "Shift")] {
        if modmask & bit != 0 {
            parts.push(name.to_string());
        }
    }
    let k = key_name(key);
    if !k.is_empty() {
        parts.push(k);
    }
    parts.join(" + ")
}

/// Which group a shortcut belongs in, from its key and what it does.
pub fn group(key: &str, what: &str) -> &'static str {
    let w = what.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|x| w.contains(x));
    if key.starts_with("XF86") {
        "Media keys"
    } else if key.to_ascii_lowercase().starts_with("mouse:") || has(&["mouse", "pointer"]) {
        "Mouse"
    } else if has(&["screenshot", "screen recording", "text from the screen"]) {
        "Screenshots"
    } else if has(&["desktop", "workspace"]) {
        "Desktops"
    } else if has(&["window", "task view", "maximize", "minimize", "full screen", "half", "tile", "snap"]) {
        "Windows"
    } else if has(&["lock", "start menu", "notification", "calendar", "settings", "running programs", "shortcuts", "log out", "power"]) {
        "System"
    } else if w.is_empty() {
        "Other"
    } else {
        "Apps"
    }
}

/// The list to show: each shortcut once, the release half of a hold-to-talk pair left out, binds with no description named after
/// their key when it says what it does (the media keys) and listed under Other when it does not. Sorted by group.
pub fn list(binds: &[Bind]) -> Vec<Shortcut> {
    let mut out: Vec<Shortcut> = vec![];
    for b in binds {
        let mut what = b.desc.trim().to_string();
        if b.release && what.contains("let go") {
            continue;
        }
        let mut k = keys(b.modmask, &b.key);
        if k.is_empty() {
            continue;
        }
        // "Find my mouse (press Ctrl twice)": the keys are the double tap, the name is what it does
        if let Some(i) = what.find(" (press ") {
            if let Some(times) = what[i + 8..].strip_suffix(')').and_then(|t| t.rsplit_once(' ')) {
                k = format!("{} {}", times.0, times.1);
                what.truncate(i);
            }
        }
        if what.is_empty() {
            // a second action on keys already listed (Alt+Tab also raises the window): not a shortcut of its own
            if out.iter().any(|s| s.keys == k) {
                continue;
            }
            what = b.key.strip_prefix("XF86").and_then(media_name).map(str::to_string).unwrap_or_else(|| "No description".into());
        }
        let group = if what == "No description" { "Other" } else { group(&b.key, &what) };
        if !out.iter().any(|s| s.keys == k && s.what == what) {
            out.push(Shortcut { keys: k, what, group });
        }
    }
    out.sort_by_key(|s| GROUPS.iter().position(|g| *g == s.group).unwrap_or(GROUPS.len()));
    out
}

/// A run of numbered shortcuts as one line, as a person would write it: "Win + Ctrl + 1" to "Win + Ctrl + 9" with "Desktop 1" to
/// "Desktop 9" become "Win + Ctrl + 1-9", "Desktop 1-9". A run is three or more shortcuts of a group whose keys and words end in
/// the same number, counting up by one; it stands where its first one stood. For the doc; the live lists show every key.
pub fn ranges(list: Vec<Shortcut>) -> Vec<Shortcut> {
    /// The text before a shortcut's last number, and the number; None when keys and words do not end in the same one.
    fn numbered(s: &Shortcut) -> Option<(&str, &str, u32)> {
        let split = |t: &'_ str| {
            let digits = t.len() - t.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            (digits > 0).then(|| (t[..t.len() - digits].to_string(), t[t.len() - digits..].parse::<u32>().ok()))
        };
        let (k, kn) = split(&s.keys)?;
        let (w, wn) = split(&s.what)?;
        (kn.is_some() && kn == wn).then(|| (&s.keys[..k.len()], &s.what[..w.len()], kn.unwrap_or(0)))
    }
    let mut out: Vec<Shortcut> = vec![];
    let mut used = vec![false; list.len()];
    for i in 0..list.len() {
        if used[i] {
            continue;
        }
        if let Some((k, w, first)) = numbered(&list[i]) {
            // the rest of the run, wherever it is in the group (two runs are often written in turns: desktop 1, move to 1, ...)
            let mut run = vec![i];
            while let Some(next) = (i + 1..list.len())
                .find(|&j| !used[j] && list[j].group == list[i].group && numbered(&list[j]) == Some((k, w, first + run.len() as u32)))
            {
                run.push(next);
            }
            if run.len() >= 3 {
                let last = first + run.len() as u32 - 1;
                out.push(Shortcut { keys: format!("{k}{first}-{last}"), what: format!("{w}{first}-{last}"), group: list[i].group });
                for j in run {
                    used[j] = true;
                }
                continue;
            }
        }
        out.push(list[i].clone());
    }
    out
}

/// The desktop's part of docs/SHORTCUTS.md from the shortcuts (the apps' part follows it, written by hand from `APPS_HEADING`).
pub fn markdown(list: &[Shortcut]) -> String {
    let mut s = String::from(
        "# Keyboard shortcuts\n\nThe desktop's own (Win is the Super key) as Yggdrasil's compositor sets them, then each app's. The desktop's part\n\
         is made from the compositor's built-in table (`YGGDRASIL_WRITE_DOCS=1 cargo test the_shortcuts_doc_is_current` in\n\
         `packages/compositor` writes it again; a test fails while it is out of date); the apps' part, from \"In the apps\" on, is written\n\
         by hand. Settings > Peripherals > Keyboard > Shortcuts and the cheat sheet (Win + /) show the live list, your own additions\n\
         included; in Settings a click on a shortcut's keys gives it others.\n",
    );
    for g in GROUPS {
        let rows: Vec<&Shortcut> = list.iter().filter(|x| x.group == g).collect();
        if rows.is_empty() {
            continue;
        }
        s.push_str(&format!("\n## {g}\n\n| Keys | What it does |\n| --- | --- |\n"));
        for r in rows {
            s.push_str(&format!("| {} | {} |\n", r.keys.replace('|', "\\|"), r.what.replace('|', "\\|")));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(modmask: u32, key: &str, desc: &str) -> Bind {
        Bind { modmask, key: key.into(), desc: desc.into(), release: false }
    }

    #[test]
    fn a_line_that_can_be_changed_is_read() {
        let l = Line::parse("Super+Shift+s\texec yggdrasil-shot\tScreenshot\t-\toff win + shift + s").unwrap();
        assert_eq!((l.from.clone(), l.works()), (Origin::Off("win + shift + s".into()), false));
        assert_eq!(l.bind(), b(65, "s", "Screenshot"));
        assert_eq!(keys(bind_of("Super+Ctrl+Alt+Shift+Left").modmask, "Left"), "Win + Ctrl + Alt + Shift + ←");
        let tap = Line::parse("Super+Super_L\tstart\tStart menu\trelease\t-").unwrap();
        assert!(tap.tap && tap.works() && tap.bind().release);
        for bad in ["", "Super+x\tclose\tClose\t-", "Super+x\tclose\tClose\t-\tnew"] {
            assert_eq!(Line::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_the_lines_for_changed_keys_change() {
        let new = |keys: &str, action: &str| vec![(keys.to_string(), action.to_string())];
        let old = b"# mine\nWin+Y = exec minos  # files\n\nsuper+q=none\n# Win+Y = close";
        let now = changed(old, &["Win+Y".into()], &new("Super+u", "exec minos"));
        assert_eq!(String::from_utf8(now).unwrap(), "# mine\n\nsuper+q=none\n# Win+Y = close\nSuper+u = exec minos\n");
        // a line for the same keys is replaced
        assert_eq!(changed(b"Super+u = close\r\n", &[], &new("Super+u", "none")), b"Super+u = none\r\n");
        // a new file says how to write one, and one with nothing to say is not made
        let first = String::from_utf8(changed(b"", &[], &new("Super+u", "none"))).unwrap();
        assert!(first.starts_with("# Your own") && first.ends_with("\nSuper+u = none\n"));
        assert!(changed(b"", &["x".into()], &[]).is_empty());
    }

    #[test]
    fn keys_read_like_a_keyboard() {
        assert_eq!(keys(65, "M"), "Win + Shift + M");
        assert_eq!(keys(68, "LEFT"), "Win + Ctrl + ←");
        assert_eq!(keys(64, "SUPER_L"), "Win");
        assert_eq!(keys(4, "CONTROL_L"), "Ctrl");
        assert_eq!(keys(64, "mouse:272"), "Win + Left drag");
        assert_eq!(keys(64, "SLASH"), "Win + /");
        assert_eq!(keys(0, "XF86AudioRaiseVolume"), "Volume up");
        assert_eq!(keys(5, "ESCAPE"), "Ctrl + Shift + Esc");
        assert_eq!(keys(64, "Prior"), "Win + Page Up");
    }

    #[test]
    fn grouped_once_each_with_the_unnamed_under_other() {
        let mut talk = b(64, "S", "Talk to the assistant (let go)");
        talk.release = true;
        let l = list(&[
            b(8, "TAB", "Next window"),
            b(8, "TAB", ""),
            b(68, "1", "Desktop 1"),
            b(64, "E", "Files (Minos)"),
            b(64, "S", "Talk to the assistant (hold)"),
            talk,
            b(0, "XF86AudioMute", ""),
            b(64, "mouse:272", "Move the window"),
            b(65, "S", "Screenshot (area, window, or screen)"),
            b(64, "L", "Lock the screen"),
            b(64, "Z", ""),
            b(64, "E", "Files (Minos)"),
            b(65, "T", "Copy text from the screen (area, window, or screen)"),
        ]);
        let get = |k: &str| l.iter().find(|s| s.keys == k).map(|s| (s.what.as_str(), s.group));
        assert_eq!(get("Alt + Tab"), Some(("Next window", "Windows")));
        assert_eq!(get("Win + Ctrl + 1"), Some(("Desktop 1", "Desktops")));
        assert_eq!(get("Win + E"), Some(("Files (Minos)", "Apps")));
        assert_eq!(get("Mute"), Some(("Mute", "Media keys")));
        assert_eq!(get("Win + Left drag"), Some(("Move the window", "Mouse")));
        assert_eq!(get("Win + Shift + S"), Some(("Screenshot (area, window, or screen)", "Screenshots")));
        assert_eq!(get("Win + Shift + T").map(|s| s.1), Some("Screenshots"));
        assert_eq!(get("Win + L"), Some(("Lock the screen", "System")));
        assert_eq!(get("Win + Z"), Some(("No description", "Other")));
        assert_eq!(l.iter().filter(|s| s.keys == "Win + S").count(), 1, "the let-go half is left out");
        assert_eq!(l.iter().filter(|s| s.keys == "Win + E").count(), 1);
        assert_eq!(l.first().map(|s| s.group), Some("Windows"));
        assert_eq!(l.last().map(|s| s.group), Some("Other"));
    }

    #[test]
    fn find_my_mouse_reads_as_a_double_tap() {
        let mut find = b(4, "Control_L", "Find my mouse (press Ctrl twice)");
        find.release = true;
        let list = list(&[find, b(65, "Z", "Window zones for the active window")]);
        let get = |k: &str| list.iter().find(|s| s.keys == k).map(|s| (s.what.clone(), s.group));
        assert_eq!(get("Ctrl twice"), Some(("Find my mouse".into(), "Mouse")));
        assert_eq!(get("Win + Shift + Z"), Some(("Window zones for the active window".into(), "Windows")));
        assert_eq!(group("Tab", "Task view (not available yet)"), "Windows");
    }

    #[test]
    fn numbered_shortcuts_in_a_row_are_one_line_in_the_doc() {
        let mut binds = vec![b(68, "LEFT", "Previous desktop")];
        // written in turns, as the compositor's table has them
        for n in 1..=9 {
            binds.push(b(68, &n.to_string(), &format!("Desktop {n}")));
            binds.push(b(69, &n.to_string(), &format!("Move the window to desktop {n}")));
        }
        // two in a row are no range; nor are numbers that do not match their words
        binds.extend([b(64, "1", "Pinned app 1"), b(64, "2", "Pinned app 2"), b(72, "3", "Something 4")]);
        let l = ranges(list(&binds));
        let rows: Vec<(&str, &str)> = l.iter().map(|s| (s.keys.as_str(), s.what.as_str())).collect();
        assert!(rows.contains(&("Win + Ctrl + 1-9", "Desktop 1-9")), "{rows:?}");
        assert!(rows.contains(&("Win + Ctrl + Shift + 1-9", "Move the window to desktop 1-9")), "{rows:?}");
        assert!(rows.contains(&("Win + 1", "Pinned app 1")) && rows.contains(&("Win + 2", "Pinned app 2")), "{rows:?}");
        assert!(rows.contains(&("Win + Alt + 3", "Something 4")), "{rows:?}");
        assert_eq!(l.len(), 6, "{rows:?}");
        assert_eq!(l.iter().find(|s| s.keys == "Win + Ctrl + 1-9").map(|s| s.group), Some("Desktops"));
        let at = |k: &str| l.iter().position(|s| s.keys == k).unwrap();
        assert!(at("Win + Ctrl + 1-9") < at("Win + Ctrl + Shift + 1-9"), "each run where its first one stood");
    }
}
