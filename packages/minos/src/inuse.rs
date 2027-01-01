//! Which programs use a file, a folder or a drive (YGG-61): what every process of the person has open, stands in or runs from, as
//! /proc tells it. Nothing is asked of a drive that may not answer.
//!
//! Only one's own processes can be looked into; Linux does not show what those of the system and of other accounts have open.

use crate::places::{self, Mount};
use std::collections::{BTreeSet, HashMap};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A process: its number, which is given again after it, and when it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Proc {
    pub pid: u32,
    started: u64,
}

/// What it does with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    Open(PathBuf),
    /// It is its working folder, as a terminal's.
    In(PathBuf),
    Runs(PathBuf),
}

/// A window, as the compositor lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win {
    pub id: String,
    pub pid: u32,
    pub app: String,
    pub title: String,
}

/// A program that uses it, with the helpers of its own name that it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    /// The first of its processes, also when only a helper uses it: what tells this program from another one of the same name.
    pub first: Proc,
    /// The windows of the program, or of the one that it runs in. Which of several it is about is not known.
    pub windows: Vec<Win>,
    /// Those that use it.
    pub procs: Vec<Proc>,
    pub how: Vec<How>,
    /// Minos may end it: not Minos itself, what it runs in, or a part of the desktop.
    pub can_end: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub users: Vec<User>,
    /// What else keeps a drive busy: a disk image of it that is open, something mounted in one of its folders.
    pub others: Vec<String>,
    /// The person's own programs that Linux does not let anybody look into.
    pub closed: Vec<String>,
}

/// One process of /proc.
struct One {
    proc: Proc,
    parent: u32,
    name: String,
    how: Vec<How>,
}

/// Whose end would take the session with it, or something many programs need.
const DESKTOP: [&str; 15] = [
    "yggdrasil-",
    "heimdall",
    "systemd",
    "(sd-pam)",
    "dbus-",
    "Xwayland",
    "pipewire",
    "wireplumber",
    "xdg-",
    "gvfs",
    "fusermount",
    "at-spi",
    "gnome-keyring",
    "gpg-agent",
    "scdaemon",
];

/// How long a program that is ended has to do so by itself.
const GRACE: Duration = Duration::from_secs(3);

const GONE: &str = " (deleted)";

/// What is asked about.
struct Target {
    /// Without links, as /proc has it.
    path: PathBuf,
    /// Where it is for a program with another view of the drives (`elsewhere`): the file system's number, and the place on it.
    at: Option<(String, PathBuf)>,
    /// A single file: what it was before another one took its name is not it. (In a folder or on a drive deleted files count too:
    /// they keep the drive.)
    single: bool,
}

impl Target {
    fn new(p: &Path, own: &[Mount]) -> Self {
        let path = places::without_links(p);
        let single = !places::may_stall(&path) && path.is_file();
        Target { at: place(own, &path), path, single }
    }

    fn has(&self, whole: &Path, p: &Path) -> bool {
        if self.single {
            p == whole
        } else {
            p.starts_with(whole)
        }
    }
}

/// The file system that has `p`, by its number, and where on it `p` is.
fn place(mounts: &[Mount], p: &Path) -> Option<(String, PathBuf)> {
    let m = mounts.iter().filter(|m| p.starts_with(&m.point)).max_by_key(|m| m.point.as_os_str().len())?;
    Some((m.dev.to_string(), m.root.join(p.strip_prefix(&m.point).ok()?)))
}

/// A path as /proc has it, if it is one of these or in one: by its name here. `elsewhere` are the mounts of a program that has a
/// view of its own (a sandbox, a container): there the same name can be another file, and this file has another name.
fn inside(path: &Path, of: &[Target], elsewhere: Option<&[Mount]>) -> Option<PathBuf> {
    let gone = path.as_os_str().as_bytes().strip_suffix(GONE.as_bytes()).map(|b| PathBuf::from(std::ffi::OsString::from_vec(b.into())));
    of.iter().find_map(|t| {
        let is = |p: &Path| match elsewhere {
            None => t.has(&t.path, p).then(|| p.to_path_buf()),
            Some(mounts) => {
                let ((dev, place), (own, whole)) = (place(mounts, p)?, t.at.as_ref()?);
                let there = dev == *own && t.has(whole, &place);
                there.then(|| place.strip_prefix(whole).ok().filter(|r| *r != Path::new("")).map_or(t.path.clone(), |r| t.path.join(r)))
            }
        };
        is(path).or_else(|| gone.as_deref().filter(|_| !t.single).and_then(is))
    })
}

