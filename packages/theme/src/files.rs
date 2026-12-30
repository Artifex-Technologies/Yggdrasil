//! The files of this user that ygg-theme writes, as the Python script wrote them: appearance.conf (the desktop's own record),
//! GTK 3 and 4's settings.ini and gtk.css, xsettingsd's file, the pointer's environment.d file, and only where a program
//! built on KDE's libraries is installed, kdeglobals, kcminputrc and the colour scheme file.

use std::fs;
use std::path::Path;

use crate::buttons;
use crate::colors::{gtk_colors, ints, rgb, scheme};
use yggdrasil_conf::appearance::{self, Appearance};

pub const DEFAULT_CURSOR: &str = "Yggdrasil";
/// The pointer's size unless another is chosen (Settings > Accessibility, `cursor_size` in appearance.conf).
pub const CURSOR_SIZE: i32 = 24;
/// The sizes that may be chosen.
pub const CURSOR_SIZES: [i32; 5] = [24, 32, 48, 64, 96];

/// The pointer's size: appearance.conf's `cursor_size` when it is one of CURSOR_SIZES, else 24.
pub fn cursor_size() -> i32 {
    let vals = read_appearance().unwrap_or_default();
    get(&vals, "cursor_size").parse().ok().filter(|n| CURSOR_SIZES.contains(n)).unwrap_or(CURSOR_SIZE)
}

/// Where the script stopped with a traceback.
#[derive(Debug)]
pub struct Crash(pub String);

pub type R<T> = Result<T, Crash>;

fn env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// os.path.join(a, b) (b not absolute)
pub fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        b.to_string()
    } else if a.is_empty() || a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

fn dirname(p: &str) -> String {
    match p.rfind('/') {
        None => String::new(),
        Some(i) => {
            let head = &p[..i + 1];
            let t = head.trim_end_matches('/');
            if t.is_empty() {
                head.to_string()
            } else {
                t.to_string()
            }
        }
    }
}

pub fn home() -> String {
    if let Some(h) = env("HOME") {
        return h;
    }
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_dir.is_null() {
            return std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned();
        }
    }
    "~".into()
}

