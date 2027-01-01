//! Reading a picture: the viewer opens the file and starts itself once more (`--read`), and that process is locked in (seal.rs) and has
//! the file and an empty piece of memory to write to. What it writes is looked at with care: it comes from what may be anybody's.

use crate::decode::{self, Made, Pixels};
use crate::seal;
use std::ffi::CStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The argument with which the program is the process that reads; the room for pixels, in bytes, follows it.
pub const READ: &str = "--read";
/// A file that is larger is not read.
const LARGEST_FILE: u64 = 1 << 30;
/// What there may be of pixels at most; less on a computer with less memory.
const LARGEST: u64 = 1 << 30;
/// Room for the description behind the pixels.
const TOLD: u64 = 16 << 20;
/// How long a picture is waited for.
const LONGEST: Duration = Duration::from_secs(60);

/// A picture that was read.
pub struct Picture {
    pub made: Made,
    memory: std::sync::Arc<Memory>,
}

/// What the other process wrote; nothing can change it any more.
struct Memory {
    at: *const u8,
    len: usize,
}

// (it is only read)
unsafe impl Send for Memory {}
unsafe impl Sync for Memory {}

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.at as *mut _, self.len) };
    }
}

impl Memory {
    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

/// Some of a picture's pixels, whether or not the picture is still shown.
pub struct Shared {
    memory: std::sync::Arc<Memory>,
    at: usize,
    pub w: u32,
    pub h: u32,
}

impl Shared {
    pub fn pixels(&self) -> &[u8] {
        &self.memory.bytes()[self.at..][..self.w as usize * self.h as usize * 4]
    }
}

impl Picture {
    pub fn pixels(&self, p: &Pixels) -> &[u8] {
        &self.memory.bytes()[p.at as usize..][..p.w as usize * p.h as usize * 4]
    }

    /// The same for another thread: they stay there as long as it has them.
    pub fn shared(&self, p: &Pixels) -> Shared {
        Shared { memory: self.memory.clone(), at: p.at as usize, w: p.w, h: p.h }
    }

    /// How much memory it holds.
    pub fn weight(&self) -> usize {
        self.memory.len
    }

    fn of(out: &File) -> Result<Picture, String> {
        let len = out.metadata().map_err(|e| e.to_string())?.len() as usize;
        let seals = libc::F_SEAL_SEAL | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE;
        if len <= 8 || unsafe { libc::fcntl(out.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
            return Err(NOTHING.into());
        }
        let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, out.as_raw_fd(), 0) };
        if at == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let memory = Memory { at: at as *const u8, len };
        let made = told(memory.bytes()).ok_or(NOTHING)?;
        Ok(Picture { made, memory: memory.into() })
    }
}

const NOTHING: &str = "the program that reads it gave no picture back";

/// The description at the end of BYTES, when all of the pixels that it names are there.
fn told(bytes: &[u8]) -> Option<Made> {
    let (rest, n) = bytes.split_last_chunk::<8>()?;
    let n = usize::try_from(u64::from_le_bytes(*n)).ok()?;
    let (pixels, json) = rest.split_at_checked(rest.len().checked_sub(n)?)?;
    let made: Made = serde_json::from_slice(json).ok()?;
    let there = |p: &Pixels| {
        let size = (p.w as u64).checked_mul(p.h as u64)?.checked_mul(4)?;
        Some(size > 0 && p.at.checked_add(size)? <= pixels.len() as u64)
    };
    let all = made.levels.iter().chain(made.frames.iter().map(|f| &f.pixels));
    let whole = made.w > 0 && made.h > 0 && made.levels.is_empty() != made.frames.is_empty();
    (whole && all.map(there).all(|t| t == Some(true))).then_some(made)
}

/// The memory of this computer, in bytes.
fn memory() -> u64 {
    let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
    pages.max(0) as u64 * size.max(0) as u64
}

/// Reads the picture at PATH with the program EXE, which knows `--read`. STOP ends it early. Err: why there is none, in words that go
/// behind the file's name.
pub fn read(exe: &Path, path: &Path, stop: &AtomicBool) -> Result<Picture, String> {
    let file = File::open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "it is not there any more".to_string(),
        std::io::ErrorKind::PermissionDenied => "you have no permission to read it".into(),
        _ => e.to_string(),
    })?;
    let about = file.metadata().map_err(|e| e.to_string())?;
    // (a pipe or a device could keep the reader waiting for good)
    if !about.is_file() {
        return Err("it is no file".into());
    }
    if about.len() > LARGEST_FILE {
        return Err("the file is larger than 1 GB".into());
    }
    let name: &CStr = c"picture";
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let out = unsafe { File::from_raw_fd(fd) };
    let room = LARGEST.min(memory() / 4);
    let mut child = Command::new(exe)
        .args([READ, &room.to_string()])
        .env_clear()
        .stdin(file)
        .stdout(out.try_clone().map_err(|e| e.to_string())?)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("the program that reads it does not start: {e}"))?;
    let began = std::time::Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if stop.load(Ordering::Relaxed) || began.elapsed() > LONGEST => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it takes too long".into());
            }
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    };
    if status.success() {
        return Picture::of(&out);
    }
    // (one line of our own words, or nothing when the lock ended it)
    let mut why = String::new();
    let _ = child.stderr.take().map(|e| e.take(300).read_to_string(&mut why));
    let why: String = why.lines().next().unwrap_or_default().chars().filter(|c| !c.is_control()).collect();
    Err(if why.is_empty() { "it is damaged, or not what it says it is".into() } else { why })
}

