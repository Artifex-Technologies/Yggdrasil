//! "Convert to" in the right-click menu (YGG-424): a file in another format, beside the original, which stays as it is. Nothing is sent
//! anywhere. Pictures are read by the picture viewer (`yggdrasil-pictures --save-as`), sound and films by ffmpeg, documents by
//! LibreOffice when that is installed; what no program here can do is not offered.
//!
//! The file can be a stranger's, and ffmpeg and LibreOffice read a hundred formats each. So both run in a box of bubblewrap's: the one file
//! to read, a hidden folder for the new one, the programs of the system, and neither a network nor anything else of this computer. The
//! picture viewer locks itself in.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use crate::archive::{die_with_parent, kill_group, STOPPED};
use crate::fileops::{self, FileState, Level, Progress, Waiting};
use crate::flush::Drive;
use crate::hidden;
use crate::privacy::on_path;

/// What a file is, by its ending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Sound,
    Film,
    Letter,
    Table,
    Slides,
}

/// (`.ts` is no film here: most are TypeScript)
const KINDS: [(Kind, &[&str]); 6] = [
    (
        Kind::Picture,
        &[
            "jpg", "jpeg", "jfif", "png", "webp", "gif", "bmp", "tif", "tiff", "avif", "heic", "heif", "jxl", "svg", "qoi", "ico", "tga",
            "ppm", "pgm", "pbm",
        ],
    ),
    (Kind::Sound, &["mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "aac", "aiff", "aif", "wma", "ape", "wv", "mka", "amr"]),
    (Kind::Film, &["mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "m2ts", "mts", "3gp", "ogv", "vob"]),
    (Kind::Letter, &["docx", "doc", "odt", "rtf"]),
    (Kind::Table, &["xlsx", "xls", "ods", "csv"]),
    (Kind::Slides, &["pptx", "ppt", "odp"]),
];

/// The formats that can be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Jpeg,
    Png,
    Webp,
    Mp4,
    Mkv,
    Webm,
    Gif,
    Mp3,
    M4a,
    Opus,
    Flac,
    Wav,
    Pdf,
    Docx,
    Odt,
    Txt,
    Xlsx,
    Ods,
    Csv,
    Pptx,
    Odp,
}

impl To {
    /// The first of these is the ending that the new file gets; a file with any of them has the format already.
    fn endings(self) -> &'static [&'static str] {
        match self {
            To::Jpeg => &["jpg", "jpeg", "jfif"],
            To::Png => &["png"],
            To::Webp => &["webp"],
            To::Mp4 => &["mp4"],
            To::Mkv => &["mkv"],
            To::Webm => &["webm"],
            To::Gif => &["gif"],
            To::Mp3 => &["mp3"],
            To::M4a => &["m4a"],
            To::Opus => &["opus"],
            To::Flac => &["flac"],
            To::Wav => &["wav"],
            To::Pdf => &["pdf"],
            To::Docx => &["docx"],
            To::Odt => &["odt"],
            To::Txt => &["txt"],
            To::Xlsx => &["xlsx"],
            To::Ods => &["ods"],
            To::Csv => &["csv"],
            To::Pptx => &["pptx"],
            To::Odp => &["odp"],
        }
    }

    /// What people call it.
    pub fn name(self) -> &'static str {
        match self {
            To::Jpeg => "JPEG",
            To::Png => "PNG",
            To::Webp => "WebP",
            To::Mp4 => "MP4",
            To::Mkv => "MKV",
            To::Webm => "WebM",
            To::Gif => "GIF",
            To::Mp3 => "MP3",
            To::M4a => "M4A",
            To::Opus => "Opus",
            To::Flac => "FLAC",
            To::Wav => "WAV",
            To::Pdf => "PDF",
            To::Docx => "Word (DOCX)",
            To::Odt => "OpenDocument (ODT)",
            To::Txt => "Plain text",
            To::Xlsx => "Excel (XLSX)",
            To::Ods => "OpenDocument (ODS)",
            To::Csv => "CSV",
            To::Pptx => "PowerPoint (PPTX)",
            To::Odp => "OpenDocument (ODP)",
        }
    }

    /// The entry in the menu for files of `kind`.
    pub fn label(self, kind: Kind) -> String {
        match (self, kind) {
            (To::Mp3, Kind::Film) => "MP3 (sound only)".into(),
            (To::Csv, _) => "CSV (first sheet)".into(),
            _ => self.name().into(),
        }
    }

    fn is(self, ending: &str) -> bool {
        self.endings().contains(&ending)
    }

    /// LibreOffice's name for it.
    fn filter(self) -> &'static str {
        match self {
            To::Docx => "docx:MS Word 2007 XML",
            To::Txt => "txt:Text (encoded):UTF8",
            To::Xlsx => "xlsx:Calc MS Excel 2007 XML",
            // (commas, quotation marks, UTF-8)
            To::Csv => "csv:Text - txt - csv (StarCalc):44,34,76",
            To::Pptx => "pptx:Impress MS PowerPoint 2007 XML",
            _ => self.endings()[0],
        }
    }
}

/// The programs that this needs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pictures,
    Ffmpeg,
    Office,
}

impl Tool {
    fn is_there(self) -> bool {
        match self {
            Tool::Pictures => on_path("yggdrasil-pictures"),
            Tool::Ffmpeg => ["ffmpeg", "ffprobe", "bwrap"].into_iter().all(on_path),
            Tool::Office => ["soffice", "bwrap"].into_iter().all(on_path),
        }
    }
}

