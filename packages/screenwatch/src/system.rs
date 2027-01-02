//! The real world: the note in the runtime folder, the compositor's control socket, logind and the panel through `busctl`, the
//! notices through `notify-send`. Each question has a limit, since this runs while the computer's graphics may hang.

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use yggdrasil_wm::{own::Own, LockState};

use crate::note::{self, Note};
use crate::record::{End, Record};
use crate::watch::{screens, Desk, World};

/// How long a program that is asked something may take.
const ANSWER: Duration = Duration::from_secs(2);
/// A note is a few lines.
const LONGEST: u64 = 16 * 1024;

pub struct System {
    pub run: PathBuf,
    /// the compositor's control socket, from this session's Wayland display
    pub ctl: Option<PathBuf>,
    pub record: Option<PathBuf>,
    /// the notify-send that waits for the notice's answer
    notice: Arc<Mutex<Option<Child>>>,
}

fn clock(id: libc::clockid_t) -> Duration {
    // SAFETY: clock_gettime into a timespec of our own
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(id, &mut t) };
    Duration::new(t.tv_sec.max(0) as u64, t.tv_nsec.clamp(0, 999_999_999) as u32)
}

fn wall() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What a program printed, when it ended well within `ANSWER`.
fn asked(program: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let until = Instant::now() + ANSWER;
    let done = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => break false,
        }
    };
    if !done {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    let mut text = String::new();
    child.stdout.take()?.take(LONGEST).read_to_string(&mut text).ok()?;
    Some(text)
}