/// The files mapped into a process's memory, and whether each is run: it can have closed them, and holds them all the same.
fn mapped(maps: &str) -> BTreeSet<(&str, bool)> {
    let file = |l| -> Option<(&str, bool)> {
        let l: &str = l;
        // address, rights, offset, device, inode; then the path, which can have spaces in it
        Some((&l[l.find('/')?..], l.split_whitespace().nth(1)?.contains('x')))
    };
    maps.lines().filter_map(file).collect()
}

/// Name, parent and start of a process.
fn stat(proc: &Path) -> Option<(String, u32, u64)> {
    let text = std::fs::read(proc.join("stat")).ok()?;
    let text = String::from_utf8_lossy(&text);
    // the name is in brackets, and can have any of these in it
    let (name, rest) = text.split_once('(')?.1.rsplit_once(')')?;
    let mut rest = rest.split_whitespace().skip(1);
    let (parent, started) = (rest.next()?.parse().ok()?, rest.nth(17)?.parse().ok()?);
    // the kernel keeps 15 bytes of it
    let whole = (name.len() >= 15).then(|| std::fs::read_link(proc.join("exe")).ok()).flatten();
    let whole = whole.and_then(|w| Some(w.file_name()?.to_string_lossy().into_owned()));
    // (an update replaced the program meanwhile)
    let whole = whole.map(|w| w.strip_suffix(GONE).map_or(w.clone(), Into::into)).filter(|w| w.starts_with(name));
    Some((whole.unwrap_or_else(|| name.into()), parent, started))
}

/// What a process does with one of `of`. None: it cannot be looked into.
fn uses(proc: &Path, of: &[Target], elsewhere: Option<&[Mount]>) -> Option<Vec<How>> {
    let mut how: Vec<How> = vec![];
    let mut add = |h: How| {
        if !how.contains(&h) {
            how.push(h);
        }
    };
    let cwd = match std::fs::read_link(proc.join("cwd")) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return None,
        r => r.ok(),
    };
    let exe = std::fs::read_link(proc.join("exe")).ok();
    exe.and_then(|p| inside(&p, of, elsewhere)).map(How::Runs).map(&mut add);
    cwd.and_then(|p| inside(&p, of, elsewhere)).map(How::In).map(&mut add);
    // (that of a sandbox is a place in the sandbox, not here)
    let root = std::fs::read_link(proc.join("root")).ok().filter(|_| elsewhere.is_none());
    root.and_then(|p| inside(&p, of, None)).map(How::In).map(&mut add);
    for f in std::fs::read_dir(proc.join("fd")).into_iter().flatten().flatten() {
        // (pipes and sockets have names without a /)
        let file = std::fs::read_link(f.path()).ok().filter(|p| p.is_absolute());
        file.and_then(|p| inside(&p, of, elsewhere)).map(How::Open).map(&mut add);
    }
    let maps = std::fs::read(proc.join("maps")).unwrap_or_default();
    for (path, run) in mapped(&String::from_utf8_lossy(&maps)) {
        if let Some(p) = inside(Path::new(path), of, elsewhere) {
            add(if run { How::Runs(p) } else { How::Open(p) });
        }
    }
    // a file that is run is open as well: once is enough
    let run: Vec<PathBuf> = how.iter().filter_map(|h| if let How::Runs(p) = h { Some(p.clone()) } else { None }).collect();
    how.retain(|h| !matches!(h, How::Open(p) if run.contains(p)));
    Some(how)
}

/// A field of /proc/PID/status, which can be read also of those that cannot be looked into.
fn status(proc: &Path, field: &str) -> Option<String> {
    let text = std::fs::read(proc.join("status")).ok()?;
    let text = String::from_utf8_lossy(&text);
    text.lines().find_map(|l| Some(l.strip_prefix(field)?.strip_prefix(':')?.split_whitespace().next()?.to_string()))
}