fn ending(name: &str) -> String {
    name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

/// What files with these names all are; None: nothing that can be converted, or several kinds.
pub fn kind<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Kind> {
    let of = |name: &str| KINDS.iter().find(|(_, all)| all.contains(&ending(name).as_str())).map(|(k, _)| *k);
    let mut kinds = names.into_iter().map(of);
    let first = kinds.next()??;
    kinds.all(|k| k == Some(first)).then_some(first)
}

/// What the files with these `names`, all of `kind`, can become on this computer.
pub fn offers(kind: Kind, names: &[&str]) -> Vec<To> {
    let (all, tools): (&[To], &[Tool]) = match kind {
        Kind::Picture => (&[To::Jpeg, To::Png, To::Webp, To::Mp4], &[Tool::Pictures, Tool::Ffmpeg]),
        Kind::Sound => (&[To::Mp3, To::M4a, To::Opus, To::Flac, To::Wav], &[Tool::Ffmpeg]),
        Kind::Film => (&[To::Mp4, To::Mkv, To::Webm, To::Gif, To::Mp3], &[Tool::Ffmpeg]),
        Kind::Letter => (&[To::Pdf, To::Docx, To::Odt, To::Txt], &[Tool::Office]),
        Kind::Table => (&[To::Pdf, To::Xlsx, To::Ods, To::Csv], &[Tool::Office]),
        Kind::Slides => (&[To::Pdf, To::Pptx, To::Odp], &[Tool::Office]),
    };
    let there: Vec<Tool> = tools.iter().copied().filter(|t| t.is_there()).collect();
    let can = |to: To| match (kind, to) {
        // (what moves in a GIF, which no other picture here is made for)
        (Kind::Picture, To::Mp4) => there.contains(&Tool::Ffmpeg) && names.iter().all(|n| ending(n) == "gif"),
        (Kind::Picture, To::Webp) => there.len() == 2,
        _ => there.contains(&tools[0]),
    };
    all.iter().copied().filter(|to| can(*to) && !names.iter().all(|n| to.is(&ending(n)))).collect()
}

/// Files, and what they become.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub files: Vec<PathBuf>,
    pub to: To,
}

impl Spec {
    /// "photo.heic to JPEG", "3 files to JPEG".
    pub fn what(&self) -> String {
        let files = match self.files.as_slice() {
            [one] => fileops::name_of(one),
            all => format!("{} files", all.len()),
        };
        format!("{files} to {}", self.to.name())
    }
}

/// What became of them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Done {
    /// The new files.
    pub made: Vec<PathBuf>,
    /// So many had the format already.
    pub same: usize,
    /// The names of those that failed, and why.
    pub failed: Vec<(String, String)>,
    pub stopped: bool,
    /// What a new file has not of its original, and what is said of the drive.
    pub notes: Vec<String>,
}

impl Done {
    fn note(&mut self, what: String) {
        if !self.notes.contains(&what) {
            self.notes.push(what);
        }
    }

    /// What the status line says.
    pub fn said(&self, spec: &Spec) -> String {
        let files = |n: usize| if n == 1 { "1 file".to_string() } else { format!("{n} files") };
        let mut parts = vec![];
        match (self.made.as_slice(), spec.files.as_slice()) {
            ([], _) => {}
            ([new], [old]) => parts.push(format!("Converted {} to {}", fileops::name_of(old), fileops::name_of(new))),
            (made, _) => parts.push(format!("Converted {} to {}", files(made.len()), spec.to.name())),
        }
        if self.stopped {
            parts.push(if parts.is_empty() { format!("Stopped converting {}", spec.what()) } else { "then stopped".into() });
        }
        if self.same > 0 {
            parts.push(format!("{} already {}", files(self.same), spec.to.name()));
        }
        match self.failed.as_slice() {
            [] => {}
            [(name, why)] => parts.push(format!("{name} could not be converted: {why}")),
            [(name, why), ..] => parts.push(format!("{} could not be converted, {name}: {why}", files(self.failed.len()))),
        }
        parts.extend(self.notes.iter().cloned());
        parts.join(". ")
    }
}

/// Converts them one after the other, each with a line in `prog`'s list.
pub fn run(spec: &Spec, prog: &Progress, drive: Arc<dyn Drive>) -> Done {
    let sizes: Vec<u64> = spec.files.iter().map(|f| std::fs::metadata(f).map_or(0, |m| m.len())).collect();
    prog.total_files.store(spec.files.len() as u64, Relaxed);
    prog.total_bytes.store(sizes.iter().sum(), Relaxed);
    prog.scanning.store(false, Relaxed);
    let (mut done, mut before) = (Done::default(), 0);
    for (i, (file, size)) in spec.files.iter().zip(sizes).enumerate() {
        if prog.cancel.load(Relaxed) {
            done.stopped = true;
            break;
        }
        let next = &spec.files[i + 1..];
        if let Ok(mut log) = prog.log.lock() {
            let some = next.iter().take(fileops::AHEAD).map(|f| Waiting { path: f.clone(), is_dir: false }).collect();
            log.ahead = vec![Level { next: some, more: next.len() > fileops::AHEAD }];
        }
        prog.begin(file, file, false, size);
        let name = fileops::name_of(file);
        let state = if spec.to.is(&ending(&name)) {
            done.same += 1;
            FileState::Same
        } else {
            let mut on = |share: f64| {
                let bytes = (size as f64 * share.clamp(0.0, 1.0)) as u64;
                prog.done_bytes.store(before + bytes, Relaxed);
                prog.copied(file, bytes);
            };
            match one(file, spec.to, prog, &drive, &mut on) {
                Ok(new) => {
                    done.made.push(new.at);
                    new.note.into_iter().for_each(|n| done.note(format!("{n} not in the {}", spec.to.name())));
                    match new.unwritten {
                        None => FileState::Done,
                        Some(why) if why == fileops::UNWRITTEN => {
                            done.stopped = true;
                            done.note(format!("The last one is {}", fileops::EJECT_FIRST));
                            FileState::Unwritten
                        }
                        Some(why) => {
                            done.failed.push((name, why.clone()));
                            FileState::Failed(why)
                        }
                    }
                }
                Err(why) if why == STOPPED => {
                    done.stopped = true;
                    FileState::Stopped
                }
                Err(why) => {
                    done.failed.push((name, why.clone()));
                    FileState::Failed(why)
                }
            }
        };
        before += size;
        if state != FileState::Stopped {
            prog.done_bytes.store(before, Relaxed);
            prog.done_files.fetch_add(1, Relaxed);
        }
        prog.end(file, state);
        if done.stopped {
            break;
        }
    }
    if let Ok(mut log) = prog.log.lock() {
        log.ahead.clear();
    }
    done
}

