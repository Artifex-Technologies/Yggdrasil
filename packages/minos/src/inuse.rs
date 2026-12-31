//! Which programs use a file, a folder or a drive (YGG-61): what every process of the person has open, stands in or runs from, as
//! /proc tells it. Nothing on the drive itself is asked, so one that does not answer holds nothing up.
//!
//! Only one's own processes can be looked into; Linux does not show what those of the system and of other accounts have open.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A process: its number, which is given again after it, and when it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// A program that uses it: the processes of one name that belong to one window's program, or have none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub window: Option<Win>,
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
}

/// One process of /proc.
struct One {
    proc: Proc,
    parent: u32,
    name: String,
    how: Vec<How>,
}

/// Whose end would take the session with it, or something every program needs.
const DESKTOP: [&str; 9] = ["yggdrasil-", "systemd", "(sd-pam)", "dbus-", "Xwayland", "pipewire", "wireplumber", "xdg-", "gvfs"];

/// How long a program that is ended has to do so by itself.
const GRACE: Duration = Duration::from_secs(3);

/// A path as /proc has it, if it is one of these or in one; that of a deleted file still counts, and says so at its end.
fn inside(path: PathBuf, of: &[PathBuf]) -> Option<PathBuf> {
    let gone = path.to_str().and_then(|t| t.strip_suffix(" (deleted)")).map(PathBuf::from);
    [Some(path), gone].into_iter().flatten().find(|p| of.iter().any(|t| p.starts_with(t)))
}

/// The files mapped into a process's memory, and whether each is run: it can have closed them, and holds them all the same.
fn mapped(maps: &str) -> impl Iterator<Item = (PathBuf, bool)> + '_ {
    maps.lines().filter_map(|l| {
        // address, rights, offset, device, inode; then the path, which can have spaces in it
        let path = &l[l.find('/')?..];
        Some((PathBuf::from(path), l.split_whitespace().nth(1)?.contains('x')))
    })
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
    let whole = whole.and_then(|w| Some(w.file_name()?.to_string_lossy().into_owned())).filter(|w| w.starts_with(name));
    Some((whole.unwrap_or_else(|| name.into()), parent, started))
}

fn uses(proc: &Path, of: &[PathBuf]) -> Vec<How> {
    let mut how: Vec<How> = vec![];
    let mut add = |h: How| {
        if !how.contains(&h) {
            how.push(h);
        }
    };
    let link = |name: &str| std::fs::read_link(proc.join(name)).ok().and_then(|p| inside(p, of));
    link("exe").map(How::Runs).map(&mut add);
    link("cwd").map(How::In).map(&mut add);
    link("root").map(How::In).map(&mut add);
    for f in std::fs::read_dir(proc.join("fd")).into_iter().flatten().flatten() {
        std::fs::read_link(f.path()).ok().and_then(|p| inside(p, of)).map(How::Open).map(&mut add);
    }
    let maps = std::fs::read(proc.join("maps")).unwrap_or_default();
    for (path, run) in mapped(&String::from_utf8_lossy(&maps)) {
        if let Some(p) = inside(path, of) {
            add(if run { How::Runs(p) } else { How::Open(p) });
        }
    }
    // a file that is run is open as well: once is enough
    let run: Vec<PathBuf> = how.iter().filter_map(|h| if let How::Runs(p) = h { Some(p.clone()) } else { None }).collect();
    how.retain(|h| !matches!(h, How::Open(p) if run.contains(p)));
    how
}

/// Every program of the person that uses one of `of`, or something in it. Blocks for as long as it takes to look through the
/// processes (some tens of milliseconds).
pub fn look(of: &[PathBuf], windows: &[Win]) -> Found {
    // as /proc has them, without links in between
    let of: Vec<PathBuf> = of.iter().map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())).collect();
    let mut all: Vec<One> = vec![];
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
        if let Some((name, parent, started)) = stat(&p.path()) {
            all.push(One { proc: Proc { pid, started }, parent, name, how: uses(&p.path(), &of) });
        }
    }
    let image = |d: std::fs::DirEntry| std::fs::read_to_string(d.path().join("loop/backing_file")).ok();
    let images: Vec<PathBuf> =
        std::fs::read_dir("/sys/block").into_iter().flatten().flatten().filter_map(image).map(|f| f.trim_end().into()).collect();
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    Found { users: gathered(all, windows, std::process::id()), others: others(&of, images, &mounts) }
}

