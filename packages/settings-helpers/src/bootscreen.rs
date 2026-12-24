//! bootscreen: what shows while the computer starts and shuts down (Settings > Appearance > Boot screen), through Plymouth.
//! The Python script's behaviour (doc/bootscreen.txt is its help): `get` prints the JSON Settings reads, `set` (as root)
//! switches Plymouth on the first time (a mkinitcpio drop-in, NVIDIA's modules early, "splash" in GRUB's kernel options with
//! the old file kept) and picks the theme, then rebuilds the start-up image.
//!
//! New here: on a system that starts through systemd-boot (`loader::systemd_boot`), "splash" goes in a drop-in of
//! Yggdrasil's own, /etc/cmdline.d/yggdrasil-bootscreen.conf, which the rebuild (`mkinitcpio -P`) puts in every unified
//! kernel image's command line; for the animation and the picture "plymouth.ignore-serial-consoles" goes with it (see
//! `CMDLINE_TEXT_GRAPHICAL`). GRUB's files are not opened there and grub-mkconfig is not run, even when the grub package
//! left an /etc/default/grub behind. On GRUB everything is as the script did it.
//!
//! New as well: the picture's theme shows Plymouth's password prompt, questions and messages over the picture
//! (`PICTURE_SCRIPT`); the script's theme showed the picture only, also while an encrypted disk waited for its password.
//!
//! "Your own picture" is decoded here (PNG, JPEG and WebP only, as the script let Pillow decode; never anything handed to
//! another program) instead of by Pillow, so its pixels can differ a little from what Pillow made (the scaling filter and
//! the PNG encoder are not Pillow's); its size is worked out by Pillow's thumbnail() rule.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use pycompat::json::{self, Map, Value};
use yggdrasil_conf::bootscreen::{DROPIN_TEXT, NVIDIA_DROPIN_TEXT, NVIDIA_DROPIN_TEXT_BEFORE};

use crate::loader;
use crate::py::{self, Crash, R};

pub const DOC: &str = include_str!("doc/bootscreen.txt");
pub const PICTURE_THEME: &str = "yggdrasil-picture";
pub const MESSAGES_THEME: &str = "details";
/// The folder of the kernel options' drop-ins on systemd-boot, which mkinitcpio adds to /etc/kernel/cmdline when it builds
/// the unified kernel images (docs/CONTRACTS.md, "systemd-boot installs").
const CMDLINE_D: &str = "/etc/cmdline.d";
/// Yggdrasil's own drop-in there.
pub const CMDLINE_DROPIN: &str = "/etc/cmdline.d/yggdrasil-bootscreen.conf";
/// What Yggdrasil's drop-in holds for the messages: a comment line and "splash". Plymouth's text view, on the screen and on
/// every serial console the kernel writes to.
pub const CMDLINE_TEXT_MESSAGES: &str = "# Yggdrasil (Settings > Appearance > Boot screen): Plymouth shows the boot screen\nsplash\n";
/// What it holds for the animation and the picture: "plymouth.ignore-serial-consoles" as well. When the firmware has a serial
/// console (a BMC's or Intel AMT's console redirection, a virtual machine's serial port) and the command line has no
/// `console=`, systemd-stub adds `console=uart,... console=tty0`, and plymouthd forces its text view as soon as one of the
/// kernel's consoles is a serial one; with this word it manages only the screen, so the chosen animation or picture shows
/// there (and Plymouth's prompts, an encrypted disk's password among them, show on the screen only).
pub const CMDLINE_TEXT_GRAPHICAL: &str = "# Yggdrasil (Settings > Appearance > Boot screen): Plymouth shows the boot screen\n\
     # plymouth.ignore-serial-consoles: the animation or picture, not the text view, also when the firmware has a serial console\n\
     splash plymouth.ignore-serial-consoles\n";