pub fn config() -> String {
    env("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).unwrap_or_else(|| join(&home(), ".config"))
}

pub fn data() -> String {
    env("XDG_DATA_HOME").filter(|v| !v.is_empty()).unwrap_or_else(|| join(&join(&home(), ".local"), "share"))
}

/// open(path, encoding="utf-8").read() in universal-newline mode: None on an OSError, a Crash when it is not UTF-8.
fn read_text(path: &str) -> R<Option<String>> {
    match fs::read(path) {
        Ok(b) => String::from_utf8(b)
            .map(|t| Some(t.replace("\r\n", "\n").replace('\r', "\n")))
            .map_err(|e| Crash(format!("UnicodeDecodeError: {path}: {e}"))),
        Err(_) => Ok(None),
    }
}

fn write_text(path: &str, text: &str) -> R<()> {
    fs::write(path, text).map_err(|e| Crash(format!("{path}: {e}")))
}

fn makedirs(d: &str) -> R<()> {
    fs::create_dir_all(if d.is_empty() { "." } else { d }).map_err(|e| Crash(format!("{d}: {e}")))
}

/// {group: {key: value}} in order.
pub type Updates = Vec<(String, Vec<(String, String)>)>;

/// Sets many key=value pairs in many [group]s of an INI file in one go, keeping everything else (and the order) as it is.
pub fn ini_update(path: &str, updates: &Updates) -> R<()> {
    let lines: Vec<String> = match read_text(path)? {
        Some(t) => t.split('\n').map(str::to_string).collect(),
        None => vec![],
    };
    // split into (group, [lines]); the part before the first group has group None
    let mut blocks: Vec<(Option<String>, Vec<String>)> = vec![];
    let mut cur: (Option<String>, Vec<String>) = (None, vec![]);
    for line in lines {
        let s = pycompat::strip(&line);
        if s.starts_with('[') && s.ends_with(']') {
            blocks.push(cur);
            let inner: String = {
                let cs: Vec<char> = s.chars().collect();
                if cs.len() >= 2 {
                    cs[1..cs.len() - 1].iter().collect()
                } else {
                    String::new()
                }
            };
            cur = (Some(inner), vec![line.clone()]);
        } else {
            cur.1.push(line);
        }
    }
    blocks.push(cur);
    let mut done: Vec<String> = vec![];
    for blk in blocks.iter_mut() {
        let Some(g) = blk.0.clone() else { continue };
        let Some((_, kv)) = updates.iter().find(|(n, _)| *n == g) else { continue };
        let mut pending: Vec<(String, String)> = kv.clone();
        let mut out: Vec<String> = vec![];
        for line in &blk.1 {
            let k = if line.contains('=') && !pycompat::strip(line).starts_with('#') {
                Some(pycompat::strip(line.split('=').next().unwrap()).to_string())
            } else {
                None
            };
            match k.and_then(|k| pending.iter().position(|(n, _)| *n == k)) {
                Some(i) => {
                    let (k, v) = pending.remove(i);
                    out.push(format!("{k}={v}"));
                }
                None => out.push(line.clone()),
            }
        }
        // new keys go after the last non-empty line of the group
        while out.last().map(|l| pycompat::strip(l).is_empty()).unwrap_or(false) {
            out.pop();
        }
        out.extend(pending.iter().map(|(k, v)| format!("{k}={v}")));
        out.push(String::new());
        blk.1 = out;
        if !done.contains(&g) {
            done.push(g);
        }
    }
    for (g, kv) in updates {
        if !done.contains(g) {
            let last = blocks.last_mut().unwrap();
            if last.1.last().map(|l| !pycompat::strip(l).is_empty()).unwrap_or(false) {
                last.1.push(String::new());
            }
            let mut lines = vec![format!("[{g}]")];
            lines.extend(kv.iter().map(|(k, v)| format!("{k}={v}")));
            lines.push(String::new());
            blocks.push((Some(g.clone()), lines));
        }
    }
    let text = blocks.iter().map(|b| b.1.join("\n")).collect::<Vec<_>>().join("\n");
    let text = text.trim_end_matches('\n').to_string() + "\n";
    makedirs(&dirname(path))?;
    write_text(path, &text)
}

pub fn ini_set(path: &str, group: &str, key: &str, value: &str) -> R<()> {
    ini_update(path, &vec![(group.to_string(), vec![(key.to_string(), value.to_string())])])
}

/// One value of an INI file's [group] (the last one when a key is there twice, as GTK reads it), without quotes around it.
pub fn ini_get(path: &str, group: &str, key: &str) -> R<Option<String>> {
    let Some(text) = read_text(path)? else { return Ok(None) };
    let mut inside = false;
    let mut found = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            inside = line == format!("[{group}]");
        } else if let Some((k, v)) = line.split_once('=').filter(|_| inside && !line.starts_with('#')) {
            if k.trim() == key {
                found = Some(v.trim().trim_matches('"').to_string());
            }
        }
    }
    Ok(found)
}

/// The size GTK and GNOME's settings give a font when they had none (GNOME's own default size).
pub const FONT_SIZE: &str = "11";

/// The size a font's name ends in, as GTK and GNOME write it ("Noto Sans 10", KDE's "Noto Sans,  10", "Sans 12px").
pub fn font_size(desc: &str) -> Option<&str> {
    let last = desc.split(|c: char| c.is_whitespace() || c == ',').rfind(|w| !w.is_empty())?;
    let number = last.strip_suffix("px").unwrap_or(last);
    let plain = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit() || c == '.');
    (plain && number.parse::<f64>().is_ok_and(|n| n > 0.0)).then_some(last)
}

/// `family` as a font's name for GTK and GNOME's settings, in the size `old` had (11 when it had none): the Fonts page
/// chooses only the family; the size is display scaling's and Accessibility's.
pub fn font_name(family: &str, old: Option<&str>) -> String {
    format!("{family} {}", old.and_then(font_size).unwrap_or(FONT_SIZE))
}

/// A string as `gsettings get` prints it ('Noto Sans 10'), without the quotes.
pub fn unquote_gvariant(printed: &str) -> String {
    let t = printed.trim();
    for q in ['\'', '"'] {
        if let Some(inner) = t.strip_prefix(q).and_then(|t| t.strip_suffix(q)) {
            return inner.replace(&format!("\\{q}"), &q.to_string()).replace("\\\\", "\\");
        }
    }
    t.to_string()
}