/// What keeps a drive busy without being a program.
fn others(of: &[PathBuf], images: Vec<PathBuf>, mountinfo: &str) -> Vec<String> {
    let images = images.into_iter().filter_map(|i| inside(i, of)).map(|i| format!("The disk image {} on it is open", name_of(&i)));
    let mounted = mountinfo.lines().filter_map(|l| Some(PathBuf::from(crate::places::unescape_mount(l.split(' ').nth(4)?))));
    let mounted = mounted.filter(|m| of.iter().any(|t| m.starts_with(t) && m != t));
    images.chain(mounted.map(|m| format!("Something else is mounted in its folder {}", name_of(&m)))).collect()
}

pub fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn gathered(all: Vec<One>, windows: &[Win], me: u32) -> Vec<User> {
    let parent = |pid: u32| all.iter().find(|o| o.proc.pid == pid).map(|o| o.parent);
    // a process and those it was started by, up to the first
    let line = |pid: u32| std::iter::successors(Some(pid), |p| parent(*p).filter(|q| *q > 1 && q != p)).take(64);
    let above: Vec<u32> = line(me).collect();
    let mut users: Vec<User> = vec![];
    for o in all.iter().filter(|o| !o.how.is_empty()) {
        let owner = line(o.proc.pid).find(|p| windows.iter().any(|w| w.pid == *p));
        let window = owner.and_then(|p| windows.iter().find(|w| w.pid == p)).cloned();
        // the window's own program by its name in the menu, one that runs in it by its own
        let main = owner.and_then(|p| all.iter().find(|a| a.proc.pid == p)).is_some_and(|a| a.name == o.name);
        let app = window.as_ref().map(|w| yggdrasil_conf::apps::app_name(&w.app).unwrap_or_else(|| w.app.clone()));
        let name = match app.filter(|a| !a.is_empty()) {
            Some(app) if main => app,
            Some(app) => format!("{} in {app}", o.name),
            None => o.name.clone(),
        };
        let own = above.contains(&o.proc.pid);
        // (what has a window is a program of ours like any other: the player, the picture viewer)
        let can_end = !own && (window.is_some() || !DESKTOP.iter().any(|d| o.name.starts_with(d)));
        let at = users.iter().position(|u| u.name == name && u.window == window && u.can_end == can_end);
        let u = match at {
            Some(i) => &mut users[i],
            None => {
                users.push(User { name, window, procs: vec![], how: vec![], can_end });
                users.last_mut().unwrap()
            }
        };
        u.procs.push(o.proc);
        for h in &o.how {
            if !u.how.contains(h) {
                u.how.push(h.clone());
            }
        }
    }
    users.sort_by_key(|u| (u.window.is_none(), u.name.to_lowercase()));
    users
}

impl User {
    /// What it does with it, in a line: "Has report.odt and 3 more files open".
    pub fn does(&self) -> String {
        let of = |f: fn(&How) -> Option<&PathBuf>| self.how.iter().filter_map(f).map(|p| name_of(p)).collect::<Vec<_>>();
        let open = of(|h| if let How::Open(p) = h { Some(p) } else { None });
        let stands = of(|h| if let How::In(p) = h { Some(p) } else { None });
        let runs = of(|h| if let How::Runs(p) = h { Some(p) } else { None });
        let mut says = vec![];
        match &open[..] {
            [] => {}
            [one] => says.push(format!("Has {one} open")),
            [one, rest @ ..] => says.push(format!("Has {one} and {} more open", rest.len())),
        }
        says.extend(stands.first().map(|d| format!("Is in the folder {d}")));
        says.extend(runs.first().map(|r| format!("Runs {r}")));
        says.join(". ")
    }
}