struct New {
    at: PathBuf,
    /// What it has not of the original.
    note: Option<&'static str>,
    /// Why it is not known to be on its drive.
    unwritten: Option<String>,
}

/// The hidden folder in which a new file is made: beside the original, so that it gets its name in one step.
struct Stage(PathBuf);

impl Stage {
    fn new(dir: &Path) -> std::io::Result<Stage> {
        hidden::clean(dir);
        let at = hidden::path(dir, None)?;
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&at)?;
        Ok(Stage(at))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fileops::remove_tree(&self.0);
    }
}

fn one(file: &Path, to: To, prog: &Progress, drive: &Arc<dyn Drive>, on: &mut dyn FnMut(f64)) -> Result<New, String> {
    let failed = |e: std::io::Error| fileops::reason(&e);
    let dir = file.parent().unwrap_or(Path::new("/"));
    fileops::refuse_trash(dir).map_err(failed)?;
    let was = std::fs::metadata(file).map_err(failed)?;
    if !was.is_file() {
        return Err("It is not a file".into());
    }
    let name = format!("{}.{}", file.file_stem().unwrap_or_default().to_string_lossy(), to.endings()[0]);
    // (a name that the drive cannot have comes out now, and not when all the work is done)
    fileops::free_now(fileops::candidates(dir, &name)).map_err(failed)?;
    let place = drive.place(dir);
    let stage = Stage::new(dir).map_err(failed)?;
    let source = Source { file: file.to_path_buf(), ending: ending(&fileops::name_of(file)) };
    let (new, note) = match kind([&*fileops::name_of(file)]) {
        Some(Kind::Picture) if to != To::Mp4 => (picture(&source, to, &stage.0, prog)?, None),
        Some(Kind::Letter | Kind::Table | Kind::Slides) => (document(&source, to, &stage.0, prog)?, None),
        Some(_) => media(&source, to, &stage.0, prog, on)?,
        None => return Err("It is of no kind that can be converted".into()),
    };
    if !std::fs::symlink_metadata(&new).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Err("Nothing came out of it".into());
    }
    // (whoever cannot read the original cannot read this one; a drive without rights of its own refuses, and has none to give)
    let mode = std::os::unix::fs::PermissionsExt::mode(&was.permissions()) & 0o666 | 0o600;
    let _ = std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(mode));
    let at = fileops::move_unpacked(prog, &new, dir, &name).map_err(failed)?;
    drop(stage);
    let unwritten = fileops::write_out(place, prog, drive.clone()).err();
    Ok(New { at, note, unwritten })
}

/// The file to read, and its ending, by which the programs know it.
struct Source {
    file: PathBuf,
    ending: String,
}

impl Source {
    /// Where it is in the box.
    fn inside(&self) -> String {
        format!("/in/source.{}", self.ending)
    }
}

/// `program` in a box that has nothing but the system's programs, the source to read and `out` to write into, as `/out`.
fn boxed(program: &str, source: &Source, out: &Path) -> Command {
    let mut c = Command::new("bwrap");
    c.args(["--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib"]);
    c.args(["--symlink", "usr/lib64", "/lib64", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    for f in ["/etc/ld.so.cache", "/etc/fonts", "/etc/libreoffice"] {
        c.args(["--ro-bind-try", f, f]);
    }
    c.arg("--ro-bind").arg(&source.file).arg(source.inside());
    c.arg("--bind").arg(out).arg("/out");
    c.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]);
    c.args(["--setenv", "PATH", "/usr/bin", "--setenv", "HOME", "/tmp", "--chdir", "/tmp"]);
    if program == "soffice" {
        // (the document's own fonts, and dates and numbers as they are written here)
        if let Some(fonts) = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/fonts")) {
            c.arg("--ro-bind-try").arg(fonts).arg("/tmp/.local/share/fonts");
        }
        for var in ["LANG", "LC_ALL", "LC_NUMERIC", "LC_TIME", "LC_MONETARY", "LC_PAPER"] {
            if let Some(v) = std::env::var_os(var) {
                c.args([OsStr::new("--setenv"), var.as_ref(), &v]);
            }
        }
    }
    c.args(["--", program]);
    c
}

/// Runs it after everything else that wants the processor, and hears its lines. Err: [`STOPPED`] after Cancel, or what it said last.
fn work(mut c: Command, prog: &Progress, on: &mut dyn FnMut(&str)) -> Result<(), String> {
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    die_with_parent(&mut c, libc::SIGKILL);
    // SAFETY: setpriority only, in the child between fork and exec (async-signal-safe)
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut c, || {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
    let program = c.get_program().to_string_lossy().into_owned();
    let mut child = c.spawn().map_err(|e| format!("{program} could not be started: {}", fileops::reason(&e)))?;
    let (out, mut err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let (tell, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tell.send(line).is_err() {
                return;
            }
        }
    });
    // (the end of what it says, however much that is)
    let said = std::thread::spawn(move || {
        let (mut last, mut b) = (vec![], [0; 4096]);
        while let Ok(n @ 1..) = err.read(&mut b) {
            last.extend_from_slice(&b[..n]);
            last.drain(..last.len().saturating_sub(8192));
        }
        String::from_utf8_lossy(&last).into_owned()
    });
    let mut over = false;
    let status = loop {
        if prog.cancel.load(Relaxed) {
            kill_group(&mut child);
            return Err(STOPPED.into());
        }
        match lines.recv_timeout(Duration::from_millis(if over { 0 } else { 50 })) {
            Ok(line) => {
                on(&line);
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) if over => std::thread::sleep(Duration::from_millis(10)),
            Err(RecvTimeoutError::Disconnected) => over = true,
        }
        if let Some(s) = child.try_wait().map_err(|e| fileops::reason(&e))? {
            break s;
        }
    };
    let said = said.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    Err(plain(&said))
}