/// The picture theme's script: the picture in the middle of a black screen, then what Plymouth asks and tells while it shows.
/// Plymouth's script plugin draws a password prompt, a question or a message only through the functions a theme hands it
/// (Plymouth.SetDisplayPasswordFunction and the others: src/plugins/splash/script/plugin.c, display_password and the
/// functions after it); a theme that hands it none shows the picture and no prompt, also while an encrypted disk waits for
/// its password. Tests: `bootscreen/script_tests.rs` reads it as Plymouth's scanner does.
pub const PICTURE_SCRIPT: &str = r#"# Yggdrasil: your own picture in the middle of the screen while the computer starts (Settings > Appearance > Boot screen).
Window.SetBackgroundTopColor(0, 0, 0);
Window.SetBackgroundBottomColor(0, 0, 0);
pic = Image("picture.png");
W = Window.GetWidth();
H = Window.GetHeight();
scale = 1;
if (pic.GetWidth() > W * 0.9) scale = W * 0.9 / pic.GetWidth();
if (pic.GetHeight() * scale > H * 0.9) scale = H * 0.9 / pic.GetHeight();
pic = pic.Scale(Math.Int(pic.GetWidth() * scale), Math.Int(pic.GetHeight() * scale));
s = Sprite(pic);
s.SetX(Math.Int((W - pic.GetWidth()) / 2));
s.SetY(Math.Int((H - pic.GetHeight()) / 2));

# ---- a password (an encrypted disk) or a question under the picture, and Plymouth's messages at the bottom of the screen:
# Plymouth's script plugin draws none of them itself, only through the functions handed to it below.
# A name first set inside a function belongs to that call: Plymouth's script engine looks a name up in the call's own names,
# then in `this`, then in the globals, and makes a new name of the call's own when none has it. The call's names go when it
# returns, and a sprite nothing holds any more leaves the screen. So what must stay on the screen after a callback returns
# is kept under `global.`, in names of its own (`s` above is the picture), and no function sets a name of the top level.
# The prompt goes under the picture, but never so low that the answer and a message have no room under it.
ask_y = Math.Int((H + pic.GetHeight()) / 2) + 20;
if (ask_y > H - 100) ask_y = H - 100;

# a line of white text with a black edge (four black copies of it, a pixel off each corner): it reads on the black around
# the picture, and on the picture where a large one leaves no room under it
fun text_line (text, y) {
  white = Image.Text(text, 1, 1, 1);
  black = Image.Text(text, 0, 0, 0);
  x = Math.Int((W - white.GetWidth()) / 2);
  for (i = 0; i < 4; i++) {
    line.edge[i] = Sprite(black);
    line.edge[i].SetPosition(x + (i % 2) * 2 - 1, y + Math.Int(i / 2) * 2 - 1, 20);
  }
  line.text = Sprite(white);
  line.text.SetPosition(x, y, 21);
  return line;
}

# the prompt, and the answer so far with a cursor after it; each call replaces the last one's lines
fun ask_question (prompt, entry) {
  if (prompt)
    global.question = text_line(prompt, ask_y);
  else
    global.question = NULL;
  global.answer = text_line(entry + "_", ask_y + 30);
}
Plymouth.SetDisplayQuestionFunction(ask_question);

# a password shows one bullet per typed key, never the keys
fun ask_password (prompt, bullets) {
  stars = "";
  for (i = 0; i < bullets; i++)
    stars += "*";
  ask_question(prompt, stars);
}
Plymouth.SetDisplayPasswordFunction(ask_password);

fun normal () {
  global.question = NULL;
  global.answer = NULL;
}
Plymouth.SetDisplayNormalFunction(normal);

# one message at a time: a new one replaces the last, and it goes when Plymouth hides it
fun message (text) {
  global.message_text = text;
  global.message_line = text_line(text, H - 40);
}
Plymouth.SetDisplayMessageFunction(message);

fun hide_message (text) {
  if (global.message_text == text) {
    global.message_text = NULL;
    global.message_line = NULL;
  }
}
Plymouth.SetHideMessageFunction(hide_message);
"#;