/// Ends these: asked first, as a shutdown asks, and by force if they are still there after `GRACE`. Blocks until they are gone, or
/// says why one is not.
pub fn end(procs: &[Proc]) -> Result<(), String> {
    let of = |p: &Proc| handle(p).map(|h| (p.pid, h));
    let held: Vec<(u32, OwnedFd)> = procs.iter().filter_map(of).collect();
    // (a shell takes only the hang-up)
    for signal in [libc::SIGTERM, libc::SIGHUP] {
        held.iter().for_each(|(_, h)| tell(h, signal));
    }
    let gone = |within: Duration| {
        let until = Instant::now() + within;
        held.iter().all(|(_, h)| ended(h, until.saturating_duration_since(Instant::now())))
    };
    if gone(GRACE) {
        return Ok(());
    }
    held.iter().for_each(|(_, h)| tell(h, libc::SIGKILL));
    if gone(GRACE) {
        return Ok(());
    }
    Err("it does not end; it may be waiting for a drive that does not answer".into())
}

/// A handle on exactly this process; None: it has ended, and another one may have its number.
fn handle(p: &Proc) -> Option<OwnedFd> {
    // SAFETY: a system call with a number and no flags; what it returns is a descriptor of ours, or -1
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, p.pid as libc::pid_t, 0) };
    // SAFETY: as above, nobody else has it
    let fd = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) })?;
    // looked at after the handle was there: from here on it is this one for good
    let now = stat(&Path::new("/proc").join(p.pid.to_string()))?;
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
        assert_eq!(found.users.len(), 1, "one program");
        assert!(found.users[0].can_end && found.others.is_empty());
        assert_eq!(found.users[0].does(), "Has a b.txt open. Is in the folder my photos");
        assert_eq!(pids(&look(&[dir.join("stick/a b.txt")], &[])), [reads.id()]);
        // a file that was deleted meanwhile still keeps the drive
        std::fs::remove_file(dir.join("stick/a b.txt")).unwrap();
        let found = look(&[dir.join("stick")], &[]);
        assert_eq!(pids(&found), both);
        // ended, but for one whose number is another process's by now
        let procs = &found.users[0].procs;
        let other: Vec<Proc> = procs.iter().map(|p| Proc { started: p.started + 1, ..*p }).collect();
        end(&other).unwrap();
        assert!(reads.try_wait().unwrap().is_none());
        // (its parent takes note of the end elsewhere: a process nobody waited for is ended all the same)
        end(procs).unwrap();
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
        let (_, _, started) = stat(&Path::new("/proc").join(c.id().to_string())).unwrap();
        end(&[Proc { pid: c.id(), started }]).unwrap();
        c.wait().unwrap();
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
        ];
        let users = gathered(all, &windows, 50);
        let short: Vec<(&str, usize, bool, bool)> =
            users.iter().map(|u| (u.name.as_str(), u.procs.len(), u.window.is_some(), u.can_end)).collect();
        assert_eq!(
            short,
            [
                ("bash in term", 1, true, true),
                ("org.example.Editor", 2, true, true),
                ("player", 1, true, true),
                ("bash", 1, false, false),
                ("minos", 1, false, false),
                ("rclone", 1, false, true),
                ("yggdrasil-panel", 1, false, false),
            ]
        );
        assert_eq!(users[1].does(), "Has a and 1 more open");
    }

    #[test]
    fn what_is_not_a_program_is_named_too() {
        let info = "25 1 8:2 / / rw - ext4 /dev/sda2 rw\n50 25 8:33 / /media/My\\040Stick rw - ext4 /dev/sdb1 rw\n\
                    51 50 7:0 / /media/My\\040Stick/iso ro - iso9660 /dev/loop0 ro\n";
        let said = others(&["/media/My Stick".into()], vec!["/media/My Stick/a.iso".into(), "/home/b.iso".into()], info);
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
        let of = ["/m".into()];
        let m: Vec<_> = mapped(maps).filter_map(|(p, run)| Some((inside(p, &of)?, run))).collect();
        assert_eq!(m.len(), 2);
        assert_eq!(m[0], ("/m/lib one.so".into(), true));
    }
}