/// The font files for the text in a drawing: a plain one, a bold one, and one whose letters all have one width.
fn fonts() -> Vec<Vec<u8>> {
    let files = yggdrasil_ui::fonts::fc_files(&["sans-serif", "sans-serif:bold", "monospace"]);
    files.into_iter().flatten().filter_map(|f| std::fs::read(f).ok()).collect()
}

/// The program as the process that reads: the picture is its standard input. It never comes back.
pub fn main(room: Option<&str>) -> ! {
    let quit = |why: &str| -> ! {
        eprintln!("{why}");
        std::process::exit(1)
    };
    // a panic's own words are of no use to the person
    std::panic::set_hook(Box::new(|_| ()));
    let Some(room) = room.and_then(|r| r.parse::<u64>().ok()) else { quit("no room") };
    // the bytes are only moved here; what has to be opened for a drawing is opened before the lock too
    let mut data = vec![];
    if let Err(e) = std::io::stdin().lock().take(LARGEST_FILE).read_to_end(&mut data) {
        quit(&e.to_string());
    }
    let fonts = if decode::may_have_text(&data) { fonts() } else { vec![] };
    if let Err(e) = seal::lock_in(room.saturating_add(TOLD)) {
        quit(&format!("the program that reads it could not be locked in: {e}"));
    }
    if let Some(code) = std::env::args().nth(3).filter(|_| cfg!(debug_assertions)) {
        misbehave(&code);
    }
    let mut out = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(1) });
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode::decode(&data, fonts, room, &mut *out)));
    match done {
        Ok(Ok(())) => {
            let _ = out.flush();
            std::process::exit(0)
        }
        Ok(Err(why)) => quit(&why),
        Err(_) => quit("it is damaged"),
    }
}

/// For the tests of the lock, in a debug build alone: what a picture could try that has taken this process over.
fn misbehave(what: &str) {
    let ok = match what {
        "open" => File::open("/etc/passwd").is_ok(),
        "write" => std::fs::write("/tmp/yggdrasil-pictures-was-here", "x").is_ok(),
        "run" => Command::new("/usr/bin/true").status().is_ok(),
        "net" => std::net::TcpStream::connect("127.0.0.1:9").is_ok(),
        "socket" => std::os::unix::net::UnixDatagram::unbound().is_ok(),
        "thread" => std::thread::Builder::new().spawn(|| ()).is_ok(),
        "code" => unsafe {
            let both = libc::PROT_WRITE | libc::PROT_EXEC;
            libc::mmap(std::ptr::null_mut(), 4096, both, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) != libc::MAP_FAILED
        },
        "signal" => unsafe { libc::kill(libc::getppid(), 0) == 0 },
        _ => true,
    };
    eprintln!("went on: {what} {ok}");
    std::process::exit(3)
}

/// A picture that is being read on a thread of its own; dropped, the reading ends.
pub struct Reading {
    pub path: PathBuf,
    stop: Arc<AtomicBool>,
    rx: std::sync::mpsc::Receiver<Result<Picture, String>>,
}

impl Reading {
    /// DONE is called when the picture is there.
    pub fn start(exe: PathBuf, path: PathBuf, done: impl FnOnce() + Send + 'static) -> Reading {
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (p, s) = (path.clone(), stop.clone());
        std::thread::spawn(move || {
            let _ = tx.send(read(&exe, &p, &s));
            done();
        });
        Reading { path, stop, rx }
    }

    pub fn done(&self) -> Option<Result<Picture, String>> {
        self.rx.try_recv().ok()
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(made: &str, pixels: usize) -> Vec<u8> {
        let mut b = vec![7; pixels];
        b.extend(made.as_bytes());
        b.extend((made.len() as u64).to_le_bytes());
        b
    }

    #[test]
    fn what_comes_back_is_not_trusted() {
        let one = |at: u64, w: u64, h: u64| {
            format!(r#"{{"w":2,"h":2,"format":"PNG","levels":[{{"at":{at},"w":{w},"h":{h}}}],"frames":[],"cut":false,"clear":false}}"#)
        };
        assert!(told(&written(&one(0, 2, 2), 16)).is_some());
        for (at, w, h) in [(1, 2, 2), (0, 2, 3), (0, 0, 2), (u64::MAX, 2, 2), (0, 4_294_967_295, 4_294_967_295)] {
            assert!(told(&written(&one(at, w, h), 16)).is_none(), "{at} {w} {h}");
        }
        assert!(told(&written(&one(0, 2, 2).replace("\"levels\":[{", "\"levels\":[],\"x\":[{"), 16)).is_none(), "no pixels at all");
        assert!(told(b"").is_none() && told(&[255; 40]).is_none() && told(&[0; 8]).is_none());
    }
}