/// The paths, each from its environment variable as the script took them, and `root`.
pub struct Paths {
    pub themes: String,
    pub integrations: String,
    pub dropin: String,
    pub nvidia_dropin: String,
    pub grub_default: String,
    /// A folder standing in for / for the boot loader's files (/etc/kernel/cmdline, /etc/cmdline.d) and /sys/module, put in
    /// front of each path as it is: "" on the system, a test's folder in the tests
    pub root: String,
}

impl Paths {
    pub fn get() -> Paths {
        Paths {
            themes: py::env_or("BOOTSCREEN_THEMES", "/usr/share/plymouth/themes"),
            integrations: py::env_or("BOOTSCREEN_INTEGRATIONS", "/usr/share/yggdrasil/integrations"),
            dropin: py::env_or("BOOTSCREEN_DROPIN", "/etc/mkinitcpio.conf.d/yggdrasil-plymouth.conf"),
            nvidia_dropin: py::env_or("BOOTSCREEN_NVIDIA_DROPIN", "/etc/mkinitcpio.conf.d/yggdrasil-plymouth-nvidia.conf"),
            grub_default: py::env_or("BOOTSCREEN_GRUB", "/etc/default/grub"),
            root: String::new(),
        }
    }
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

fn isdir(p: &str) -> bool {
    Path::new(p).is_dir()
}

/// The operating system's own animation: boot_theme in its branding file, else Plymouth's plain spinner.
pub fn os_theme(p: &Paths) -> R<String> {
    // not `?` on the io::Error: From<io::Error> for Crash would add "[Errno 0]" to the script's own text
    let found = yggdrasil_conf::bootscreen::os_theme(Path::new(&p.integrations), Path::new(&p.themes)).map_err(|e| Crash(e.to_string()))?;
    Ok(found.unwrap_or_else(|| "spinner".into()))
}

/// GRUB_CMDLINE_LINUX_DEFAULT=... with "splash" added (the same line when it is there already).
pub fn with_splash(line: &str) -> String {
    let (key, value) = match line.split_once('=') {
        Some((k, v)) => (k, v),
        None => (line, ""),
    };
    let first = value.chars().next();
    let quote = match first {
        Some(c @ ('\'' | '"')) => c.to_string(),
        _ => String::new(),
    };
    let inner = if !quote.is_empty() && value.ends_with(quote.as_str()) {
        // value[1:-1]
        let mut cs: Vec<char> = value.chars().collect();
        cs.remove(0);
        cs.pop();
        cs.into_iter().collect::<String>()
    } else {
        value.to_string()
    };
    let mut words: Vec<&str> = pycompat::split(&inner);
    if words.contains(&"splash") {
        return line.to_string();
    }
    words.push("splash");
    format!("{key}={quote}{}{quote}", words.join(" "))
}

/// GRUB's settings with "splash" in GRUB_CMDLINE_LINUX_DEFAULT.
pub fn grub_splash(text: &str) -> String {
    text.split('\n')
        .map(|l| if l.starts_with("GRUB_CMDLINE_LINUX_DEFAULT=") { with_splash(l) } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

fn current_theme() -> R<String> {
    Ok(pycompat::strip(&py::run(&["plymouth-set-default-theme"], None)?.stdout).to_string())
}

pub fn choice_of(theme: &str) -> &'static str {
    match theme {
        MESSAGES_THEME => "messages",
        PICTURE_THEME => "picture",
        _ => "animation",
    }
}

fn read_must(path: &str) -> R<String> {
    match fs::read(path) {
        Ok(b) => String::from_utf8(b).map(|t| py::universal(&t)).map_err(|e| Crash(format!("UnicodeDecodeError: {path}: {e}"))),
        Err(e) => Err(Crash(py::oserror(&e, Some(path)))),
    }
}

fn cmdline_splash() -> R<bool> {
    Ok(pycompat::split(&read_must("/proc/cmdline")?).contains(&"splash"))
}

/// Whether the kernel options the next unified kernel images are built with have "splash", on a system that starts through
/// systemd-boot: /etc/kernel/cmdline or a `*.conf` file under /etc/cmdline.d has the word on a line that is not a comment. The
/// files are the ones mkinitcpio takes (`find -xtype f -name '*.conf'`: in subfolders too, a link to a file counts, a link to
/// a folder is not entered), and so are the lines (those that do not start with "#"); a file that cannot be read is passed
/// over. Only the word itself counts, not `splash=...`.
fn systemd_boot_splash(root: &str) -> bool {
    fn names_splash(path: &Path) -> bool {
        let blank = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r');
        fs::read(path)
            .map(|b| b.split(|&c| c == b'\n').filter(|l| l.first() != Some(&b'#')).any(|l| l.split(blank).any(|w| w == b"splash")))
            .unwrap_or(false)
    }
    fn any_conf(dir: &Path) -> bool {
        let Ok(entries) = fs::read_dir(dir) else { return false };
        entries.flatten().any(|e| match e.file_type() {
            Ok(t) if t.is_dir() => any_conf(&e.path()),
            Ok(_) => e.file_name().as_encoded_bytes().ends_with(b".conf") && e.path().is_file() && names_splash(&e.path()),
            Err(_) => false,
        })
    }
    names_splash(Path::new(&format!("{root}{}", loader::CMDLINE))) || any_conf(Path::new(&format!("{root}{CMDLINE_D}")))
}

/// Plymouth is set up: in the start-up image, and "splash" in the kernel options (GRUB's settings; the running kernel only has
/// it from the next start). On systemd-boot the kernel options are the ones the next images are built with
/// (`systemd_boot_splash`, under `p.root`); GRUB's settings are not read there.
pub fn ready(p: &Paths) -> R<bool> {
    let hooked = exists(&p.dropin) || {
        let conf = read_must("/etc/mkinitcpio.conf")?;
        let after = conf.splitn(2, "HOOKS=").last().unwrap_or("");
        after.split('\n').next().unwrap_or("").contains("plymouth")
    };
    if loader::systemd_boot(&p.root) {
        return Ok(hooked && systemd_boot_splash(&p.root));
    }
    let splash = match fs::read(&p.grub_default) {
        Ok(b) => {
            let grub = String::from_utf8(b)
                .map(|t| py::universal(&t))
                .map_err(|e| Crash(format!("UnicodeDecodeError: {}: {e}", p.grub_default)))?;
            pycompat::splitlines(&grub).iter().any(|l| {
                l.starts_with("GRUB_CMDLINE_LINUX_DEFAULT=") && {
                    let v = l.split_once('=').map(|x| x.1).unwrap_or("");
                    pycompat::split(v.trim_matches(|c| c == '\'' || c == '"' || c == ' ')).contains(&"splash")
                }
            })
        }
        Err(_) => cmdline_splash()?,
    };
    Ok(hooked && splash)
}

fn get(p: &Paths) -> R<i32> {
    let theme = current_theme()?;
    let mut m = Map::new();
    m.insert("ready".into(), ready(p)?.into());
    // whether the system starts through GRUB: not on systemd-boot, even with an /etc/default/grub the grub package left
    m.insert("grub".into(), (!loader::systemd_boot(&p.root) && exists(&p.grub_default)).into());
    m.insert("theme".into(), theme.clone().into());
    m.insert("choice".into(), choice_of(&theme).into());
    m.insert("animation".into(), os_theme(p)?.into());
    m.insert("splash_now".into(), cmdline_splash()?.into());
    println!("{}", json::dumps(&Value::Object(m)));
    Ok(0)
}

/// Pillow's thumbnail() size for a picture of `w` x `h` in a box of `bw` x `bh`: None when it fits already (it is kept as it
/// is), else the size that keeps its shape, each side rounded to whichever of floor and ceiling keeps the shape better.
pub fn thumbnail_size(w: u32, h: u32, bw: u32, bh: u32) -> Option<(u32, u32)> {
    if bw >= w && bh >= h {
        return None;
    }
    let aspect = w as f64 / h as f64;
    let (x, y) = (bw as f64, bh as f64);
    // min(floor, ceil, key=...): the floor when the two keep the shape equally well
    let round_aspect = |n: f64, key: &dyn Fn(f64) -> f64| -> u32 {
        let (f, c) = (n.floor(), n.ceil());
        let pick = if key(c) < key(f) { c } else { f };
        (pick.max(1.0)) as u32
    };
    if x / y >= aspect {
        let nx = round_aspect(y * aspect, &|n| (aspect - n / y).abs());
        Some((nx, bh))
    } else {
        let ny = round_aspect(x / aspect, &|n| if n == 0.0 { 0.0 } else { (aspect - x / n).abs() });
        Some((bw, ny))
    }
}

/// image's Catmull-Rom cubic (`FilterType::CatmullRom`: B 0, C 0.5, support 2).
fn catmull_rom(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

/// For each of `dst` output pixels along one side, the first of the `src` input pixels it takes from and their weights
/// (summing to 1), as image's resize works them out: the filter stretched by the ratio when shrinking.
fn weights(src: u32, dst: u32) -> Vec<(usize, Vec<f32>)> {
    let ratio = src as f32 / dst as f32;
    let scale = ratio.max(1.0);
    let support = 2.0 * scale;
    (0..dst)
        .map(|i| {
            let center = (i as f32 + 0.5) * ratio;
            let left = ((center - support).floor() as i64).clamp(0, src as i64 - 1) as usize;
            let right = ((center + support).ceil() as i64).clamp(left as i64 + 1, src as i64) as usize;
            let mut w: Vec<f32> = (left..right).map(|j| catmull_rom((j as f32 + 0.5 - center) / scale)).collect();
            let sum: f32 = w.iter().sum();
            if sum != 0.0 {
                w.iter_mut().for_each(|x| *x /= sum);
            }
            (left, w)
        })
        .collect()
}

/// The picture resized to `w` x `h` (RGBA) with image's Catmull-Rom filter, one output row at a time: the input rows a
/// row needs are combined into one row of floats, then that row is resampled across. Nothing the size of the picture is
/// kept besides the input and the result; image's own resize keeps a whole intermediate picture in floats (138 MB for a
/// 12 MP photo, YGG-73).
pub fn shrink(img: image::DynamicImage, w: u32, h: u32) -> image::RgbaImage {
    let (sw, sh) = (img.width(), img.height());
    let (src, ch): (Vec<u8>, usize) = match img {
        image::DynamicImage::ImageRgb8(b) => (b.into_raw(), 3),
        image::DynamicImage::ImageRgba8(b) => (b.into_raw(), 4),
        other => (other.into_rgba8().into_raw(), 4),
    };
    let (wx, wy) = (weights(sw, w), weights(sh, h));
    let stride = sw as usize * ch;
    let mut out = image::RgbaImage::new(w, h);
    let mut row = vec![0f32; stride];
    let px = |v: f32| v.clamp(0.0, 255.0).round() as u8;
    for (y, (top, ws)) in wy.iter().enumerate() {
        row.fill(0.0);
        for (k, wt) in ws.iter().enumerate() {
            for (acc, &v) in row.iter_mut().zip(&src[(top + k) * stride..][..stride]) {
                *acc += wt * v as f32;
            }
        }
        let line = &mut out.as_mut()[y * w as usize * 4..][..w as usize * 4];
        for (x, (left, ws)) in wx.iter().enumerate() {
            let mut p = [0f32; 4];
            for (k, wt) in ws.iter().enumerate() {
                let b = (left + k) * ch;
                for c in 0..ch {
                    p[c] += wt * row[b + c];
                }
            }
            let a = if ch == 4 { px(p[3]) } else { 255 };
            line[x * 4..x * 4 + 4].copy_from_slice(&[px(p[0]), px(p[1]), px(p[2]), a]);
        }
    }
    out
}

/// Pillow refused a picture of more than twice Image.MAX_IMAGE_PIXELS (64 000 000) pixels before decoding it (and only
/// warned above once that).
pub const MAX_PIXELS: u64 = 2 * 64_000_000;

/// Your own picture as the Plymouth theme yggdrasil-picture: picture.png (at most 3840 x 2160, RGBA), the script and the
/// theme file. Only PNG, JPEG and WebP are decoded.
pub fn make_picture_theme(p: &Paths, src: &str) -> R<()> {
    let d = py::join(&p.themes, PICTURE_THEME);
    fs::create_dir_all(&d).map_err(|e| Crash(py::oserror(&e, Some(&d))))?;
    let unidentified = || Crash(format!("PIL.UnidentifiedImageError: cannot identify image file {}", pycompat::repr(src)));
    let reader =
        image::ImageReader::open(src).map_err(|e| Crash(py::oserror(&e, Some(src))))?.with_guessed_format().map_err(|_| unidentified())?;
    match reader.format() {
        Some(image::ImageFormat::Png) | Some(image::ImageFormat::Jpeg) | Some(image::ImageFormat::WebP) => {}
        _ => return Err(unidentified()),
    }
    let (w, h) = image::ImageReader::open(src)
        .and_then(|r| r.with_guessed_format())
        .map_err(|_| unidentified())?
        .into_dimensions()
        .map_err(|_| unidentified())?;
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(Crash(format!(
            "PIL.Image.DecompressionBombError: Image size ({} pixels) exceeds limit of {MAX_PIXELS} pixels, could be decompression bomb DOS attack.",
            w as u64 * h as u64
        )));
    }
    let img = reader.decode().map_err(|e| Crash(format!("OSError: {e}")))?;
    // the source is gone before the PNG is written (YGG-73: peak memory)
    let img = match thumbnail_size(img.width(), img.height(), 3840, 2160) {
        Some((nw, nh)) => shrink(img, nw, nh),
        None => img.into_rgba8(),
    };
    let out = py::join(&d, "picture.png");
    img.save_with_format(&out, image::ImageFormat::Png).map_err(|e| Crash(format!("OSError: {e}")))?;
    write_picture_theme(&d)
}

/// The picture theme's script and theme file in its folder `d`, around the picture.png there.
fn write_picture_theme(d: &str) -> R<()> {
    let script = py::join(d, &format!("{PICTURE_THEME}.script"));
    fs::write(&script, PICTURE_SCRIPT).map_err(|e| Crash(py::oserror(&e, Some(&script))))?;
    let theme = py::join(d, &format!("{PICTURE_THEME}.plymouth"));
    let text = format!(
        "[Plymouth Theme]\nName=Your picture\nDescription=Your own picture while the computer starts\nModuleName=script\n\n[script]\nImageDir={d}\nScriptFile={d}/{PICTURE_THEME}.script\n"
    );
    fs::write(&theme, text).map_err(|e| Crash(py::oserror(&e, Some(&theme))))?;
    Ok(())
}

/// sys.exit(message): the message on standard error, exit code 1.
fn exit_msg(msg: &str) -> R<i32> {
    eprintln!("{msg}");
    Ok(1)
}

/// subprocess.run(argv, capture_output=True, text=True), as `py::run` does it
type Runner = Box<dyn Fn(&[&str]) -> R<py::Output>>;

/// How `set` meets the system: the programs it runs and whether it runs as root. `Host::system()` is the real one; the tests
/// make one that writes the programs down and answers for them.
struct Host {
    run: Runner,
    is_root: bool,
}

impl Host {
    fn system() -> Host {
        // SAFETY: geteuid cannot fail
        Host { run: Box::new(|argv| py::run(argv, None)), is_root: unsafe { libc::geteuid() } == 0 }
    }
}

/// Writes `text` to `path` whole: a new file beside it (named so that mkinitcpio passes it over, and never opened through a
/// link: a link or file left at that name is removed first), 0644 whatever the umask, flushed to the disk and renamed over
/// the name (a link there is replaced, not followed); then the folder is flushed too.
fn write_synced(path: &Path, text: &str) -> io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file's path"));
    };
    let tmp = dir.join(format!(".{}.tmp", name.to_string_lossy()));
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(text.as_bytes())?;
            f.set_permissions(fs::Permissions::from_mode(0o644))?;
            f.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    fs::File::open(dir)?.sync_all()
}