/// Every program of the person that uses one of `of`, or something in it. Blocks for as long as it takes to look through the
/// processes (some tens of milliseconds).
pub fn look(of: &[PathBuf], windows: &[Win]) -> Found {
    let table = |p: &Path| std::fs::read(p.join("mountinfo")).map(|t| String::from_utf8_lossy(&t).into_owned()).unwrap_or_default();
    let me = Path::new("/proc/self");
    let own = table(me);
    let own: Vec<Mount> = places::mounts(&own).collect();
    let of: Vec<Target> = of.iter().map(|p| Target::new(p, &own)).collect();
    let view = |p: &Path| std::fs::read_link(p.join("ns/mnt")).ok();
    let here = view(me);
    // SAFETY: only returns a number
    let uid = unsafe { libc::getuid() }.to_string();
    let mut views: HashMap<PathBuf, String> = HashMap::new();
    let (mut all, mut closed): (Vec<One>, BTreeSet<String>) = Default::default();
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
        let p = p.path();
        let Some((name, parent, started)) = stat(&p) else { continue };
        let other = view(&p).filter(|v| here.as_ref().is_some_and(|h| h != v));
        let mounts: Option<Vec<Mount>> = other.map(|v| places::mounts(views.entry(v).or_insert_with(|| table(&p))).collect());
        let how = uses(&p, &of, mounts.as_deref());
        if how.is_none() && status(&p, "Uid").is_some_and(|u| u == uid) && !DESKTOP.iter().any(|d| name.starts_with(d)) {
            closed.insert(name.clone());
        }
        all.push(One { proc: Proc { pid, started }, parent, name, how: how.unwrap_or_default() });
    }
    let image = |d: std::fs::DirEntry| {
        let mut name = std::fs::read(d.path().join("loop/backing_file")).ok()?;
        name.pop_if(|b| *b == b'\n');
        Some(PathBuf::from(std::ffi::OsString::from_vec(name)))
    };
    let images: Vec<PathBuf> = std::fs::read_dir("/sys/block").into_iter().flatten().flatten().filter_map(image).collect();
    let others = others(&of, &images, &places::mountinfo());
    Found { users: gathered(&all, windows, std::process::id()), others, closed: closed.into_iter().collect() }
}

/// What keeps a drive busy without being a program.
fn others(of: &[Target], images: &[PathBuf], mountinfo: &str) -> Vec<String> {
    let images = images.iter().filter_map(|i| inside(i, of, None)).map(|i| format!("The disk image {} on it is open", name_of(&i)));
    let mounted = places::mounts(mountinfo).map(|m| m.point).filter(|m| of.iter().any(|t| m.starts_with(&t.path) && *m != t.path));
    images.chain(mounted.map(|m| format!("Something else is mounted in its folder {}", name_of(&m)))).collect()
}

pub fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn gathered(all: &[One], windows: &[Win], me: u32) -> Vec<User> {
    let by: HashMap<u32, &One> = all.iter().map(|o| (o.proc.pid, o)).collect();
    // a process and those it was started by, up to the first
    let line = |pid: u32| std::iter::successors(by.get(&pid).copied(), |o| by.get(&o.parent).copied().filter(|p| p.proc.pid > 1)).take(64);
    let above: Vec<u32> = line(me).map(|o| o.proc.pid).collect();
    let mut users: Vec<User> = vec![];
    for o in all.iter().filter(|o| !o.how.is_empty()) {
        let owner = line(o.proc.pid).find(|a| windows.iter().any(|w| w.pid == a.proc.pid));
        let windows: Vec<Win> = windows.iter().filter(|w| owner.is_some_and(|a| a.proc.pid == w.pid)).cloned().collect();
        // the window's own program by its name in the menu, one that runs in it by its own
        let main = owner.filter(|a| a.name == o.name);
        let app = windows.first().map(|w| yggdrasil_conf::apps::app_name(&w.app).unwrap_or_else(|| w.app.clone()));
        let name = match app.filter(|a| !a.is_empty()) {
            Some(app) if main.is_some() => app,
            Some(app) => format!("{} in {app}", o.name),
            None => o.name.clone(),
        };
        // two programs of the same name are two, unless one started the other
        let first = main.or_else(|| line(o.proc.pid).take_while(|a| a.name == o.name).last()).unwrap_or(o).proc;
        // (what has a window of its own is a program like any other, also one of ours: the player, the picture viewer)
        let part = main.is_none() && DESKTOP.iter().any(|d| o.name.starts_with(d));
        let can_end = !part && !above.contains(&o.proc.pid);
        let at = users.iter().position(|u| u.first == first && u.can_end == can_end).unwrap_or_else(|| {
            users.push(User { name, first, windows, procs: vec![], how: vec![], can_end });
            users.len() - 1
        });
        let u = &mut users[at];
        u.procs.push(o.proc);
        for h in &o.how {
            if !u.how.contains(h) {
                u.how.push(h.clone());
            }
        }
    }
    users.sort_by_key(|u| (u.windows.is_empty(), u.name.to_lowercase(), u.first.pid));
    users
}