const UNREAD: &str = "LibreOffice could not read it. It may be damaged, or ask for a password";

/// What a program said when it failed, for a person.
fn plain(said: &str) -> String {
    if said.contains("No space left on device") {
        return "There is no room for it on the disk".into();
    }
    if said.contains("source file could not be loaded") {
        return UNREAD.into();
    }
    let damaged = ["Invalid data found", "moov atom not found", "could not find codec parameters", "End of file"];
    if damaged.iter().any(|d| said.contains(d)) {
        return "It is damaged, or not what its ending says".into();
    }
    let last = said.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("the program that converts it failed");
    // ("[libx264 @ 0x55d0c8] ..." and the name in the box say nothing to anybody)
    let last = last.strip_prefix('[').and_then(|l| l.split_once("] ")).map_or(last, |(_, l)| l);
    let last = match last.strip_prefix("/in/source.") {
        Some(l) => l.split_once(": ").map_or(last, |(_, l)| l),
        None => last,
    };
    last.chars().filter(|c| !c.is_control()).take(300).collect()
}

fn picture(source: &Source, to: To, stage: &Path, prog: &Progress) -> Result<PathBuf, String> {
    let made = stage.join(if to == To::Jpeg { "new.jpg" } else { "new.png" });
    let mut c = Command::new("yggdrasil-pictures");
    c.arg("--save-as").arg(&made).arg(std::path::absolute(&source.file).map_err(|e| fileops::reason(&e))?);
    work(c, prog, &mut |_| ())?;
    if to != To::Webp {
        return Ok(made);
    }
    let step = Source { file: made, ending: "png".into() };
    let mut c = boxed("ffmpeg", &step, stage);
    c.args(["-nostdin", "-v", "error", "-i", &step.inside(), "-c:v", "libwebp", "-quality", "85", "-frames:v", "1", "/out/new.webp"]);
    work(c, prog, &mut |_| ())?;
    Ok(stage.join("new.webp"))
}

fn document(source: &Source, to: To, stage: &Path, prog: &Progress) -> Result<PathBuf, String> {
    let mut c = boxed("soffice", source, stage);
    c.args(["-env:UserInstallation=file:///tmp/office", "--headless", "--norestore"]);
    if source.ending == "csv" {
        // (commas, semicolons or tabs, quotation marks, UTF-8)
        c.arg("--infilter=CSV:44/59/9,34,76");
    }
    c.args(["--convert-to", to.filter(), "--outdir", "/out", &source.inside()]);
    work(c, prog, &mut |_| ())?;
    let new = stage.join("source").with_extension(to.endings()[0]);
    // (it ends well also when it could not)
    if new.exists() {
        Ok(new)
    } else {
        Err(UNREAD.into())
    }
}

/// What ffprobe says of a file.
#[derive(Debug, Default, PartialEq)]
struct Probe {
    seconds: f64,
    film: Option<Track>,
    /// The first picture that goes with a song.
    cover: Option<Track>,
    sound: Vec<Track>,
    subtitles: Vec<Track>,
}

#[derive(Debug, Default, PartialEq)]
struct Track {
    index: u64,
    codec: String,
    /// The pixels' or samples' form.
    form: String,
    /// How light is written: what is made for bright screens has its own.
    transfer: String,
    channels: u64,
    bits: u64,
}

impl Probe {
    fn read(json: &str) -> Probe {
        let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let number = |v: &serde_json::Value| v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0);
        let mut p = Probe { seconds: v["format"]["duration"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0), ..Probe::default() };
        for s in v["streams"].as_array().into_iter().flatten() {
            let text = |key: &str| s[key].as_str().unwrap_or_default().to_string();
            let form = if s["pix_fmt"].is_string() { text("pix_fmt") } else { text("sample_fmt") };
            let bits = number(&s["bits_per_raw_sample"]).max(number(&s["bits_per_sample"]));
            let (codec, transfer) = (text("codec_name"), text("color_transfer"));
            let t = Track { index: number(&s["index"]), codec, form, transfer, channels: number(&s["channels"]), bits };
            match s["codec_type"].as_str() {
                Some("video") if s["disposition"]["attached_pic"] == 1 => drop(p.cover.get_or_insert(t)),
                Some("video") => drop(p.film.get_or_insert(t)),
                Some("audio") if !t.codec.is_empty() => p.sound.push(t),
                Some("subtitle") => p.subtitles.push(t),
                _ => {}
            }
        }
        p
    }
}