/// The kernel's words for the boot screen on systemd-boot: Yggdrasil's drop-in under `root`, holding `text` (one of the
/// `CMDLINE_TEXT_*`) in place of whatever it held, its folder made (0755) when it is missing.
fn write_cmdline_dropin(root: &str, text: &str) -> Result<(), String> {
    let dir = format!("{root}{CMDLINE_D}");
    match fs::DirBuilder::new().mode(0o755).create(&dir) {
        // 0755 whatever the umask
        Ok(()) => fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).map_err(|e| py::oserror(&e, Some(&dir)))?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(py::oserror(&e, Some(&dir))),
    }
    let path = format!("{root}{CMDLINE_DROPIN}");
    write_synced(Path::new(&path), text).map_err(|e| py::oserror(&e, Some(&path)))
}

fn makedirs_for(path: &str) -> R<()> {
    let d = py::dirname(path);
    fs::create_dir_all(&d).map_err(|e| Crash(py::oserror(&e, Some(&d))))
}

fn write_file(path: &str, text: &str) -> R<()> {
    fs::write(path, text).map_err(|e| Crash(py::oserror(&e, Some(path))))
}

/// shutil.copy2: the bytes, the permissions and the times.
pub fn copy2(src: &str, dst: &str) -> R<()> {
    fs::copy(src, dst).map_err(|e| Crash(py::oserror(&e, Some(src))))?;
    let m = fs::metadata(src).map_err(|e| Crash(py::oserror(&e, Some(src))))?;
    use std::os::unix::fs::MetadataExt;
    let times =
        [libc::timespec { tv_sec: m.atime(), tv_nsec: m.atime_nsec() }, libc::timespec { tv_sec: m.mtime(), tv_nsec: m.mtime_nsec() }];
    if let Ok(c) = std::ffi::CString::new(dst) {
        unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0) };
    }
    Ok(())
}