/// GNOME's settings that name a font, and whether each takes the code font (else the text font).
pub const GNOME_FONTS: [(&str, bool); 3] = [("font-name", false), ("document-font-name", false), ("monospace-font-name", true)];

/// A font name's family: without the size it ends in (and KDE's comma before that).
pub fn font_family(desc: &str) -> &str {
    let seps = |c: char| c.is_whitespace() || c == ',';
    let d = desc.trim().trim_end_matches(seps);
    font_size(d).map_or(d, |size| &d[..d.len() - size.len()]).trim_end_matches(seps)
}

/// A place where GTK or GNOME's settings keep a font name.
enum Place {
    /// `gtk-font-name` in this GTK's settings.ini.
    Gtk(&'static str),
    /// This key of org.gnome.desktop.interface (with `gsettings`).
    Gnome(&'static str),
}

fn gtk_ini(ver: &str) -> String {
    join(&join(&config(), ver), "settings.ini")
}

/// Each place's font name now (None: it names none), and whether it takes the code font. GNOME's only where `gsettings` is.
fn font_places() -> R<Vec<(Place, bool, Option<String>)>> {
    let mut out = vec![];
    for ver in ["gtk-3.0", "gtk-4.0"] {
        out.push((Place::Gtk(ver), false, ini_get(&gtk_ini(ver), "Settings", "gtk-font-name")?));
    }
    if which("gsettings") {
        for (key, takes_mono) in GNOME_FONTS {
            let old = output(&["gsettings", "get", "org.gnome.desktop.interface", key]).map(|o| unquote_gvariant(&o));
            out.push((Place::Gnome(key), takes_mono, old));
        }
    }
    Ok(out)
}

/// The system font (fontconfig's choice, Settings > Appearance > Fonts) where GTK and GNOME's settings keep a font name of
/// their own, so they do not stay on another font: `gtk-font-name` in GTK 3 and 4's settings.ini (X11 programs get it from the
/// compositor's XSETTINGS, which follows settings.ini, and from xsettingsd's file when there is one), and `font-name`,
/// `document-font-name` and `monospace-font-name` in GNOME's settings store (org.gnome.desktop.interface), which GTK 4,
/// libadwaita and Electron programs read, and which the desktop portal's GTK backend gives to sandboxed programs. Each keeps
/// the size it had.
pub fn apply_fonts(sans: &str, mono: &str) -> R<()> {
    let mut x11 = None;
    for (place, takes_mono, old) in font_places()? {
        let name = font_name(if takes_mono { mono } else { sans }, old.as_deref());
        match place {
            Place::Gtk(ver) => {
                ini_set(&gtk_ini(ver), "Settings", "gtk-font-name", &name)?;
                x11.get_or_insert(name);
            }
            Place::Gnome(key) => run(&["gsettings", "set", "org.gnome.desktop.interface", key, &name]),
        }
    }
    xsettings(&[("Gtk/FontName", &x11.unwrap_or_default())])
}

/// The families GTK and GNOME's settings name that are not the system font, each once, in the order of the places (none:
/// they follow it, or name no font, which leaves it to fontconfig).
pub fn fonts_kept(sans: &str, mono: &str) -> R<Vec<String>> {
    let mut kept: Vec<String> = vec![];
    for (_, takes_mono, old) in font_places()? {
        let Some(old) = old else { continue };
        let (family, system) = (font_family(&old), if takes_mono { mono } else { sans });
        if !family.is_empty() && family != system && !kept.iter().any(|k| k == family) {
            kept.push(family.to_string());
        }
    }
    Ok(kept)
}

/// The side of the window buttons (Settings > Appearance > Layout) for the programs that ask GTK or GNOME for it:
/// `gtk-decoration-layout` in GTK 3 and 4's settings.ini (X11 programs get it from the compositor's XSETTINGS, which follows
/// settings.ini, and from xsettingsd's file when there is one), and `button-layout` in GNOME's settings. Written only where it
/// says something else, and never over an arrangement of the person's own (`buttons::arranged`).
pub fn apply_side(side: yggdrasil_conf::ButtonSide) -> R<()> {
    const KEY: &str = "gtk-decoration-layout";
    const GNOME: (&str, &str) = ("org.gnome.desktop.wm.preferences", "button-layout");
    for ver in buttons::VERSIONS {
        let now = ini_get(&gtk_ini(ver), "Settings", KEY)?;
        let new = buttons::arranged(now.as_deref().unwrap_or(":minimize,maximize,close"), side);
        if let Some(new) = new.filter(|n| now.as_deref() != Some(n)) {
            makedirs(&join(&config(), ver))?;
            ini_set(&gtk_ini(ver), "Settings", KEY, &new)?;
            if ver == "gtk-3.0" {
                xsettings(&[("Gtk/DecorationLayout", &new)])?;
            }
        }
    }
    if which("gsettings") {
        if let Some(now) = output(&["gsettings", "get", GNOME.0, GNOME.1]).map(|o| unquote_gvariant(&o)) {
            if let Some(new) = buttons::arranged(&now, side).filter(|n| *n != now) {
                run(&["gsettings", "set", GNOME.0, GNOME.1, &new]);
            }
        }
    }
    Ok(())
}

/// shutil.which(cmd): an executable file of that name in a folder of PATH.
pub fn which(cmd: &str) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let path = env("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
    path.split(':').any(|d| {
        let p = join(if d.is_empty() { "." } else { d }, cmd);
        let Ok(c) = std::ffi::CString::new(std::ffi::OsStr::new(&p).as_bytes()) else { return false };
        Path::new(&p).is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
    })
}

/// What a program prints, at most 20 seconds; None when it did not start, failed or took longer.
pub fn output(cmd: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    match pycompat::process::wait_timeout(&mut child, std::time::Duration::from_secs(20)) {
        Ok(Some(status)) if status.success() => {
            let mut text = String::new();
            child.stdout.take()?.read_to_string(&mut text).ok()?;
            Some(text)
        }
        Ok(Some(_)) => None,
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Runs a program quietly, at most 20 seconds; whatever happens is fine.
pub fn run(cmd: &[&str]) {
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    else {
        return;
    };
    if !matches!(pycompat::process::wait_timeout(&mut child, std::time::Duration::from_secs(20)), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn appearance_path() -> String {
    join(&join(&config(), "yggdrasil"), "appearance.conf")
}

/// appearance.conf as key = value (empty when there is none), in the script's two steps: a dict of the lines' keys as
/// written (a later line takes an earlier one's value, in its place), then the keys stripped (a later entry wins).
pub fn read_appearance() -> R<Vec<(String, String)>> {
    Ok(read_text(&appearance_path())?.map(|text| values(&text)).unwrap_or_default())
}

fn values(text: &str) -> Vec<(String, String)> {
    let mut raw: Vec<(String, String)> = vec![];
    for x in text.split_inclusive('\n') {
        let l = pycompat::strip(x.split('#').next().unwrap_or(""));
        if let Some((k, v)) = l.split_once('=') {
            set_kv(&mut raw, k, v);
        }
    }
    let mut out: Vec<(String, String)> = vec![];
    for (k, v) in raw {
        set_kv(&mut out, pycompat::strip(&k), pycompat::strip(&v));
    }
    out
}

fn get<'a>(vals: &'a [(String, String)], k: &str) -> &'a str {
    vals.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or("")
}

/// The desktop's own record of the choice (read by the panel, the apps and the portal): the style, the scheme and the accent, the
/// pointer's theme and size (None keeps the one written; the default ones are not written down). Every other line stays. `edit` makes
/// the new look from the one that is there: what another program chose a moment ago is never taken back (conffile.rs). Gives the look
/// before and the one now.
pub fn write_appearance(cursor: Option<&str>, size: Option<i32>, edit: impl Fn(&mut Appearance)) -> R<(Appearance, Appearance)> {
    let p = appearance_path();
    makedirs(&dirname(&p))?;
    read_text(&p)?; // (what is not text stops it here)
    let looks = std::cell::Cell::new((Appearance::default(), Appearance::default()));
    let change = |there: &[u8]| {
        let old = String::from_utf8_lossy(there).replace("\r\n", "\n").replace('\r', "\n");
        let was = appearance::parse(&old);
        let mut look = was;
        edit(&mut look);
        looks.set((was, look));
        if was == look && (cursor, size) == (None, None) && !there.is_empty() {
            return there.to_vec(); // (a person's own way of writing the file too)
        }
        written(&look, &old, cursor, size).into_bytes()
    };
    yggdrasil_conf::conffile::change(Path::new(&p), change).map_err(|e| Crash(format!("{p}: {e}")))?;
    Ok(looks.get())
}

/// The file's new text.
fn written(look: &Appearance, old: &str, cursor: Option<&str>, size: Option<i32>) -> String {
    let there = values(old);
    let size = size.or_else(|| get(&there, "cursor_size").parse().ok()).filter(|n| CURSOR_SIZES.contains(n) && *n != CURSOR_SIZE);
    let cursor = cursor.filter(|c| !c.is_empty()).unwrap_or(get(&there, "cursor"));
    let pointers = |line: &&str| {
        let key = line.split('#').next().and_then(|l| l.split_once('=')).map(|(k, _)| pycompat::strip(k));
        !matches!(key, Some("cursor" | "cursor_size"))
    };
    let kept: Vec<&str> = old.lines().filter(pointers).collect();
    let mut text = appearance::render(look, &kept.join("\n"));
    if !cursor.is_empty() && cursor != DEFAULT_CURSOR {
        text += &format!("cursor = {cursor}\n");
    }
    if let Some(n) = size {
        text += &format!("cursor_size = {n}\n");
    }
    text
}

fn cursor_dirs() -> Vec<String> {
    vec![join(&data(), "icons"), join(&home(), ".icons"), "/usr/share/icons".into()]
}

/// An installed theme of that name with a cursors folder (a plain name: no paths).
pub fn is_cursor_theme(name: &str) -> bool {
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return false;
    }
    cursor_dirs().iter().any(|d| Path::new(&join(&join(d, name), "cursors")).is_dir())
}

/// The pointer theme chosen, when it is still installed; Yggdrasil's own otherwise.
pub fn cursor_theme() -> R<String> {
    let name = get(&read_appearance()?, "cursor").to_string();
    Ok(if is_cursor_theme(&name) { name } else { DEFAULT_CURSOR.into() })
}

/// The icon pack in use (`icons` in appearance.conf); Liki when none was chosen.
pub fn icon_theme() -> R<String> {
    let name = get(&read_appearance()?, "icons").to_string();
    Ok(if !name.is_empty() && !name.contains('/') && !name.starts_with('.') { name } else { "Liki".into() })
}

/// Whether a program built on KDE's libraries is installed (KDE's settings library, or KDE's Flatpak runtime).
/// YGG_THEME_KDE=1 or 0 decides instead (tests).
pub fn kde_programs() -> bool {
    match env("YGG_THEME_KDE").as_deref() {
        Some("1") => return true,
        Some("0") => return false,
        _ => {}
    }
    let mut paths: Vec<String> = vec![];
    for d in ["/usr/lib", "/usr/lib64"] {
        for n in ["libKF6ConfigCore.so.6", "libKF5ConfigCore.so.5"] {
            paths.push(join(d, n));
        }
    }
    paths.push("/var/lib/flatpak/runtime/org.kde.Platform".into());
    paths.push(join(&join(&join(&data(), "flatpak"), "runtime"), "org.kde.Platform"));
    paths.iter().any(|p| Path::new(p).exists())
}

/// Points every place programs read the pointer from at NAME; with live, the running compositor switches now.
pub fn apply_cursor(name: &str, live: bool) -> R<()> {
    if kde_programs() {
        ini_set(&join(&config(), "kcminputrc"), "Mouse", "cursorTheme", name)?;
    }
    for ver in ["gtk-3.0", "gtk-4.0"] {
        let d = join(&config(), ver);
        makedirs(&d)?;
        ini_set(&join(&d, "settings.ini"), "Settings", "gtk-cursor-theme-name", name)?;
    }
    let size = cursor_size();
    for ver in ["gtk-3.0", "gtk-4.0"] {
        ini_set(&join(&join(&config(), ver), "settings.ini"), "Settings", "gtk-cursor-theme-size", &size.to_string())?;
    }
    xsettings(&[("Gtk/CursorThemeName", name), ("Gtk/CursorThemeSize", &size.to_string())])?;
    // programs started from now on (Wayland programs and the compositor at the next login read these)
    let envd = join(&config(), "environment.d");
    makedirs(&envd)?;
    write_text(&join(&envd, "50-yggdrasil-cursor.conf"), &format!("XCURSOR_THEME={name}\nXCURSOR_SIZE={size}\n"))?;
    if which("gsettings") {
        run(&["gsettings", "set", "org.gnome.desktop.interface", "cursor-theme", name]);
        run(&["gsettings", "set", "org.gnome.desktop.interface", "cursor-size", &size.to_string()]);
    }
    if live {
        run(&["systemctl", "--user", "set-environment", &format!("XCURSOR_THEME={name}"), &format!("XCURSOR_SIZE={size}")]);
        // the running compositor, at once (through yggdrasil-wm)
        if let Some(d) = yggdrasil_wm::Desk::detect() {
            d.set_cursor(name, size as u32);
        }
    }
    Ok(())
}

/// Sets keys in xsettingsd's file (X11 and XWayland programs read their theme from it) and tells it to reload.
pub fn xsettings(want: &[(&str, &str)]) -> R<()> {
    let xs = join(&join(&config(), "xsettingsd"), "xsettingsd.conf");
    if !Path::new(&xs).is_file() {
        return Ok(());
    }
    let mut want: Vec<(String, String)> = want.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let text = read_text(&xs)?.ok_or_else(|| Crash(format!("{xs}: cannot read")))?;
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    for line in lines.iter_mut() {
        let key = line.split(' ').next().unwrap_or("").to_string();
        if let Some(i) = want.iter().position(|(k, _)| *k == key) {
            let (k, v) = want.remove(i);
            *line = format!("{k} \"{v}\"");
        }
    }
    let mut kept: Vec<String> = lines.into_iter().filter(|l| !pycompat::strip(l).is_empty()).collect();
    kept.extend(want.iter().map(|(k, v)| format!("{k} \"{v}\"")));
    write_text(&xs, &(kept.join("\n") + "\n"))?;
    run(&["pkill", "-HUP", "-x", "xsettingsd"]);
    Ok(())
}

/// A colour scheme file as [(group, [(key, value)])].
pub fn scheme_sections(text: &str) -> Updates {
    let mut out: Updates = vec![];
    let mut cur: Option<usize> = None;
    for line in pycompat::splitlines(text) {
        let line = pycompat::strip(line);
        if line.starts_with('[') && line.ends_with(']') {
            let name: String = {
                let cs: Vec<char> = line.chars().collect();
                if cs.len() >= 2 {
                    cs[1..cs.len() - 1].iter().collect()
                } else {
                    String::new()
                }
            };
            cur = Some(match out.iter().position(|(n, _)| *n == name) {
                Some(i) => i,
                None => {
                    out.push((name, vec![]));
                    out.len() - 1
                }
            });
        } else if line.contains('=') && cur.is_some() && !line.starts_with('#') {
            let (k, v) = line.split_once('=').unwrap();
            set_kv(&mut out[cur.unwrap()].1, k, v);
        }
    }
    out
}

fn set_kv(kv: &mut Vec<(String, String)>, k: &str, v: &str) {
    match kv.iter_mut().find(|(n, _)| n == k) {
        Some(e) => e.1 = v.to_string(),
        None => kv.push((k.to_string(), v.to_string())),
    }
}

fn group<'a>(u: &'a mut Updates, name: &str) -> &'a mut Vec<(String, String)> {
    let i = match u.iter().position(|(n, _)| n == name) {
        Some(i) => i,
        None => {
            u.push((name.to_string(), vec![]));
            u.len() - 1
        }
    };
    &mut u[i].1
}

/// For programs built on KDE's libraries only: the colour scheme in the user's folder, and the same colours, accent and icon
/// pack in kdeglobals.
pub fn write_kde_scheme(look: &Appearance, icons: &str) -> R<()> {
    let name = if look.dark { "YggdrasilDark" } else { "YggdrasilLight" };
    let accent = ints(look.accent());
    let text = scheme(look.scheme(), look.dark, accent);
    let sdir = join(&data(), "color-schemes");
    makedirs(&sdir)?;
    write_text(&join(&sdir, &format!("{name}.colors")), &text)?;
    let mut updates = scheme_sections(&text);
    let g = group(&mut updates, "General");
    set_kv(g, "AccentColor", &rgb(accent));
    set_kv(g, "ColorScheme", name);
    set_kv(group(&mut updates, "KDE"), "widgetStyle", "Fusion");
    *group(&mut updates, "Icons") = vec![("Theme".into(), icons.into())];
    ini_update(&join(&config(), "kdeglobals"), &updates)
}

/// re.sub(r"^@import\s+['\"]colors\.css['\"];\s*$", "", old, flags=re.M)
fn drop_colors_import(old: &str) -> String {
    let s = pycompat::PY_SPACE_CLASS;
    regex::Regex::new(&format!(r#"(?m)^@import{s}+['"]colors\.css['"];{s}*$"#)).unwrap().replace_all(old, "").into_owned()
}

/// One ygg-theme at a time writes the files of GTK and the others, or two of them (the panel's, at sunset, and a click) would write one
/// file together. One that hangs is not waited for longer than this.
pub fn turn() -> Option<fs::File> {
    yggdrasil_conf::conffile::lock(Path::new(&config()), std::time::Duration::from_secs(10))
}

/// Gives a look to the programs Yggdrasil does not write.
pub fn apply(look: &Appearance) -> R<()> {
    let (dark, accent) = (look.dark, ints(look.accent()));
    let icons = icon_theme()?;
    if kde_programs() {
        write_kde_scheme(look, &icons)?;
    }
    // GTK 3 and 4: the theme name, the dark flag, the pointer and the icons; the colours in each user stylesheet. Dark mode is
    // a theme of its own (Yggdrasil-dark), not only the dark flag: Chromium-based browsers load a theme by its name
    let theme = if dark { "Yggdrasil-dark" } else { "Yggdrasil" };
    for ver in buttons::VERSIONS {
        let d = join(&config(), ver);
        makedirs(&d)?;
        let ini = join(&d, "settings.ini");
        ini_set(&ini, "Settings", "gtk-application-prefer-dark-theme", if dark { "true" } else { "false" })?;
        ini_set(&ini, "Settings", "gtk-icon-theme-name", &icons)?;
        ini_set(&ini, "Settings", "gtk-theme-name", theme)?;
        // libadwaita and GTK 4 read only the user's stylesheet: the colours there, apart from anything the user adds below
        let css_path = join(&d, "gtk.css");
        let old = buttons::without_part(&read_text(&css_path)?.unwrap_or_default());
        let marker = buttons::YOURS;
        let mut mine = old.split_once(marker).map(|(_, m)| m.to_string()).unwrap_or_default();
        if !old.is_empty() && !old.contains(marker) {
            // a stylesheet from before (it imports colours.css): keep it below the marker, minus that import
            mine = "\n".to_string() + &drop_colors_import(&old);
        }
        let tail = if mine.is_empty() { "\n".to_string() } else { mine };
        // the window buttons in the desktop's layout, except where a link leads out of the settings folder (buttons.rs)
        let real = buttons::inside(Path::new(&config()), Path::new(&css_path));
        let part = if real.is_some() { buttons::chosen(ver) } else { String::new() };
        let css = format!("{}{part}{marker}{tail}", gtk_colors(look.scheme(), dark, accent));
        match real {
            Some(p) => buttons::replace(&p, css.as_bytes()).map_err(|e| Crash(format!("{css_path}: {e}")))?,
            None => write_text(&css_path, &css)?,
        }
    }
    // X11 (and XWayland) programs read their theme from xsettingsd; say the same there
    xsettings(&[("Net/ThemeName", theme), ("Net/IconThemeName", &icons)])?;
    // the pointer (Yggdrasil's own unless another was chosen)
    apply_cursor(&cursor_theme()?, false)?;
    // tell what is running
    if which("gsettings") {
        run(&["gsettings", "set", "org.gnome.desktop.interface", "color-scheme", if dark { "prefer-dark" } else { "default" }]);
        run(&["gsettings", "set", "org.gnome.desktop.interface", "gtk-theme", theme]);
        run(&["gsettings", "set", "org.gnome.desktop.interface", "icon-theme", &icons]);
    }
    Ok(())
}

/// The style, the scheme and the accent from the desktop's own file (the defaults when there is none).
pub fn current() -> R<Appearance> {
    Ok(appearance::parse(&read_text(&appearance_path())?.unwrap_or_default()))
}