/// A time as this computer's clock shows it.
pub fn at(wall: u64, format: &str) -> String {
    let format = std::ffi::CString::new(format).unwrap_or_default();
    // SAFETY: localtime_r into a zeroed tm, strftime into a buffer of the size given
    unsafe {
        let t = wall as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        let mut buf = [0u8; 64];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

pub fn read_note(run: &Path) -> Option<(Note, Duration)> {
    let f = std::fs::File::open(run.join(note::NAME)).ok()?;
    let written = f.metadata().ok()?.modified().ok()?;
    let mut text = String::new();
    f.take(LONGEST).read_to_string(&mut text).ok()?;
    // (the clock was set back since: just written, for all that is known)
    Some((note::parse(&text)?, SystemTime::now().duration_since(written).unwrap_or_default()))
}

/// Whether this process is a compositor of ours that runs.
pub fn compositor_runs(pid: u32) -> bool {
    // (the kernel keeps 15 letters of a program's name)
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|n| n.trim_end() == "yggdrasil-compo")
}

impl System {
    pub fn new() -> Option<System> {
        let var = |k| std::env::var_os(k).filter(|v| !v.is_empty());
        let run = PathBuf::from(var("XDG_RUNTIME_DIR")?);
        let ctl = yggdrasil_wm::Desk::detect().map(|d| d.0.ctl);
        Some(System { run, ctl, record: crate::record::path(), notice: Arc::default() })
    }

    /// The notice at the sign-in after a freeze that nobody saw the end of. False: nobody showed it (the panel, which shows notices,
    /// starts at the same time: it is given a minute).
    pub fn tell_left(&self, r: &Record) -> bool {
        let text = left_words(r, yggdrasil_conf::dates::day_year());
        (0..12).any(|n| {
            if n > 0 {
                std::thread::sleep(Duration::from_secs(5));
            }
            let words = ["-a", "Desktop", "-u", "critical", "-i", "dialog-warning", "Your screen froze", &text];
            asked("notify-send", &words).is_some()
        })
    }
}

/// What the notice after such a freeze says, with the day written as DAY.
fn left_words(r: &Record, day: &str) -> String {
    format!(
        "{} on {}, with no sign of recovery before the session ended. The graphics driver wasn't responding. If this \
         happens again after an update, choose Safe Mode on the login screen (F2) to start the desktop that last worked.",
        screens(&r.screens, "froze", "froze"),
        at(r.since, &format!("{day} at %H:%M"))
    )
}

impl World for System {
    fn now(&self) -> Duration {
        clock(libc::CLOCK_MONOTONIC)
    }

    fn slept(&self) -> Duration {
        clock(libc::CLOCK_BOOTTIME).saturating_sub(clock(libc::CLOCK_MONOTONIC))
    }

    fn wall(&self) -> u64 {
        wall()
    }

    fn boot(&self) -> String {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().into()
    }

    fn note(&self) -> Option<(Note, Duration)> {
        read_note(&self.run)
    }

    fn runs(&self, pid: u32) -> bool {
        compositor_runs(pid)
    }

    fn shown(&self, pid: u32) -> Option<bool> {
        const LOGIN: [&str; 2] = ["org.freedesktop.login1", "/org/freedesktop/login1"];
        const MANAGER: &str = "org.freedesktop.login1.Manager";
        let session = asked("busctl", &["call", LOGIN[0], LOGIN[1], MANAGER, "GetSessionByPID", "u", &pid.to_string()])?;
        let session = session.trim().strip_prefix("o \"")?.strip_suffix('"')?;
        let yes =
            |path: &str, interface: &str, what: &str| match asked("busctl", &["get-property", LOGIN[0], path, interface, what])?.trim() {
                "b true" => Some(true),
                "b false" => Some(false),
                _ => None,
            };
        Some(yes(session, "org.freedesktop.login1.Session", "Active")? && !yes(LOGIN[1], MANAGER, "PreparingForSleep")?)
    }

    fn desk(&self) -> Option<Desk> {
        let own = Own { ctl: self.ctl.clone()? };
        let main = own.ask("main").ok()?.first()?.clone();
        let locked = own.locker()? != LockState::Unlocked;
        let title = |w: yggdrasil_wm::Window| if w.title.is_empty() { w.class } else { w.title };
        let on = |l: &String| !l.split(' ').any(|w| ["disabled", "power=off"].contains(&w));
        let screens = own.ask("outputs").ok()?.iter().filter(|l| on(l)).filter_map(|l| Some(l.split(' ').next()?.into())).collect();
        Some(Desk { main, locked, screens, windows: own.try_windows()?.into_iter().map(title).collect() })
    }

    fn say(&mut self, line: &str) {
        eprintln!("yggdrasil-screenwatch: {line}");
    }

    fn keep(&mut self, r: &Record) {
        let Some(path) = &self.record else { return };
        if let Err(e) = r.save(path) {
            eprintln!("yggdrasil-screenwatch: {} was not written: {e}", path.display());
        }
    }

    fn offer(&mut self, what: &str) {
        let text = format!("{what} frozen because the graphics driver isn't responding. Save your work, then restart your computer.");
        let mut c = Command::new("notify-send");
        c.args(["-t", "0", "-a", "Desktop", "-u", "critical", "-i", "dialog-warning"]);
        c.args(["-A", "restart=Restart...", "-A", "later=Not now", "A screen is frozen", &text]);
        let Ok(mut child) = c.stdin(Stdio::null()).stdout(Stdio::piped()).spawn() else { return };
        let answer = child.stdout.take();
        // (its own for each notice, so an older one's end takes nothing from this one)
        let notice = Arc::new(Mutex::new(Some(child)));
        self.notice = notice.clone();
        // it waits for the answer, for as long as that takes
        std::thread::spawn(move || {
            let mut button = String::new();
            let _ = answer.map(|a| a.take(LONGEST).read_to_string(&mut button));
            let child = lock(&notice).take();
            let answered = child.is_some_and(|mut c| c.wait().is_ok_and(|s| s.success()));
            if answered && button.trim() == "restart" {
                // the panel's own countdown, with its Cancel
                bus("org.yggdrasil.Panel", "/Panel", "Restart");
            }
        });
    }

    /// Only the program that asked may take its question back: notify-send does on SIGINT.
    fn take_back(&mut self) {
        if let Some(c) = &*lock(&self.notice) {
            // SAFETY: a signal to a child of ours that nobody has waited for yet, so the number is still its own
            unsafe { libc::kill(c.id() as i32, libc::SIGINT) };
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A call without arguments on the session bus, to the interface that has the service's name.
fn bus(service: &str, path: &str, method: &str) {
    if asked("busctl", &["--user", "call", service, path, service, method]).is_none() {
        eprintln!("yggdrasil-screenwatch: {service} did not take {method}");
    }
}

/// Waits for a new note, and for the computer to wake from sleep: how long ago that was cannot be asked later.
pub struct Waiter {
    notes: OwnedFd,
    wakes: OwnedFd,
}

impl Waiter {
    pub fn new(run: &Path) -> std::io::Result<Waiter> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(run.as_os_str().as_bytes())?;
        let good = |n: i32| if n < 0 { Err(std::io::Error::last_os_error()) } else { Ok(n) };
        // SAFETY: two new descriptors, owned from here on; a watch on a path of ours; a timer set from a value of ours
        unsafe {
            let notes = OwnedFd::from_raw_fd(good(libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK))?);
            // (the note is written beside its place and moved there)
            good(libc::inotify_add_watch(notes.as_raw_fd(), path.as_ptr(), libc::IN_MOVED_TO | libc::IN_ONLYDIR))?;
            // a timer that never comes, and is called off when the clock is set, as it is on waking
            let wakes = OwnedFd::from_raw_fd(good(libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_CLOEXEC | libc::TFD_NONBLOCK))?);
            let mut never: libc::itimerspec = std::mem::zeroed();
            never.it_value.tv_sec = i32::MAX.into();
            let flags = libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET;
            good(libc::timerfd_settime(wakes.as_raw_fd(), flags, &never, std::ptr::null_mut()))?;
            Ok(Waiter { notes, wakes })
        }
    }

    pub fn wait(&self) {
        loop {
            let one = |f: &OwnedFd| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let mut both = [one(&self.notes), one(&self.wakes)];
            // SAFETY: two pollfds of our own; no limit
            unsafe { libc::poll(both.as_mut_ptr(), 2, -1) };
            if self.drain() {
                return;
            }
        }
    }

    /// Takes what came. True: a note was among it (or more came than was kept), or the clock was set.
    pub fn drain(&self) -> bool {
        let (mut buf, mut look) = ([0u8; 4096], false);
        // SAFETY: reading into a buffer of our own
        let mut read = |f: &OwnedFd| {
            let n = unsafe { libc::read(f.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            usize::try_from(n).map(|n| buf[..n].to_vec()).map_err(|_| std::io::Error::last_os_error())
        };
        while let Ok(got) = read(&self.notes) {
            look |= got.is_empty() || got.len() > 4096 - 512 || got.windows(note::NAME.len()).any(|w| w == note::NAME.as_bytes());
            if got.is_empty() {
                break;
            }
        }
        look | !matches!(read(&self.wakes), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
    }
}

/// `status`: what stands still now, and what was written down last. It asks the compositors of this account that run, also from a
/// text console or over SSH.
pub fn status(run: &Path, record: Option<&Path>) -> String {
    let mut out = String::new();
    let mut ctls: Vec<PathBuf> = std::fs::read_dir(run).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_else(|_| vec![]);
    ctls.retain(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        name.starts_with("yggdrasil-compositor-") && name.ends_with(".ctl") && yggdrasil_wm::sock::ours(p)
    });
    ctls.sort();
    let note = read_note(run).filter(|(n, _)| compositor_runs(n.pid));
    let late: Vec<(&String, Duration)> = note.iter().flat_map(|(n, age)| n.screens.iter().map(move |(s, d)| (s, *d + *age))).collect();
    for (name, d) in &late {
        out += &format!("{name}: no new frame for {} s\n", d.as_secs());
    }
    let (mut listed, mut again) = (0, None);
    for ctl in &ctls {
        match (Own { ctl: ctl.clone() }).ask("outputs") {
            Ok(lines) => {
                for line in &lines {
                    let mut words = line.split(' ');
                    let name = words.next().unwrap_or_default();
                    listed += 1;
                    if !late.iter().any(|(n, _)| *n == name) {
                        out += &format!("{name}: no known problems\n");
                    } else if again.is_none() {
                        // (one that shows a copy goes dark with the screen it copies, not by itself)
                        again = Some(words.find_map(|w| w.strip_prefix("copies=")).unwrap_or(name).to_string());
                    }
                }
            }
            Err(_) => out += "The desktop isn't responding, so the state of its screens isn't known.\n",
        }
    }
    if ctls.is_empty() {
        out += "No desktop is running.\n";
    } else if listed == 0 && late.is_empty() && !out.contains("isn't responding") {
        out += "It doesn't list any screens.\n";
    }
    if let Some(name) = again {
        out += &format!(
            "To set the screen up again without closing any apps, run `yggdrasil-compositor ctl power {name} off`, and a minute later \
             the same with `on`. Everything on the desktop might freeze for half a minute in the meantime.\n"
        );
    }
    if !late.is_empty() {
        out += "A frozen screen might keep showing what was on it, even while the session is locked. Turn the monitor off.\n\
                `systemctl reboot` restarts your computer. Anything you haven't saved will be lost.\n";
    }
    if let Some(r) = record.and_then(Record::load) {
        let how = match r.end {
            End::Open if r.told => "it wasn't seen recovering",
            End::Open => "it hasn't been seen recovering so far",
            End::Back => "it recovered",
            End::Unknown => "it isn't known how it ended",
        };
        let day = "%Y-%m-%d %H:%M:%S";
        out += &format!(
            "Last time: {} at {}, last seen frozen at {}; {how}.\n",
            screens(&r.screens, "froze", "froze"),
            at(r.since, day),
            at(r.last, day)
        );
        if r.asked > 0 && !r.windows.is_empty() {
            out += &format!("Open at {}: {}.\n", at(r.asked, day), r.windows.join(", "));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_hangs_is_no_answer() {
        assert_eq!(asked("echo", &["yes"]).as_deref(), Some("yes\n"));
        assert_eq!(asked("false", &[]), None);
        assert_eq!(asked("/no/such/program", &[]), None);
        let start = Instant::now();
        assert_eq!(asked("sleep", &["60"]), None);
        assert!(start.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn the_notice_writes_the_day_as_the_region_does() {
        // (noon, so the day is the same in nearly every time zone)
        let r = Record { since: 1_798_718_400, ..Record::default() };
        assert!(left_words(&r, "%-d %b %Y").contains(" on 31 Dec 2026 at "), "{}", left_words(&r, "%-d %b %Y"));
        assert!(left_words(&r, "%b %-d, %Y").contains(" on Dec 31, 2026 at "));
    }

    #[test]
    fn a_new_note_wakes_and_other_files_do_not() {
        let dir = std::env::temp_dir().join(format!("ygg-screenwatch-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = Waiter::new(&dir).unwrap();
        let put = |name: &str| {
            std::fs::write(dir.join("new"), "x").unwrap();
            std::fs::rename(dir.join("new"), dir.join(name)).unwrap();
        };
        put("other");
        assert!(!w.drain());
        put(note::NAME);
        assert!(w.drain() && !w.drain());
        put(note::NAME);
        w.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