/// (r.stderr or r.stdout).strip()[-n:]
fn tail_of(r: &py::Output, n: usize) -> String {
    let t = if r.stderr.is_empty() { &r.stdout } else { &r.stderr };
    py::last_chars(pycompat::strip(t), n)
}

/// `set`: Ok(Ok(the line for standard output, exit code 0)) or Ok(Err(the message for standard error, exit code 1)).
fn set(p: &Paths, h: &Host, what: &str, arg: Option<&str>) -> R<Result<String, String>> {
    if !h.is_root {
        return Ok(Err("bootscreen set needs root (Settings runs it with pkexec)".into()));
    }
    // the script worked out the OS's own animation whatever was asked for
    let os = os_theme(p)?;
    // the theme, and the words of Yggdrasil's kernel-options drop-in on systemd-boot
    let (theme, cmdline_text) = match what {
        "animation" => (os, CMDLINE_TEXT_GRAPHICAL),
        "messages" => (MESSAGES_THEME.to_string(), CMDLINE_TEXT_MESSAGES),
        "picture" => (PICTURE_THEME.to_string(), CMDLINE_TEXT_GRAPHICAL),
        _ => return Ok(Err("set animation | messages | picture [FILE]".into())),
    };
    if what == "picture" {
        let d = py::join(&p.themes, PICTURE_THEME);
        match arg {
            Some(a) if !a.is_empty() && Path::new(a).is_file() => make_picture_theme(p, a)?,
            // no picture named (Settings' "Apply again"): the one set before stays, and this version's script goes around it
            None if Path::new(&py::join(&d, "picture.png")).is_file() => write_picture_theme(&d)?,
            _ => return Ok(Err("the picture was not found".into())),
        }
    }
    // NVIDIA: its driver in the start-up image too (the boot screen is drawn through it from the start)
    if isdir(&format!("{}/sys/module/nvidia", p.root)) && !exists(&p.nvidia_dropin) {
        makedirs_for(&p.nvidia_dropin)?;
        write_file(&p.nvidia_dropin, NVIDIA_DROPIN_TEXT)?;
    }
    // Plymouth in the start-up image
    if !exists(&p.dropin) {
        makedirs_for(&p.dropin)?;
        write_file(&p.dropin, DROPIN_TEXT)?;
    }
    // "splash" on the kernel's command line: on GRUB in GRUB's settings, the old file kept; on systemd-boot in Yggdrasil's
    // drop-in, below
    let sd = loader::systemd_boot(&p.root);
    let g = &p.grub_default;
    if !sd && exists(g) {
        let old = read_must(g)?;
        let new = grub_splash(&old);
        if new != old {
            let kept = format!("{g}.before-bootscreen");
            if !exists(&kept) {
                copy2(g, &kept)?;
            }
            write_file(g, &new)?;
            let r = (h.run)(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"])?;
            if r.code != 0 {
                copy2(&kept, g)?;
                return Ok(Err(format!(
                    "GRUB could not be updated, nothing was changed: {}",
                    py::last_chars(pycompat::strip(&r.stderr), 300)
                )));
            }
        }
    }
    let r = (h.run)(&["plymouth-set-default-theme", theme.as_str()])?;
    if r.code != 0 {
        return Ok(Err(format!("Plymouth did not take the theme: {}", tail_of(&r, 300))));
    }
    // On systemd-boot: Yggdrasil's drop-in, which the rebuild below puts in every image. Every choice writes "splash", as
    // every choice adds it on GRUB, and none takes it away; the animation and the picture add plymouth.ignore-serial-consoles
    // and the messages do not, so a switch rewrites the file. Written only once Plymouth has taken the theme: a theme it
    // refuses leaves the file as it was, with the words of the theme Plymouth keeps
    if sd {
        if let Err(e) = write_cmdline_dropin(&p.root, cmdline_text) {
            return Ok(Err(format!("the boot screen's kernel option could not be written: {e}")));
        }
    }
    let r = (h.run)(&["mkinitcpio", "-P"])?;
    if r.code != 0 {
        // on systemd-boot the drop-in stays: it is what was asked for, and the next build takes it (a kernel update, or
        // setting the boot screen again)
        let kept =
            if sd { format!(" (the boot screen's kernel option stays in {CMDLINE_DROPIN} for the next build)") } else { String::new() };
        return Ok(Err(format!("the start-up image could not be rebuilt{kept}: {}", tail_of(&r, 400))));
    }
    Ok(Ok(format!("boot screen: {what} ({theme}); shows from the next start")))
}

/// `update`, which the package's update runs: NVIDIA's drop-in as an earlier version wrote it becomes this version's. One that
/// was changed by hand stays.
fn update(p: &Paths) -> R<()> {
    if fs::read(&p.nvidia_dropin).is_ok_and(|t| t == NVIDIA_DROPIN_TEXT_BEFORE.as_bytes()) {
        write_synced(Path::new(&p.nvidia_dropin), NVIDIA_DROPIN_TEXT).map_err(|e| Crash(py::oserror(&e, Some(&p.nvidia_dropin))))?;
    }
    Ok(())
}

fn dispatch(argv: &[String]) -> R<i32> {
    let a = &argv[1.min(argv.len())..];
    let p = Paths::get();
    match a.first().map(String::as_str) {
        Some("get") => get(&p),
        Some("set") if a.len() >= 2 => match set(&p, &Host::system(), &a[1], a.get(2).map(String::as_str))? {
            Ok(done) => {
                println!("{done}");
                Ok(0)
            }
            Err(why) => exit_msg(&why),
        },
        Some("update") => update(&p).map(|()| 0),
        _ => exit_msg(DOC),
    }
}

pub fn main(argv: &[String]) -> i32 {
    match dispatch(argv) {
        Ok(c) => c,
        Err(c) => py::crashed("bootscreen", &c),
    }
}

#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod tests;