fn media(
    source: &Source,
    to: To,
    stage: &Path,
    prog: &Progress,
    on: &mut dyn FnMut(f64),
) -> Result<(PathBuf, Option<&'static str>), String> {
    let mut c = boxed("ffprobe", source, stage);
    c.args(["-v", "error", "-show_entries"]);
    c.arg(
        "format=duration:stream=index,codec_type,codec_name,pix_fmt,sample_fmt,bits_per_raw_sample,bits_per_sample,channels,color_transfer\
         :stream_disposition=attached_pic",
    );
    c.args(["-of", "json", &source.inside()]);
    let mut json = String::new();
    work(c, prog, &mut |line| json.push_str(line))?;
    let probe = Probe::read(&json);
    let (args, note) = arguments(&probe, to, &source.ending)?;
    let new = format!("new.{}", to.endings()[0]);
    let mut c = boxed("ffmpeg", source, stage);
    // (some films have no times of their own that another format could take over)
    c.args(["-nostdin", "-v", "error", "-nostats", "-progress", "pipe:1", "-fflags", "+genpts", "-i", &source.inside()]);
    c.args(args).arg(format!("/out/{new}"));
    work(c, prog, &mut |line| {
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|t| t.parse::<f64>().ok()) {
            if probe.seconds > 0.0 {
                on(us / 1e6 / probe.seconds);
            }
        }
    })?;
    Ok((stage.join(new), note))
}

/// The longest film that becomes a GIF, which has no compression to speak of.
const GIF: f64 = 60.0;
/// For ordinary screens: what is made for bright ones would look washed out. The white of paper has 203 nits there and stays nearly as
/// bright here, and what is brighter, up to 1000, is pressed into the rest.
const DARKER: &str = "zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=mobius:param=0.3:desat=0:peak=4.93,\
                      zscale=t=bt709:m=bt709:r=tv";
const LEFT_OUT: &str = "Its subtitles are pictures, which are";