impl User {
    /// What it does with it, in a line: "Has report.odt and 3 more open".
    pub fn does(&self) -> String {
        let some = |f: fn(&How) -> Option<&PathBuf>| {
            let all: Vec<&PathBuf> = self.how.iter().filter_map(f).collect();
            let more = if all.len() > 1 { format!(" and {} more", all.len() - 1) } else { String::new() };
            all.first().map(|p| name_of(p) + &more)
        };
        let open = some(|h| if let How::Open(p) = h { Some(p) } else { None }).map(|f| format!("Has {f} open"));
        let stands = some(|h| if let How::In(p) = h { Some(p) } else { None }).map(|f| format!("Working in the folder {f}"));
        let runs = some(|h| if let How::Runs(p) = h { Some(p) } else { None }).map(|f| format!("Running {f}"));
        [open, stands, runs].into_iter().flatten().collect::<Vec<_>>().join(". ")
    }

    /// All of it, a line each.
    pub fn all(&self) -> String {
        const MOST: usize = 12;
        let line = |h: &How| match h {
            How::Open(p) => format!("Open: {}", p.display()),
            How::In(p) => format!("In the folder: {}", p.display()),
            How::Runs(p) => format!("Running: {}", p.display()),
        };
        let more = (self.how.len() > MOST).then(|| format!("and {} more", self.how.len() - MOST));
        self.how.iter().take(MOST).map(line).chain(more).collect::<Vec<_>>().join("\n")
    }
}

/// Ends these: asked first, as a shutdown asks, and by force if they are still there after a while. Blocks until they are gone,
/// or says that one is not.
pub fn end(procs: &[Proc]) -> Result<(), String> {
    let held: Vec<(PathBuf, OwnedFd)> = procs.iter().filter_map(|p| Some((folder_of(p), handle(p)?))).collect();
    let gone = |within: Duration| {
        let until = Instant::now() + within;
        held.iter().all(|(_, h)| ended(h, until.saturating_duration_since(Instant::now())))
    };
    for (at, h) in &held {
        // a shell takes no notice of the first one, only of the hang-up. To others that is no request to finish what they are at:
        // many end at once from it.
        tell(h, if ignores(at, libc::SIGTERM) { libc::SIGHUP } else { libc::SIGTERM });
    }
    if gone(GRACE) {
        return Ok(());
    }
    for (signal, wait) in [(libc::SIGHUP, GRACE / 3), (libc::SIGKILL, GRACE)] {
        held.iter().for_each(|(_, h)| tell(h, signal));
        if gone(wait) {
            return Ok(());
        }
    }
    Err("it won't end. It might be waiting for a drive that isn't responding".into())
}

fn folder_of(p: &Proc) -> PathBuf {
    Path::new("/proc").join(p.pid.to_string())
}

fn ignores(proc: &Path, signal: i32) -> bool {
    let set = status(proc, "SigIgn").and_then(|s| u64::from_str_radix(&s, 16).ok());
    set.is_some_and(|s| s & (1 << (signal - 1)) != 0)
}

/// A handle on exactly this process; None: it has ended, and another one may have its number.
fn handle(p: &Proc) -> Option<OwnedFd> {
    // SAFETY: a system call with a number and no flags; what it returns is a descriptor of ours, or -1
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, p.pid as libc::pid_t, 0) };
    // SAFETY: as above, nobody else has it
    let fd = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) })?;
    // looked at after the handle was there: from here on it is this one for good
    let now = stat(&folder_of(p))?;
    (now.2 == p.started).then_some(fd)
}

fn tell(h: &OwnedFd, signal: i32) {
    // SAFETY: a signal to the process behind our own handle; no information goes with it
    unsafe { libc::syscall(libc::SYS_pidfd_send_signal, h.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) };
}