/// ffmpeg's arguments between the source and the new file, and what the new one has not. What fits already is taken over as it is: that
/// is quick, and loses nothing.
fn arguments(p: &Probe, to: To, from: &str) -> Result<(Vec<OsString>, Option<&'static str>), String> {
    let mut a: Vec<OsString> = vec![];
    // (none of them has a space in it)
    let mut put = |words: String| a.extend(words.split(' ').map(OsString::from));
    let sound = |n: usize, t: &Track, to: To| {
        let all = t.channels.max(1);
        match to {
            To::Mp4 | To::M4a if t.codec == "aac" => format!("-c:a:{n} copy"),
            To::Mp4 | To::Mp3 if t.codec == "mp3" => format!("-c:a:{n} copy"),
            To::Webm if ["opus", "vorbis"].contains(&&*t.codec) => format!("-c:a:{n} copy"),
            To::Opus if t.codec == "opus" => format!("-c:a:{n} copy"),
            To::Flac if t.codec == "flac" => format!("-c:a:{n} copy"),
            To::Mp3 => format!("-c:a:{n} libmp3lame -q:a:{n} 2"),
            // (libopus knows fewer arrangements of loudspeakers than there are)
            To::Webm | To::Opus => {
                format!("-c:a:{n} libopus -b:a:{n} {}k -filter:a:{n} aformat=channel_layouts=7.1|5.1|stereo|mono", (64 * all).min(510))
            }
            // (sound that was made smaller has no more than 16 bits to keep, though it is read with more)
            To::Flac if t.bits > 16 => format!("-c:a:{n} flac -sample_fmt:a:{n} s32"),
            To::Flac => format!("-c:a:{n} flac -sample_fmt:a:{n} s16"),
            To::Wav if t.bits > 16 => format!("-c:a:{n} pcm_s24le -rf64 auto"),
            To::Wav => format!("-c:a:{n} pcm_s16le -rf64 auto"),
            _ => format!("-c:a:{n} aac -b:a:{n} {}k", (96 * all).min(512)),
        }
    };
    if matches!(to, To::Mp3 | To::M4a | To::Opus | To::Flac | To::Wav) {
        let t = p.sound.first().ok_or("There is no sound in it")?;
        put(format!("-map 0:{}", t.index));
        put(sound(0, t, to));
        let cover = p.cover.as_ref().filter(|c| matches!(to, To::Mp3 | To::M4a | To::Flac) && ["mjpeg", "png"].contains(&&*c.codec));
        if let Some(c) = cover {
            put(format!("-map 0:{} -c:v copy -disposition:v:0 attached_pic", c.index));
        }
        if ["ogg", "oga", "opus"].contains(&from) {
            // (there the title and the artist belong to the sound, and not to the file)
            put(format!("-map_metadata 0:s:{}", t.index));
        }
        return Ok((a, None));
    }
    let film = p.film.as_ref().ok_or("There is no film in it")?;
    let bright = ["smpte2084", "arib-std-b67"].contains(&&*film.transfer);
    let looks = |rest: &str| if bright { format!("{DARKER},{rest}") } else { rest.into() };
    put(format!("-map 0:{}", film.index));
    if to == To::Gif {
        if p.seconds > GIF {
            return Err("It is longer than a minute, which is too much for a GIF".into());
        }
        let small = "scale=w='min(640,iw)':h='min(640,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos";
        put(format!("-vf {}", looks(&format!("fps=12,{small},format=yuv420p,split[a][b];[a]palettegen[p];[b][p]paletteuse"))));
        return Ok((a, None));
    }
    for t in &p.sound {
        put(format!("-map 0:{}", t.index));
    }
    let of_letters = |t: &Track| ["subrip", "ass", "ssa", "webvtt", "mov_text", "text"].contains(&&*t.codec);
    let subtitles: Vec<&Track> = p.subtitles.iter().filter(|t| to == To::Mkv || of_letters(t)).collect();
    for t in &subtitles {
        put(format!("-map 0:{}", t.index));
    }
    let even = looks("scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p");
    match to {
        To::Mkv => {
            put("-map 0:t? -c copy".into());
            for (n, _) in subtitles.iter().enumerate().filter(|(_, t)| t.codec == "mov_text") {
                put(format!("-c:s:{n} srt"));
            }
            return Ok((a, None));
        }
        To::Webm if ["vp8", "vp9", "av1"].contains(&&*film.codec) => put("-c:v copy".into()),
        To::Webm => put(format!("-c:v libvpx-vp9 -crf 32 -b:v 0 -row-mt 1 -cpu-used 4 -vf {even}")),
        _ if film.codec == "h264" && ["yuv420p", "yuvj420p"].contains(&&*film.form) => put("-c:v copy".into()),
        _ => put(format!("-c:v libx264 -crf 20 -vf {even}")),
    }
    for (n, t) in p.sound.iter().enumerate() {
        put(sound(n, t, to));
    }
    put(if to == To::Webm { "-c:s webvtt" } else { "-c:s mov_text -movflags +faststart" }.into());
    Ok((a, (subtitles.len() < p.subtitles.len()).then_some(LEFT_OUT)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flush::Drives;
    use crate::scratch::Scratch;

    /// Whether films can be made and converted here (not where a box in a box is refused).
    fn works() -> bool {
        let source = Source { file: "/usr/bin/env".into(), ending: "bin".into() };
        let box_ = boxed("true", &source, &std::env::temp_dir()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        let all = box_ && Tool::Ffmpeg.is_there();
        if !all {
            println!("SKIPPED: this needs ffmpeg, and bubblewrap where it may make a box");
        }
        all
    }

    /// Made by ffmpeg, from what it can draw and play itself.
    fn film(at: &Path, args: &str) {
        let mut c = Command::new("ffmpeg");
        c.args(["-nostdin", "-v", "error", "-y"]).args(args.split_whitespace()).arg(at);
        assert!(c.status().unwrap().success(), "{args}");
    }

    const PICTURE: &str = "-f lavfi -i testsrc=duration=1:size=321x201:rate=10";
    const TONE: &str = "-f lavfi -i sine=duration=1:sample_rate=44100";

    fn probe(file: &Path) -> Probe {
        let mut c = Command::new("ffprobe");
        c.args(["-v", "error", "-show_streams", "-show_format", "-of", "json"]).arg(file);
        Probe::read(&String::from_utf8(c.output().unwrap().stdout).unwrap())
    }

    fn tag(file: &Path, name: &str) -> String {
        let show = format!("format_tags={name}:stream_tags={name}");
        let out = Command::new("ffprobe").args(["-v", "error", "-show_entries", &show, "-of", "csv=p=0"]).arg(file).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().trim_matches(',').into()
    }

    fn go(files: &[&Path], to: To) -> (Done, Progress) {
        let prog = Progress::default();
        let done = run(&Spec { files: files.iter().map(|f| f.to_path_buf()).collect(), to }, &prog, Arc::new(Drives));
        (done, prog)
    }

    /// All names in the folder, sorted.
    fn names(d: &Path) -> Vec<String> {
        let mut all: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        all.sort();
        all
    }

    #[test]
    fn a_file_is_known_by_its_ending() {
        for (names, want) in [
            (&["a.JPG", "b.heic"][..], Some(Kind::Picture)),
            (&["a.b.flac"], Some(Kind::Sound)),
            (&["a.jpg", "b.mp3"], None),
            (&["a.jpg", "b"], None),
            (&["main.ts"], None),
            (&[".mp4"], None),
            (&[], None),
        ] {
            assert_eq!(kind(names.iter().copied()), want, "{names:?}");
        }
    }

    #[test]
    fn what_it_has_already_is_not_offered() {
        if Tool::Ffmpeg.is_there() {
            assert_eq!(offers(Kind::Sound, &["a.mp3", "b.MP3"]), [To::M4a, To::Opus, To::Flac, To::Wav]);
            assert_eq!(offers(Kind::Sound, &["a.mp3", "b.wav"]).len(), 5);
            assert!(offers(Kind::Picture, &["a.gif"]).contains(&To::Mp4));
            assert!(!offers(Kind::Picture, &["a.gif", "b.png"]).contains(&To::Mp4));
        }
        assert_eq!(offers(Kind::Letter, &["a.odt"]).is_empty(), !Tool::Office.is_there());
        assert_eq!((To::Mp3.label(Kind::Film), To::Mp3.label(Kind::Sound)), ("MP3 (sound only)".into(), "MP3".into()));
    }

    fn said(p: &Probe, to: To, from: &str) -> String {
        let all = arguments(p, to, from).unwrap().0;
        all.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn what_fits_is_taken_over_as_it_is() {
        let track =
            |index, codec: &str, form: &str| Track { index, codec: codec.into(), form: form.into(), channels: 2, ..Track::default() };
        let mut p = Probe {
            seconds: 9.0,
            film: Some(track(0, "h264", "yuv420p")),
            cover: Some(track(1, "mjpeg", "")),
            sound: vec![track(2, "aac", ""), track(3, "ac3", "")],
            subtitles: vec![track(4, "subrip", ""), track(5, "hdmv_pgs_subtitle", "")],
        };
        let (a, note) = arguments(&p, To::Mp4, "mkv").unwrap();
        assert_eq!(note, Some(LEFT_OUT));
        assert_eq!(a.len(), said(&p, To::Mp4, "mkv").split(' ').count());
        assert_eq!(
            said(&p, To::Mp4, "mkv"),
            "-map 0:0 -map 0:2 -map 0:3 -map 0:4 -c:v copy -c:a:0 copy -c:a:1 aac -b:a:1 192k -c:s mov_text -movflags +faststart"
        );
        assert_eq!(said(&p, To::Mkv, "mp4"), "-map 0:0 -map 0:2 -map 0:3 -map 0:4 -map 0:5 -map 0:t? -c copy");
        assert_eq!(said(&p, To::M4a, "mkv"), "-map 0:2 -c:a:0 copy -map 0:1 -c:v copy -disposition:v:0 attached_pic");
        assert!(said(&p, To::Webm, "mkv").contains("libvpx-vp9"));
        // one that few players can show, and one for bright screens
        p.film = Some(Track { transfer: "smpte2084".into(), ..track(0, "hevc", "yuv420p10le") });
        assert!(said(&p, To::Mp4, "mkv").contains("libx264 -crf 20 -vf zscale=t=linear"));
        assert!(!said(&p, To::Mkv, "mp4").contains("zscale"));
        // more bits only where the original has them
        p.sound[0] = Track { bits: 24, ..track(2, "flac", "s32") };
        assert!(said(&p, To::Wav, "flac").contains("pcm_s24le") && said(&p, To::Flac, "flac").contains("copy"));
        p.sound[0] = track(2, "mp3", "fltp");
        assert!(said(&p, To::Wav, "mp3").contains("pcm_s16le") && said(&p, To::Flac, "mp3").contains("s16"));
        p.seconds = 61.0;
        assert!(arguments(&p, To::Gif, "mp4").unwrap_err().contains("longer than a minute"));
        assert_eq!(arguments(&Probe::default(), To::Mp3, "mp4").unwrap_err(), "There is no sound in it");
        assert_eq!(arguments(&Probe::default(), To::Mp4, "gif").unwrap_err(), "There is no film in it");
    }

    #[test]
    fn a_reason_is_in_plain_words() {
        for (what, want) in [
            (
                "[mov @ 0x55] moov atom not found\n/in/source.mp4: Invalid data found when processing input\n",
                "It is damaged, or not what its ending says",
            ),
            ("av_interleaved_write_frame(): No space left on device", "There is no room for it on the disk"),
            ("one\n[libx264 @ 0x55d0] it does not fit\n\n", "it does not fit"),
            ("/in/source.mkv: Permission denied", "Permission denied"),
            ("", "the program that converts it failed"),
        ] {
            assert_eq!(plain(what), want);
        }
    }

    #[test]
    fn a_song_keeps_its_title_and_its_cover() {
        if !works() {
            return;
        }
        let d = Scratch::new("convert-song");
        let (song, cover) = (d.join("a song.flac"), d.join("cover.png"));
        film(&cover, "-f lavfi -i testsrc=duration=1:size=64x64:rate=1 -frames:v 1");
        let with = format!("{TONE} -i {} -map 0:a -map 1:v -c:v copy -disposition:v attached_pic -metadata title=Low", cover.display());
        film(&song, &with);
        for (to, codec) in [(To::Mp3, "mp3"), (To::M4a, "aac"), (To::Opus, "opus"), (To::Wav, "pcm_s16le")] {
            let (done, prog) = go(&[&song], to);
            assert_eq!((done.made.len(), &done.failed), (1, &vec![]), "{to:?}");
            let new = &done.made[0];
            assert_eq!(new.file_name().unwrap().to_str().unwrap(), format!("a song.{}", to.endings()[0]));
            let p = probe(new);
            assert_eq!(p.sound[0].codec, codec);
            assert!((p.seconds - 1.0).abs() < 0.15, "{to:?} {}", p.seconds);
            assert_eq!(p.cover.is_some(), matches!(to, To::Mp3 | To::M4a), "{to:?}");
            assert_eq!(tag(new, "title"), "Low", "{to:?}");
            assert_eq!(prog.done_bytes.load(Relaxed), std::fs::metadata(&song).unwrap().len());
        }
        // and back out of a format where it belongs to the sound
        let (done, _) = go(&[&d.join("a song.opus")], To::Flac);
        assert_eq!(done.made, [d.join("a song (2).flac")]);
        assert_eq!(tag(&done.made[0], "title"), "Low");
        assert!(names(&d).iter().all(|n| !n.starts_with('.')), "{:?}", names(&d));
    }

    #[test]
    fn a_film_gets_every_format() {
        if !works() {
            return;
        }
        let d = Scratch::new("convert-film");
        let (from, words) = (d.join("film.mkv"), d.join("words.srt"));
        std::fs::write(&words, "1\n00:00:00,100 --> 00:00:00,900\nHello\n").unwrap();
        // (an odd width, which H.264 does not have; and in colors that it seldom has)
        film(&from, &format!("{PICTURE} {TONE} -i {} -c:v ffv1 -pix_fmt yuv444p -c:a flac -c:s srt", words.display()));
        for (to, codec, sound, subtitles) in
            [(To::Mp4, "h264", "aac", "mov_text"), (To::Webm, "vp9", "opus", "webvtt"), (To::Gif, "gif", "", ""), (To::Mp3, "", "mp3", "")]
        {
            let (done, _) = go(&[&from], to);
            assert_eq!((done.made.len(), &done.failed), (1, &vec![]), "{to:?}");
            let p = probe(&done.made[0]);
            let codec_of = |t: Option<&Track>| t.map(|t| t.codec.clone()).unwrap_or_default();
            assert_eq!(codec_of(p.film.as_ref()), codec, "{to:?}");
            assert_eq!(codec_of(p.sound.first()), sound, "{to:?}");
            assert_eq!(codec_of(p.subtitles.first()), subtitles, "{to:?}");
            if to == To::Mp4 {
                assert_eq!(p.film.unwrap().form, "yuv420p");
            }
        }
        // back, with everything taken over, and a moving picture as a film
        let (done, _) = go(&[&d.join("film.mp4")], To::Mkv);
        let p = probe(&done.made[0]);
        assert_eq!((p.film.unwrap().codec, p.subtitles[0].codec.as_str()), ("h264".into(), "subrip"));
        let (done, _) = go(&[&d.join("film.gif")], To::Mp4);
        assert_eq!(done.made, [d.join("film (2).mp4")]);
        assert_eq!(probe(&done.made[0]).film.unwrap().codec, "h264");
    }

    #[test]
    fn one_that_fails_does_not_stop_the_others() {
        use std::os::unix::fs::PermissionsExt;
        if !works() {
            return;
        }
        let d = Scratch::new("convert-some");
        let (bad, own, there) = (d.join("bad.wav"), d.join("own.wav"), d.join("there.mp3"));
        std::fs::write(&bad, "no sound").unwrap();
        std::fs::write(&there, "x").unwrap();
        film(&own, TONE);
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o600)).unwrap();
        let spec = Spec { files: vec![bad.clone(), there.clone(), own.clone()], to: To::Mp3 };
        let prog = Progress::default();
        let done = run(&spec, &prog, Arc::new(Drives));
        assert_eq!(done.made, [d.join("own.mp3")]);
        assert_eq!(std::fs::metadata(&done.made[0]).unwrap().permissions().mode() & 0o777, 0o600);
        let why = "It is damaged, or not what its ending says";
        assert_eq!(done.said(&spec), format!("Converted 1 file to MP3. 1 file already MP3. bad.wav could not be converted: {why}"));
        let log = prog.log.lock().unwrap();
        assert_eq!((log.failures, log.same, log.waiting_now()), (1, 1, 0));
        assert_eq!(names(&d), ["bad.wav", "own.mp3", "own.wav", "there.mp3"]);
    }

    #[test]
    fn cancel_leaves_nothing_behind() {
        if !works() {
            return;
        }
        let d = Scratch::new("convert-cancel");
        let from = d.join("long.mkv");
        film(&from, "-f lavfi -i testsrc2=duration=60:size=1280x720:rate=30 -c:v mpeg4 -q:v 9");
        let spec = Spec { files: vec![from.clone(), from.clone()], to: To::Webm };
        let prog = Progress::default();
        let done = std::thread::scope(|s| {
            let work = s.spawn(|| run(&spec, &prog, Arc::new(Drives)));
            while prog.done_bytes.load(Relaxed) == 0 {
                assert!(!work.is_finished());
                std::thread::sleep(Duration::from_millis(5));
            }
            prog.stop();
            work.join().unwrap()
        });
        assert!(done.stopped && done.made.is_empty() && done.failed.is_empty(), "{done:?}");
        assert_eq!(done.said(&spec), "Stopped converting 2 files to WebM");
        assert_eq!(names(&d), ["long.mkv"]);
    }

    #[test]
    fn documents_go_there_and_back() {
        if !Tool::Office.is_there() {
            println!("SKIPPED: LibreOffice is not installed");
            return;
        }
        let d = Scratch::new("convert-office");
        let (letter, table) = (d.join("a letter.rtf"), d.join("table.csv"));
        std::fs::write(&letter, r"{\rtf1\ansi Dear {\b reader}, it is \u8364? 5.\par Bye\par}").unwrap();
        std::fs::write(&table, "Name;Amount\n\"Long; and high\";3\nÄpfel;4\n").unwrap();
        let mut last = letter;
        for to in [To::Docx, To::Odt, To::Pdf, To::Txt] {
            // (each from the one before, but the text not from the PDF)
            let from = if to == To::Txt { d.join("a letter.odt") } else { last.clone() };
            let (done, _) = go(&[&from], to);
            assert_eq!((done.made.len(), &done.failed), (1, &vec![]), "{to:?}");
            last = done.made[0].clone();
        }
        assert_eq!(
            std::fs::read_to_string(d.join("a letter.txt")).unwrap().trim_start_matches('\u{feff}').trim(),
            "Dear reader, it is € 5.\nBye"
        );
        assert!(std::fs::read(d.join("a letter.pdf")).unwrap().starts_with(b"%PDF"));
        for to in [To::Xlsx, To::Ods, To::Pdf] {
            let (done, _) = go(&[&table], to);
            assert_eq!((done.made.len(), &done.failed), (1, &vec![]), "{to:?}");
        }
        let (done, _) = go(&[&d.join("table.xlsx")], To::Csv);
        assert_eq!(done.made, [d.join("table (2).csv")]);
        assert_eq!(std::fs::read_to_string(&done.made[0]).unwrap(), "Name,Amount\nLong; and high,3\nÄpfel,4\n");
        std::fs::write(d.join("bad.docx"), b"PK\x03\x04 no document").unwrap();
        let (done, _) = go(&[&d.join("bad.docx")], To::Pdf);
        assert_eq!((done.made.len(), &done.failed), (0, &vec![("bad.docx".to_string(), UNREAD.to_string())]));
    }

    /// What reads a stranger's file sees that file alone, can write nowhere else, and has no network.
    #[test]
    fn the_box_has_nothing_of_this_computer() {
        if !works() {
            return;
        }
        let d = Scratch::new("convert-box");
        let (secret, file, out) = (d.join("secret"), d.join("a.bin"), d.join("out"));
        std::fs::write(&secret, "x").unwrap();
        std::fs::write(&file, "it").unwrap();
        std::fs::create_dir(&out).unwrap();
        let does = format!(
            "cat /in/source.bin; ls -A / /in /out /tmp /etc /home /run 2>/dev/null; cat {} && echo READ; echo x >> /in/source.bin && echo \
             WROTE; echo x > /usr/x && echo WROTE; tail -n +3 /proc/net/dev; env; id -u; echo new > /out/new",
            secret.display()
        );
        let source = Source { file: file.clone(), ending: "bin".into() };
        let said = boxed("sh", &source, &out).args(["-c", &does]).env("SECRET", "y").output().unwrap();
        let said = String::from_utf8(said.stdout).unwrap();
        assert!(said.starts_with("it") && said.contains("source.bin"), "{said}");
        for no in ["READ", "WROTE", "SECRET", "secret", "passwd", "machine-id", "wl", "eth", "enp"] {
            assert!(!said.contains(no), "{no}: {said}");
        }
        assert_eq!((std::fs::read(&file).unwrap(), names(&out)), (b"it".to_vec(), vec!["new".to_string()]));
    }
}