/// Whether the process ends within this time (its handle can be read then).
fn ended(h: &OwnedFd, within: Duration) -> bool {
    let mut p = libc::pollfd { fd: h.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one pollfd, for the length of the call
    unsafe { libc::poll(&mut p, 1, within.as_millis() as i32) == 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn scratch(name: &str) -> crate::scratch::Scratch {
        crate::scratch::Scratch::new(name)
    }

    fn drive(p: &str) -> Target {
        Target { path: p.into(), at: None, single: false }
    }

    fn one(pid: u32, parent: u32, name: &str, how: &[&str]) -> One {
        let how = how.iter().map(|f| How::Open(f.into())).collect();
        One { proc: Proc { pid, started: 1 }, parent, name: name.into(), how }
    }

    #[test]
    fn programs_are_found_by_what_they_have_open() {
        let d = scratch("in-use");
        let dir = std::fs::canonicalize(&*d).unwrap();
        std::fs::create_dir_all(dir.join("stick/my photos")).unwrap();
        std::fs::create_dir_all(dir.join("stick 2")).unwrap();
        std::fs::write(dir.join("stick/a b.txt"), "x").unwrap();
        std::fs::write(dir.join("stick 2/c.txt"), "x").unwrap();
        let open = |f: &str| Stdio::from(std::fs::File::open(dir.join(f)).unwrap());
        let sleep = |stdin: Stdio, cwd: &str| Command::new("sleep").arg("60").stdin(stdin).current_dir(dir.join(cwd)).spawn().unwrap();
        let mut reads = sleep(open("stick/a b.txt"), "");
        let mut stands = sleep(Stdio::null(), "stick/my photos");
        let mut beside = sleep(open("stick 2/c.txt"), "stick 2");
        let pids = |f: &Found| {
            let mut p: Vec<u32> = f.users.iter().flat_map(|u| &u.procs).map(|p| p.pid).collect();
            p.sort();
            p
        };
        let mut both = [reads.id(), stands.id()];
        both.sort();
        // (a child is this program until it is the other one: it has the files already)
        let until = Instant::now() + Duration::from_secs(10);
        let found = loop {
            let f = look(&[dir.join("stick")], &[]);
            if f.users.iter().all(|u| u.name == "sleep") && !f.users.is_empty() || Instant::now() > until {
                break f;
            }
        };
        assert_eq!(pids(&found), both, "{found:?}");
        assert_eq!(found.users.len(), 2, "two of the same name that have nothing to do with each other");
        assert!(found.users.iter().all(|u| u.can_end && u.procs.len() == 1) && found.others.is_empty());
        let mut does: Vec<String> = found.users.iter().map(User::does).collect();
        does.sort();
        assert_eq!(does, ["Has a b.txt open", "Working in the folder my photos"]);
        assert_eq!(pids(&look(&[dir.join("stick/a b.txt")], &[])), [reads.id()]);
        // a file that was deleted meanwhile still keeps the drive, but another one that got its name is not in use
        std::fs::remove_file(dir.join("stick/a b.txt")).unwrap();
        std::fs::write(dir.join("stick/a b.txt"), "new").unwrap();
        assert!(pids(&look(&[dir.join("stick/a b.txt")], &[])).is_empty());
        let found = look(&[dir.join("stick")], &[]);
        assert_eq!(pids(&found), both);
        // ended, but for one whose number is another process's by now
        let procs: Vec<Proc> = found.users.iter().flat_map(|u| u.procs.clone()).collect();
        let other: Vec<Proc> = procs.iter().map(|p| Proc { started: p.started + 1, ..*p }).collect();
        end(&other).unwrap();
        assert!(reads.try_wait().unwrap().is_none());
        // (its parent takes note of the end elsewhere: a process nobody waited for is ended all the same)
        end(&procs).unwrap();
        reads.wait().unwrap();
        stands.wait().unwrap();
        assert!(beside.try_wait().unwrap().is_none());
        beside.kill().unwrap();
        beside.wait().unwrap();
        assert_eq!(look(&[dir.join("stick")], &[]), Found::default());
    }

    #[test]
    fn one_that_does_not_listen_is_ended_by_force() {
        let d = scratch("in-use-deaf");
        let mut c = Command::new("sh")
            .args(["-c", "trap '' TERM HUP; echo ready; while :; do sleep 0.1; done"])
            .current_dir(&*d)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(c.stdout.take().unwrap()), &mut line).unwrap();
        let started = started_of(c.id());
        end(&[Proc { pid: c.id(), started }]).unwrap();
        c.wait().unwrap();
    }

    fn started_of(pid: u32) -> u64 {
        stat(&Path::new("/proc").join(pid.to_string())).unwrap().2
    }

    /// A program that finishes its file when it is asked to end gets the time for it: the hang-up, which it knows nothing of,
    /// would cut it off.
    #[test]
    fn one_that_finishes_its_file_is_let() {
        let d = scratch("in-use-writes");
        let script = "trap 'sleep 0.7; echo whole > film; exit' TERM; echo ready; while :; do sleep 0.05; done";
        // (interactive shells take no notice of the first signal and end by the hang-up, without the wait)
        for (script, most) in [(script, 3000), ("trap '' TERM; echo ready; while :; do sleep 0.05; done", 1500)] {
            let mut c = Command::new("sh").args(["-c", script]).current_dir(&*d).stdout(Stdio::piped()).spawn().unwrap();
            let mut line = String::new();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(c.stdout.take().unwrap()), &mut line).unwrap();
            let t = Instant::now();
            end(&[Proc { pid: c.id(), started: started_of(c.id()) }]).unwrap();
            assert!(t.elapsed() < Duration::from_millis(most), "{:?}", t.elapsed());
            c.wait().unwrap();
        }
        assert_eq!(std::fs::read_to_string(d.join("film")).unwrap(), "whole\n");
    }

    /// A program in a sandbox or container has names of its own for the files (here as `mount --bind` and bubblewrap make them).
    #[test]
    fn a_sandbox_has_names_of_its_own() {
        let own = "25 1 0:30 /@ / rw - btrfs /dev/sda2 rw\n26 25 0:30 /@home /home rw - btrfs /dev/sda2 rw\n\
                   27 25 0:35 / /tmp rw - tmpfs tmpfs rw\n50 25 8:33 / /media/DATA rw - ext4 /dev/sdb1 rw\n";
        let theirs = "90 80 0:77 / / rw - tmpfs tmpfs rw\n91 90 8:33 /films/a.mkv /in/source.mkv ro - ext4 /dev/sdb1 rw\n\
                      92 90 0:30 /@home/u/Music /music rw - btrfs /dev/sda2 rw\n93 90 0:78 / /tmp rw - tmpfs tmpfs rw\n";
        let (own, theirs): (Vec<Mount>, Vec<Mount>) = (places::mounts(own).collect(), places::mounts(theirs).collect());
        let target = |p: &str, single| [Target { path: p.into(), at: place(&own, Path::new(p)), single }];
        let is = |there: &str, of: &str, single| inside(Path::new(there), &target(of, single), Some(&theirs));
        assert_eq!(is("/in/source.mkv", "/media/DATA", false), Some("/media/DATA/films/a.mkv".into()));
        assert_eq!(is("/in/source.mkv", "/media/DATA/films/a.mkv", true), Some("/media/DATA/films/a.mkv".into()));
        assert_eq!(is("/in/source.mkv", "/media/DATA/films/b.mkv", true), None);
        assert_eq!(is("/music/x.ogg (deleted)", "/home/u", false), Some("/home/u/Music/x.ogg (deleted)".into()));
        for (there, of) in [("/tmp/x", "/tmp"), ("/home/u/x", "/home/u"), ("/usr/lib/libc.so", "/usr")] {
            assert_eq!(is(there, of, false), None, "{there} is another one there");
        }
    }

    #[test]
    fn a_sandboxed_program_is_found() {
        let d = scratch("in-use-sandbox");
        std::fs::write(d.join("film"), "x").unwrap();
        let mut c = Command::new("bwrap");
        c.args([
            "--unshare-user",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib64",
            "--symlink",
            "usr/bin",
            "/bin",
            "--ro-bind",
        ]);
        c.arg(d.join("film")).args(["/in/source", "/usr/bin/sh", "-c", "exec 3< /in/source; echo ready; exec sleep 60"]);
        let Ok(mut c) = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return eprintln!("SKIPPED: no bwrap") };
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(c.stdout.take().unwrap()), &mut line).unwrap();
        if line != "ready\n" {
            c.wait().unwrap();
            return eprintln!("SKIPPED: bwrap cannot make a sandbox here");
        }
        let found = look(&[d.join("film")], &[]);
        let sees = found.users.iter().find(|u| u.how.iter().any(|h| matches!(h, How::Open(p) if p.ends_with("film"))));
        c.kill().unwrap();
        c.wait().unwrap();
        end(&sees.unwrap_or_else(|| panic!("{found:?}")).procs).unwrap();
    }

    #[test]
    fn programs_have_the_names_people_know() {
        let win = |id: &str, pid, app: &str| Win { id: id.into(), pid, app: app.into(), title: "T".into() };
        let windows = [win("1", 10, "org.example.Editor"), win("2", 20, "term"), win("3", 20, "term"), win("4", 41, "player")];
        let all = vec![
            one(10, 5, "editor", &[]),
            one(11, 10, "editor", &["/m/a"]),
            one(12, 11, "editor", &["/m/a", "/m/b"]),
            one(20, 5, "term", &[]),
            one(21, 20, "bash", &["/m/a"]),
            one(30, 5, "rclone", &["/m/c"]),
            one(40, 5, "yggdrasil-panel", &["/m/c"]),
            one(41, 5, "yggdrasil-player", &["/m/film"]),
            one(50, 49, "minos", &["/m/c"]),
            one(49, 5, "bash", &["/m/c"]),
            // started from a terminal, it is a part of the desktop all the same
            one(60, 21, "yggdrasil-dock", &["/m/c"]),
            one(70, 5, "python3", &["/m/c"]),
            one(71, 5, "python3", &["/m/d"]),
            one(72, 71, "python3", &["/m/d"]),
        ];
        let users = gathered(&all, &windows, 50);
        let short: Vec<(&str, usize, usize, bool)> =
            users.iter().map(|u| (u.name.as_str(), u.procs.len(), u.windows.len(), u.can_end)).collect();
        assert_eq!(
            short,
            [
                ("bash in term", 1, 2, true),
                ("org.example.Editor", 2, 1, true),
                ("player", 1, 1, true),
                ("yggdrasil-dock in term", 1, 2, false),
                ("bash", 1, 0, false),
                ("minos", 1, 0, false),
                ("python3", 1, 0, true),
                ("python3", 2, 0, true),
                ("rclone", 1, 0, true),
                ("yggdrasil-panel", 1, 0, false),
            ]
        );
        assert_eq!(users[1].does(), "Has a and 1 more open");
    }

    #[test]
    fn what_is_not_a_program_is_named_too() {
        let info = "25 1 8:2 / / rw - ext4 /dev/sda2 rw\n50 25 8:33 / /media/My\\040Stick rw - ext4 /dev/sdb1 rw\n\
                    51 50 7:0 / /media/My\\040Stick/iso ro - iso9660 /dev/loop0 ro\n";
        let said = others(&[drive("/media/My Stick")], &["/media/My Stick/a.iso".into(), "/home/b.iso".into()], info);
        assert_eq!(said, ["The disk image a.iso on it is open", "Something else is mounted in its folder iso"]);
    }

    /// How long a look takes, on the computer it is run on: `cargo test --lib -- --ignored --nocapture how_long`
    #[test]
    #[ignore = "a measurement"]
    fn how_long_a_look_takes() {
        let processes = std::fs::read_dir("/proc").unwrap().flatten().filter(|p| p.file_name().to_string_lossy().parse::<u32>().is_ok());
        println!("{} processes", processes.count());
        for _ in 0..5 {
            let t = Instant::now();
            look(&["/no/such/drive".into()], &[]);
            println!("{:?}", t.elapsed());
        }
    }

    #[test]
    fn mapped_files_count() {
        let maps = "7f00-7f01 r-xp 00000000 08:21 12   /m/lib one.so\n7f02-7f03 r--p 00000000 08:21 13   /m/doc.pdf (deleted)\n\
                    7ffd-7ffe rw-p 00000000 00:00 0    [stack]\n";
        let of = [drive("/m")];
        let m: Vec<_> = mapped(maps).into_iter().filter_map(|(p, run)| Some((inside(Path::new(p), &of, None)?, run))).collect();
        assert_eq!(m, [("/m/doc.pdf (deleted)".into(), false), ("/m/lib one.so".into(), true)]);
    }
}
