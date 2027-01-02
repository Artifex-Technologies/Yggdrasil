//! The window with Proton Drive in it: the drive off, slow to answer (YGG-108), going away and coming back (YGG-535).

use super::*;
use std::ffi::{CStr, OsStr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;

/// A file saved in ~/ProtonDrive while the drive is off is on this computer only: it was called "Only in Proton Drive" and "Syncing".
#[test]
fn a_file_in_the_folder_of_a_drive_that_is_off_has_no_mark() {
    let st = State::default();
    let e = Entry {
        name: "no such file here.txt".into(),
        path: dirs::home_dir().unwrap().join("ProtonDrive/no such file here.txt"),
        is_dir: false,
        size: 6,
        modified: None,
        created: None,
        hidden: false,
        usage: None,
        tags: vec![],
    };
    assert!(st.drive_status, "the marks are on");
    assert_eq!(drive_avail(&st, &e), None);
}

/// Whether a call goes by the last link of its path.
enum Last {
    Followed,
    Itself,
    /// Itself when this argument has AT_SYMLINK_NOFOLLOW in it.
    ByFlags(usize),
}
use Last::*;

/// The calls that ask about a path: their number and name, for each path the arguments with the folder it counts from and with the
/// path, and the last link.
type Call = (libc::c_long, &'static str, &'static [(Option<usize>, usize)], Last);
const CALLS: &[Call] = &[
    (libc::SYS_openat, "open", &[(Some(0), 1)], Followed),
    (libc::SYS_newfstatat, "stat", &[(Some(0), 1)], ByFlags(3)),
    (libc::SYS_statx, "stat", &[(Some(0), 1)], ByFlags(2)),
    (libc::SYS_faccessat, "access", &[(Some(0), 1)], Followed),
    (libc::SYS_faccessat2, "access", &[(Some(0), 1)], Followed),
    (libc::SYS_readlinkat, "readlink", &[(Some(0), 1)], Itself),
    (libc::SYS_statfs, "statfs", &[(None, 0)], Followed),
    (libc::SYS_getxattr, "attribute", &[(None, 0)], Followed),
    (libc::SYS_lgetxattr, "attribute", &[(None, 0)], Itself),
    (libc::SYS_setxattr, "attribute", &[(None, 0)], Followed),
    (libc::SYS_lsetxattr, "attribute", &[(None, 0)], Itself),
    (libc::SYS_removexattr, "attribute", &[(None, 0)], Followed),
    (libc::SYS_lremovexattr, "attribute", &[(None, 0)], Itself),
    (libc::SYS_inotify_add_watch, "watch", &[(None, 1)], Followed),
    (libc::SYS_chdir, "chdir", &[(None, 0)], Followed),
    (libc::SYS_mkdirat, "mkdir", &[(Some(0), 1)], Itself),
    (libc::SYS_unlinkat, "unlink", &[(Some(0), 1)], Itself),
    (libc::SYS_renameat2, "rename", &[(Some(0), 1), (Some(2), 3)], Itself),
    // the older ones, which only this processor has
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_open, "open", &[(None, 0)], Followed),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_stat, "stat", &[(None, 0)], Followed),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_lstat, "stat", &[(None, 0)], Itself),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_access, "access", &[(None, 0)], Followed),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_readlink, "readlink", &[(None, 0)], Itself),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_mkdir, "mkdir", &[(None, 0)], Itself),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_rmdir, "rmdir", &[(None, 0)], Itself),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_unlink, "unlink", &[(None, 0)], Itself),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_rename, "rename", &[(None, 0), (None, 1)], Itself),
    #[cfg(target_arch = "x86_64")]
    (libc::SYS_renameat, "rename", &[(Some(0), 1), (Some(2), 3)], Itself),
];

/// How long the drive takes for every answer while it is slow.
const ANSWERS_AFTER: Duration = Duration::from_secs(5);

/// A drive that is slow to answer. The kernel stands in for it: a filter (seccomp) hands every call of the window's thread, and of
/// the threads it starts, that asks about a path to a thread of the test. It keeps those the drive would have to answer waiting,
/// and notes the ones of the window's thread. So none is missed, in a library neither.
struct SlowDrive {
    at: PathBuf,
    /// The test's folder: the mount tables with the drive in them, and a file `slow` for the stand-in programs.
    dir: PathBuf,
    window: u32,
    quick: AtomicBool,
    /// Not mounted: its folder is an ordinary one.
    off: AtomicBool,
    /// What the window's thread asked of the drive.
    asked: Mutex<Vec<String>>,
}

impl SlowDrive {
    /// None where the kernel does not let the test do this.
    fn mount(at: PathBuf, dir: PathBuf) -> Option<Arc<SlowDrive>> {
        let n = CALLS.len();
        // SAFETY: BPF_STMT and BPF_JUMP only put their arguments together
        let op = |code, k| unsafe { libc::BPF_STMT(code, k) };
        let mut prog = vec![op((libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16, 0)];
        let is = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
        prog.extend(CALLS.iter().enumerate().map(|(i, c)| unsafe { libc::BPF_JUMP(is, c.0 as u32, (n - i) as u8, 0) }));
        prog.push(op((libc::BPF_RET | libc::BPF_K) as u16, libc::SECCOMP_RET_ALLOW));
        prog.push(op((libc::BPF_RET | libc::BPF_K) as u16, libc::SECCOMP_RET_USER_NOTIF));
        let filter = libc::sock_fprog { len: prog.len() as u16, filter: prog.as_mut_ptr() };
        // SAFETY: gettid has no arguments
        let window = unsafe { libc::gettid() } as u32;
        let drive = SlowDrive { at, dir, window, quick: true.into(), off: false.into(), asked: Default::default() };
        drive.mounted(true);
        let drive = Arc::new(drive);
        // started before the filter is set, so its own calls are not held up
        let (tx, rx) = channel::<OwnedFd>();
        let d = drive.clone();
        std::thread::spawn(move || rx.recv().map(|kernel| d.answer(kernel)));
        // SAFETY: the filter outlives the call; it holds for this thread and those it starts, so for this test's process only
        let fd = unsafe {
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
            libc::syscall(libc::SYS_seccomp, libc::SECCOMP_SET_MODE_FILTER, libc::SECCOMP_FILTER_FLAG_NEW_LISTENER, &filter)
        };
        if fd < 0 {
            return None;
        }
        // SAFETY: the descriptor is new and nobody else's
        tx.send(unsafe { OwnedFd::from_raw_fd(fd as i32) }).ok()?;
        Some(drive)
    }

    fn mounted(&self, on: bool) {
        self.off.store(!on, Relaxed);
        let at = self.at.display();
        let (mounts, info) = match on {
            true => (format!("proton: {at} fuse.rclone rw 0 0\n"), format!("40 25 0:45 / {at} rw - fuse.rclone proton: rw\n")),
            false => Default::default(),
        };
        std::fs::write(self.dir.join("mounts"), format!("/dev/sda2 / ext4 rw 0 0\n{mounts}")).unwrap();
        std::fs::write(self.dir.join("mountinfo"), format!("25 1 8:2 / / rw - ext4 /dev/sda2 rw\n{info}")).unwrap();
    }

    fn slow(&self, on: bool) {
        self.quick.store(!on, Relaxed);
        let flag = self.dir.join("slow");
        let _ = if on { std::fs::write(flag, "") } else { std::fs::remove_file(flag) };
    }

    fn answer(&self, kernel: OwnedFd) {
        let fd = kernel.as_raw_fd();
        let go_on = |id: u64| {
            let mut a = libc::seccomp_notif_resp { id, val: 0, error: 0, flags: libc::SECCOMP_USER_NOTIF_FLAG_CONTINUE as u32 };
            // SAFETY: the kernel reads this struct; who asked may be gone by now, which is all the same
            unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_SEND, &mut a) };
        };
        let mut held: Vec<(Instant, u64)> = vec![];
        loop {
            let quick = self.quick.load(Relaxed);
            held.retain(|(due, id)| {
                let waits = !quick && Instant::now() < *due;
                if !waits {
                    go_on(*id);
                }
                waits
            });
            let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: as their manual pages have it: one pollfd, and a struct of zeros for the kernel to fill in
            let mut q: libc::seccomp_notif = unsafe { std::mem::zeroed() };
            if unsafe { libc::poll(&mut p, 1, 10) } < 1 || unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_RECV, &mut q) } != 0 {
                continue;
            }
            // the threads' memory is this one's too; a program that is just being started is none of them
            let ours = Path::new("/proc/self/task").join(q.pid.to_string()).exists();
            let (_, name, paths, last) = CALLS.iter().find(|c| c.0 as i32 == q.data.nr).unwrap();
            let paths: Vec<PathBuf> = paths.iter().filter(|_| ours).filter_map(|(from, p)| path_of(&q, *from, *p)).collect();
            let table = match paths.first().and_then(|p| p.to_str()) {
                Some("/proc/mounts") => Some("mounts"),
                Some("/proc/self/mountinfo") => Some("mountinfo"),
                _ => None,
            };
            if let Some(f) = table.and_then(|t| std::fs::File::open(self.dir.join(t)).ok()) {
                let mut add = libc::seccomp_notif_addfd {
                    id: q.id,
                    flags: libc::SECCOMP_ADDFD_FLAG_SEND as u32,
                    srcfd: f.as_raw_fd() as u32,
                    newfd: 0,
                    newfd_flags: libc::O_CLOEXEC as u32,
                };
                // SAFETY: as above
                unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_ADDFD, &mut add) };
                continue;
            }
            let itself = match last {
                Itself => true,
                Followed => false,
                ByFlags(i) => q.data.args[*i] & libc::AT_SYMLINK_NOFOLLOW as u64 != 0,
            };
            // whether the drive's own folder is a link the kernel knows without the drive
            let slow = |p: &&PathBuf| self.answers(p, itself) && !(*name == "readlink" && **p == self.at);
            let Some(path) = paths.iter().find(slow) else {
                go_on(q.id);
                continue;
            };
            if q.pid == self.window {
                self.asked.lock().unwrap().push(format!("{name} {}", path.strip_prefix(&self.at).unwrap_or(path).display()));
            }
            held.push((Instant::now() + ANSWERS_AFTER, q.id));
        }
    }

    /// Whether it is the drive that has the answer about this path.
    fn answers(&self, p: &Path, itself: bool) -> bool {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let own = match (p.parent(), p.file_name()) {
            (Some(dir), Some(name)) => real(dir).join(name),
            _ => p.to_path_buf(),
        };
        !self.off.load(Relaxed) && (own.starts_with(&self.at) || (!itself && real(&own).starts_with(&self.at)))
    }

    /// rclone's control socket. It takes a question at once and answers when the drive does: the upload of one.txt was refused.
    fn listen(self: &Arc<Self>, at: &Path) {
        use std::io::{Read, Write};
        let (drive, socket) = (self.clone(), std::os::unix::net::UnixListener::bind(at).unwrap());
        std::thread::spawn(move || {
            for mut s in socket.incoming().flatten() {
                let drive = drive.clone();
                std::thread::spawn(move || {
                    let _ = s.read(&mut [0; 1024]);
                    let asked = Instant::now();
                    while !drive.quick.load(Relaxed) && asked.elapsed() < ANSWERS_AFTER {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n{\"queue\":[{\"id\":1,\"name\":\"one.txt\",\"tries\":2}]}");
                });
            }
        });
    }
}

/// The path in argument `path` of a call, counted from the folder open as argument `from`.
fn path_of(q: &libc::seccomp_notif, from: Option<usize>, path: usize) -> Option<PathBuf> {
    let text = q.data.args[path] as *const libc::c_char;
    if text.is_null() {
        return None;
    }
    // SAFETY: the thread that asks is one of this process and stands still until it is answered
    let p = Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(text) }.to_bytes()));
    let folder = match from.map(|i| q.data.args[i] as i32) {
        Some(fd) if fd != libc::AT_FDCWD => std::fs::read_link(format!("/proc/self/fd/{fd}")).ok()?,
        _ => std::env::current_dir().ok()?,
    };
    Some(folder.join(p))
}

/// Minos's window with the drive in it.
struct Window {
    app: App,
    ctx: egui::Context,
    drive: Arc<SlowDrive>,
    since: Instant,
    /// The words in it and where they are, as it was drawn last.
    words: Vec<(String, Rect)>,
    faults: Vec<String>,
}

impl Window {
    /// Less than the drive takes, and than rclone's control socket is waited for (3 s); enough for a computer that has other work.
    const PATIENCE: Duration = Duration::from_millis(2500);

    /// A window nothing was drawn in yet, its fonts read.
    fn look() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        ctx
    }

    /// Draws it a few times, as it is while somebody looks at it.
    fn draw(&mut self, events: Vec<egui::Event>) {
        fn read(s: &egui::Shape, words: &mut Vec<(String, Rect)>) {
            match s {
                egui::Shape::Text(t) => words.push((t.galley.text().into(), t.visual_bounding_rect())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| read(s, words)),
                _ => {}
            }
        }
        let mut events = Some(events);
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 760.0))),
                time: Some(self.since.elapsed().as_secs_f64()),
                events: events.take().unwrap_or_default(),
                ..Default::default()
            };
            let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(&mut self.app, ui, &mut eframe::Frame::_new_kittest()));
            out.textures_delta.clear();
            self.words.clear();
            out.shapes.iter().for_each(|s| read(&s.shape, &mut self.words));
        }
    }

    fn act(&mut self, actions: Vec<Action>) {
        self.app.apply(&self.ctx, actions);
        self.draw(vec![]);
    }

    fn says(&self, words: &str) -> bool {
        self.words.iter().any(|(w, _)| w.contains(words))
    }

    /// Where a file's or folder's name is in the list.
    fn row(&self, p: &Path) -> egui::Pos2 {
        self.ctx.data(|d| d.get_temp::<Rect>(egui::Id::unique(("minos-name-rect", p.to_path_buf())))).unwrap().center()
    }

    fn click(&mut self, at: egui::Pos2, with: egui::PointerButton) {
        self.draw(vec![egui::Event::PointerMoved(at), button(at, with, true), button(at, with, false)]);
    }

    fn tab(&self) -> &TabView {
        &self.app.panes[0].tabs[self.app.panes[0].active]
    }

    /// The list is in, with these names.
    fn lists(&self, names: &[&str]) -> bool {
        let t = self.tab();
        t.pending.is_none() && t.entries.iter().filter(|e| !e.hidden).map(|e| e.name.as_str()).eq(names.iter().copied())
    }

    /// Does `act` while the drive is slow, which the window must not wait for. Then the drive is quick until `came` is so: what was
    /// asked for is there.
    fn step(&mut self, what: &str, act: impl FnOnce(&mut Window), came: impl Fn(&Window) -> bool) {
        self.drive.slow(true);
        let t = Instant::now();
        act(self);
        self.took(what, t.elapsed());
        self.drive.slow(false);
        let t = Instant::now();
        self.draw(vec![]);
        while !came(self) {
            if t.elapsed() > Duration::from_secs(20) {
                let words: Vec<&str> = self.words.iter().map(|(w, _)| w.as_str()).collect();
                self.faults.push(format!("{what}: it does not come. {:?}. The window says: {}", self.app.status, words.join(" | ")));
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            self.draw(vec![]);
        }
        let asked = std::mem::take(&mut *self.drive.asked.lock().unwrap());
        if !asked.is_empty() {
            self.faults.push(format!("{what}: the window's thread asked the drive: {}", asked.join(", ")));
        }
    }

    fn took(&mut self, what: &str, time: Duration) {
        eprintln!("{what}: {} ms", time.as_millis());
        if time > Self::PATIENCE {
            self.faults.push(format!("{what}: the window waited {} ms", time.as_millis()));
        }
    }
}

fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() }
}

fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

/// YGG-108: the first window took far longer than usual to show while the line to Proton Drive was bad.
#[test]
fn a_drive_that_is_slow_to_answer_does_not_hold_up_the_window() {
    if let Some(d) = std::env::var_os("MINOS_SLOW_DRIVE") {
        return with_a_slow_drive(Path::new(&d));
    }
    // in a process of its own: its home and its programs are made up, and the filter stays on a thread for good
    let d = std::env::temp_dir().join(format!("minos-slow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for dir in ["home", "run", "tmp", "bin"] {
        std::fs::create_dir_all(d.join(dir)).unwrap();
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["slow_tests::a_drive_that_is_slow_to_answer_does_not_hold_up_the_window", "--exact", "--nocapture", "--test-threads=1"])
        .env_clear()
        .env("MINOS_SLOW_DRIVE", &d)
        .envs([("HOME", "home"), ("XDG_RUNTIME_DIR", "run"), ("TMPDIR", "tmp"), ("PATH", "bin")].map(|(k, v)| (k, d.join(v))))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    eprintln!("{said}");
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
}

/// The home with the drive in it, and the programs Minos starts.
fn made_up(d: &Path, home: &Path) {
    let at = home.join("ProtonDrive");
    for dir in ["ProtonDrive/letters/old", "ProtonDrive/photos", "Documents", ".config/rclone", ".config/minos", ".local/share/Trash/files"]
    {
        std::fs::create_dir_all(home.join(dir)).unwrap();
    }
    for (f, text) in [
        ("ProtonDrive/one.txt", "words\n"),
        ("ProtonDrive/start.sh", "#!/bin/sh\n"),
        ("ProtonDrive/two.txt", "words\n"),
        ("ProtonDrive/letters/three.txt", "words\n"),
        ("ProtonDrive/letters/two.txt", "other words\n"),
        ("ProtonDrive/letters/old/box.zip", "not really one\n"),
        ("Documents/four.txt", "words\n"),
        (".config/rclone/rclone.conf", "[proton]\ntype = protondrive\n"),
    ] {
        std::fs::write(home.join(f), text).unwrap();
    }
    image::RgbaImage::new(8, 8).save(at.join("photos/a.png")).unwrap();
    std::os::unix::fs::symlink(at.join("letters"), home.join("Letters")).unwrap();
    std::os::unix::fs::symlink(home.join(".local/share/Trash/files"), at.join("letters/old/bin")).unwrap();
    let runs = |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    runs(&at.join("start.sh"));
    let tab = |p: &str| SavedTab { path: home.join(p), pinned: false };
    let st = State {
        tabs: ["ProtonDrive", "ProtonDrive/letters", "ProtonDrive/photos", "Letters", "ProtonDrive/letters/old", "Documents"]
            .map(tab)
            .to_vec(),
        favorites: vec![at.join("letters"), home.join("Letters"), home.join("Documents")],
        preview: true,
        ..Default::default()
    };
    st.save_to(&home.join(".config/minos/state.json")).unwrap();
    let disk = r#"{"blockdevices":[{"name":"sda","type":"disk","size":1000,"children":[{"name":"sda2","type":"part","size":1000,"fstype":"ext4","mountpoints":["/"]}]}]}"#;
    let waits = "i=0; while [ -e \"$MINOS_SLOW_DRIVE/slow\" ] && [ $i -lt 100 ]; do /usr/bin/sleep 0.05; i=$((i+1)); done";
    for (name, does) in [
        ("lsblk", format!("echo '{disk}'")),
        ("rclone", format!("{waits}\n[ \"$2\" = show ] && echo 'username = someone'")),
        ("systemctl", waits.into()),
        (privacy::SCRUB_TOOL, "exit 1".into()),
        (privacy::STRIP_TOOL, "exit 1".into()),
        ("7zz", format!("[ \"$1\" = l ] || exit 1\n{waits}\necho 'Path = inside.txt'; echo 'Size = 6'; echo 'Attributes = A_ -rw-r--r--'")),
        ("xdg-mime", "exit 1".into()),
        ("xdg-open", "exit 1".into()),
    ] {
        std::fs::write(d.join("bin").join(name), format!("#!/bin/sh\n{does}\n")).unwrap();
        runs(&d.join("bin").join(name));
    }
}

fn with_a_slow_drive(d: &Path) {
    use egui::PointerButton::{Primary, Secondary};
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(240));
        eprintln!("this takes too long");
        std::process::exit(1);
    });
    let home = dirs::home_dir().unwrap();
    let at = home.join("ProtonDrive");
    made_up(d, &home);
    let Some(drive) = SlowDrive::mount(at.clone(), d.to_path_buf()) else {
        return eprintln!("SKIPPED: this kernel lets no test stand in for a drive");
    };
    drive.listen(&d.join("run/rclone-proton.sock"));
    let [one, two, start, letters, photos] = ["one.txt", "two.txt", "start.sh", "letters", "photos"].map(|n| at.join(n));
    let link = home.join("Letters");
    let all = ["letters", "photos", "one.txt", "start.sh", "two.txt"];
    let inside = ["old", "three.txt", "two.txt"];

    drive.slow(true);
    let t = Instant::now();
    let app = App::new();
    let made = t.elapsed();
    let mut w = Window { app, ctx: Window::look(), drive, since: Instant::now(), words: vec![], faults: vec![] };
    w.took("made", made);
    w.step(
        "the first pictures",
        |w| {
            w.draw(vec![]);
            assert!(w.tab().pending.is_some(), "the drive is not slow");
        },
        |w| w.lists(&all) && w.says("1 file waiting, 1 failed") && w.says("2 folders, 3 files"),
    );
    // each way to the list of them, which the drive's rclone has to be asked for
    for from in ["1 file waiting, 1 failed", "1 upload failed"] {
        let at = w.words.iter().find(|(t, _)| t.contains(from)).map(|(_, r)| r.left_center() + vec2(4.0, 0.0));
        w.step(
            from,
            |w| {
                w.click(at.unwrap(), Primary);
                assert!(w.says("Not in Proton Drive yet"), "nothing opens");
            },
            |w| w.says("rclone no longer says why") && w.says("Retry"),
        );
        w.step("the list closed", |w| w.draw(vec![key(egui::Key::Escape)]), |w| !w.says("Not in Proton Drive yet"));
    }
    w.step(
        "a file chosen",
        |w| {
            w.click(w.row(&one), Primary);
            std::thread::sleep(later::MOMENT);
            w.draw(vec![]);
            assert!(w.says("Loading...") && !w.says("2 folders, 3 files"), "the preview goes on showing the folder");
        },
        |w| w.says("words"),
    );
    w.step("one that is only in the drive", |w| w.click(w.row(&two), Primary), |w| w.says("Only in Proton Drive"));
    w.step("a program's menu", |w| w.click(w.row(&start), Secondary), |w| w.says("Run in terminal"));
    let greyed = privacy::Entry::ScrubSounds.label();
    w.step("a file's menu", |w| w.click(w.row(&one), Secondary), |w| w.says("Retry sync") && !w.says(greyed));
    w.step("a folder's menu", |w| w.click(w.row(&letters), Secondary), |w| w.says("Open in new tab"));
    w.step("the menu closed", |w| w.draw(vec![key(egui::Key::Escape)]), |w| !w.says("Open in new tab"));
    let choose = |w: &mut Window, files: &[&PathBuf]| w.app.panes[0].cur().selected = files.iter().map(|p| (*p).clone()).collect();
    w.step(
        "two files chosen",
        |w| {
            choose(w, &[&one, &two]);
            w.draw(vec![]);
        },
        |w| w.says("2 files") && !w.says("0 folders"),
    );
    choose(&mut w, &[&one]);
    w.step("Properties", |w| w.act(vec![Action::Properties(0)]), |w| w.says("6 B (6 bytes)"));
    w.app.props = None;
    w.step("Refresh", |w| w.act(vec![Action::Reload]), |w| w.lists(&all));
    let tags = |w: &Window| w.tab().entries.iter().find(|e| e.path == one).map(|e| e.tags.join(","));
    w.step("Tag", |w| w.act(vec![Action::Tag(vec![one.clone()], "Red".into(), true)]), |w| tags(w).as_deref() == Some("Red"));
    // the list is there before the tags are
    w.step("Refresh with a tag", |w| w.act(vec![Action::Reload]), |w| w.lists(&all));
    w.step("the tags after it", |_| {}, |w| tags(w).as_deref() == Some("Red"));
    w.step(
        "a file chosen while the folder is read again",
        |w| {
            w.act(vec![Action::Reload]);
            w.click(w.row(&start), Primary);
            std::thread::sleep(later::MOMENT);
            w.draw(vec![]);
            let words: Vec<&str> = w.words.iter().map(|(w, _)| w.as_str()).collect();
            assert!(w.says("Loading..."), "the preview goes on showing the file before: {words:?}");
        },
        |w| w.lists(&all) && w.says("Only in Proton Drive"),
    );
    let (old, packed) = (letters.join("old"), letters.join("old/box.zip"));
    let in_it = packed.join("inside.txt");
    w.step("a folder with an archive", |w| w.act(vec![Action::Go(0, old.clone())]), |w| w.lists(&["bin", "box.zip"]));
    w.step("the archive chosen", |w| w.click(w.row(&packed), Primary), |w| w.says("Only in Proton Drive"));
    w.step("the archive's menu", |w| w.click(w.row(&packed), Secondary), |w| w.says("Extract here"));
    w.step("its menu closed", |w| w.draw(vec![key(egui::Key::Escape)]), |w| !w.says("Extract here"));
    w.step("Enter on the archive", |w| w.act(vec![Action::KeyOpen(0)]), |w| w.lists(&["inside.txt"]));
    w.step("a file in it chosen", |w| w.click(w.row(&in_it), Primary), |w| w.says("File in archive"));
    w.step("a file in it opened", |w| w.act(vec![Action::OpenFile(in_it.clone())]), |w| w.says("Couldn't open inside.txt"));
    w.step("Refresh in it", |w| w.act(vec![Action::Reload]), |w| w.lists(&["inside.txt"]));
    w.step(
        "a file in it copied and pasted",
        |w| w.act(vec![Action::Copy(vec![in_it.clone()]), Action::Go(0, old.clone()), Action::Paste(0)]),
        |w| w.says("box.zip: ") && w.lists(&["bin", "box.zip"]),
    );
    w.step("Extract here", |w| w.act(vec![Action::ExtractHere(vec![packed.clone()])]), |w| w.says("3 failed"));
    w.step(
        "a file let go on a link into the Trash",
        |w| w.act(vec![Action::Move(vec![home.join("Documents/four.txt")], old.join("bin"))]),
        |w| w.says("Moved 1 item to the Trash"),
    );
    assert!(home.join(".local/share/Trash/info/four.txt.trashinfo").exists(), "it has no record");
    w.step("Back out of it", |w| w.act(vec![Action::Back(0), Action::Back(0), Action::Back(0)]), |w| w.lists(&all));
    w.step("a folder opened", |w| w.act(vec![Action::Go(0, letters.clone())]), |w| w.lists(&inside));
    w.step("a link opened", |w| w.act(vec![Action::Go(0, link.clone())]), |w| w.tab().dir() == link && w.lists(&inside));
    w.step("Back", |w| w.act(vec![Action::Back(0), Action::Back(0)]), |w| w.lists(&all));
    w.step(
        "copied and pasted",
        |w| w.act(vec![Action::Copy(vec![one.clone()]), Action::Go(0, photos.clone()), Action::Paste(0)]),
        |w| w.says("Done: copied 1") && w.lists(&["a.png", "one.txt"]),
    );
    // taken back and done again (YGG-703): by the trash, and by moves on the drive and off it
    let step = |side| vec![Action::Step(side)];
    w.step("the copy undone", |w| w.act(step(Side::Undo)), |w| w.says("Undone: one.txt copied to photos") && w.lists(&["a.png"]));
    w.step(
        "the copy done again",
        |w| w.act(step(Side::Redo)),
        |w| w.says("Redone: one.txt copied to photos") && w.lists(&["a.png", "one.txt"]),
    );
    w.step("Back again", |w| w.act(vec![Action::Back(0)]), |w| w.lists(&all));
    let less = ["letters", "photos", "one.txt", "two.txt"];
    for to in [photos.clone(), home.join("Documents")] {
        let what = format!("start.sh moved to {}", to.file_name().unwrap().display());
        // (dropped on another drive it would be copied)
        let mv = [Action::Cut(vec![start.clone()]), Action::Go(0, to), Action::Paste(0), Action::Back(0)];
        w.step(&what, |w| w.act(mv.into()), |w| w.says("Done: moved 1") && w.lists(&less));
        for (side, word, files) in [(Side::Undo, "Undone", &all[..]), (Side::Redo, "Redone", &less), (Side::Undo, "Undone", &all)] {
            let line = format!("{word}: {what}");
            w.step(&line, |w| w.act(step(side)), |w| w.says(&line) && w.lists(files));
        }
    }
    w.step(
        "a file dragged onto a folder",
        |w| {
            let (from, to) = (w.row(&two), w.row(&letters));
            w.draw(vec![egui::Event::PointerMoved(from), button(from, Primary, true)]);
            w.draw(vec![egui::Event::PointerMoved(to)]);
            w.draw(vec![button(to, Primary, false)]);
        },
        |w| w.says("File already exists"),
    );
    w.step("what it asks", |w| w.draw(vec![]), |w| w.says("Existing file:  12 B, ") && w.says("New file:  6 B, "));
    let skip = w.words.iter().find(|(t, _)| t == "Skip").unwrap().1.center();
    w.step("the answer", |w| w.click(skip, Primary), |w| w.says("Done: skipped 1") && w.lists(&all));
    w.step("Retry sync", |w| w.act(vec![Action::RetrySync(one.clone())]), |w| w.says("Uploading one.txt"));
    w.step("Connect", |w| w.act(vec![Action::ProtonConnect]), |w| w.app.proton_form.is_some());
    w.app.proton_form = None;
    w.step(
        "a lapsed sign-in",
        |w| {
            w.app.proton_tx.send(Err(format!("{}again", cloud::SIGN_IN_AGAIN))).unwrap();
            w.draw(vec![]);
        },
        |w| w.app.proton_form.as_ref().is_some_and(|f| f[0] == "someone"),
    );
    w.app.proton_form = None;
    w.step("Download", |w| w.act(vec![Action::Download(vec![two.clone()])]), |w| w.says("Downloaded"));
    w.step("Compress", |w| w.act(vec![Action::Compress(vec![one.clone()], Format::Zip)]), |w| w.says("Couldn't create the archive"));
    w.step(
        "Remove hidden info",
        |w| w.act(vec![Action::Privacy(privacy::Entry::RemoveHidden, one.clone())]),
        |w| w.app.strips.iter().any(|j| j.result.is_some()),
    );
    w.step(
        "Scrub sounds",
        |w| w.act(vec![Action::Privacy(privacy::Entry::ScrubSounds, one.clone())]),
        |w| w.app.scrubs.iter().any(|j| j.result.is_some()),
    );
    w.app.strips.clear();
    w.app.scrubs.clear();
    w.step("Run in terminal", |w| w.act(vec![Action::RunInTerminal(start.clone())]), |w| w.says("Couldn't run"));
    w.step("New folder", |w| w.act(vec![Action::NewFolder(0)]), |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
    w.step(
        "its name",
        |w| {
            w.draw(vec![egui::Event::Text("trips".into())]);
            w.draw(vec![key(egui::Key::Enter)]);
        },
        |w| w.says("Renamed to trips") && w.tab().entries.iter().any(|e| e.name == "trips"),
    );
    let has = |w: &Window, name: &str| w.tab().pending.is_none() && w.tab().entries.iter().any(|e| e.name == name);
    w.step("the name undone", |w| w.act(step(Side::Undo)), |w| w.says("Undone: New folder renamed to trips") && has(w, "New folder"));
    w.step("the name done again", |w| w.act(step(Side::Redo)), |w| w.says("Redone: New folder renamed to trips") && has(w, "trips"));
    w.step("New file", |w| w.act(vec![Action::NewFile(0)]), |w| w.app.rename.is_some() && w.app.rename_unseen == 0);
    let new = w.app.rename.as_ref().unwrap().path.clone();
    w.step("its name kept", |w| w.draw(vec![key(egui::Key::Escape)]), |w| w.app.rename.is_none());
    w.step(
        "Move to trash",
        |w| {
            w.act(vec![Action::Trash(vec![new.clone(), at.join("trips")])]);
            assert!(w.says("Moving to the Trash..."), "nothing is said meanwhile");
        },
        |w| w.says("Moved 2 items to the Trash") && w.lists(&all),
    );
    w.step("deleting undone", |w| w.act(step(Side::Undo)), |w| w.says("Undone: 2 items deleted") && has(w, "trips") && has(w, "New file"));
    w.step("deleted again", |w| w.act(step(Side::Redo)), |w| w.says("Redone: 2 items deleted") && w.lists(&all));
    w.step("the list of changes", |w| w.act(vec![Action::RecentChanges]), |w| w.says("one.txt copied to photos") && w.says("Undo"));
    w.app.recent = false;
    let bin = yggdrasil_trash::drive_roots(&at)[1].join("files");
    w.step("Empty Trash on the drive", |w| w.act(vec![Action::EmptyTrash(bin.clone())]), |w| w.says("Delete the 2 items"));
    w.app.trash_ask = None;
    let deleted = [new.file_name().unwrap(), OsStr::new("trips")].map(|n| bin.join(n));
    w.step(
        "the Trash",
        |w| w.act(vec![Action::Go(0, home.join(".local/share/Trash/files"))]),
        |w| w.lists(&["four.txt"]) && w.says("2 items"),
    );
    w.step("the drive's own trash", |w| w.act(vec![Action::Go(0, bin.clone())]), |w| w.lists(&["trips", "New file"]));
    w.step("Restore", |w| w.act(vec![Action::Restore(vec![deleted[1].clone()])]), |w| w.says("Restored 1 item") && w.lists(&["New file"]));
    w.step("Delete in it", |w| w.act(vec![Action::Trash(vec![deleted[0].clone()])]), |w| w.says("Delete \"New file\" permanently?"));
    // its title has the same words
    let ok = w.words.iter().rfind(|(t, _)| t == "Delete permanently").map(|(_, r)| r.center());
    w.step("the answer to it", |w| w.click(ok.unwrap(), Primary), |w| w.says("Permanently deleted 1 item") && w.lists(&[]));
    w.step("back in the drive", |w| w.act(vec![Action::Go(0, at.clone())]), |w| w.says("trips"));
    std::thread::scope(|s| s.spawn(|| std::fs::remove_dir(at.join("trips"))).join()).unwrap().unwrap();
    w.step("back in the drive as it was", |w| w.act(vec![Action::Reload]), |w| w.lists(&all));
    let tabs = w.app.panes[0].tabs.len();
    w.step(
        "Enter on a file and a folder",
        |w| {
            choose(w, &[&one, &letters]);
            w.act(vec![Action::KeyOpen(0)]);
        },
        |w| w.app.panes[0].tabs[tabs..].iter().any(|t| t.dir() == letters && t.entries.len() == inside.len()),
    );
    let text = format!("file://{}\n", letters.join("three.txt").display());
    w.step(
        "another program's file pasted",
        |w| w.draw(vec![egui::Event::Paste(text)]),
        |w| w.says("Done: copied 1") && w.says("three.txt"),
    );
    w.step(
        "a search",
        |w| {
            w.app.panes[0].cur().query = "three".into();
            w.app.panes[0].cur().restart_search(&w.ctx, false);
            w.draw(vec![]);
        },
        |w| w.says("letters/three.txt"),
    );
    w.app.panes[0].cur().query.clear();
    w.app.panes[0].cur().restart_search(&w.ctx, false);
    w.step(
        "pictures in the Gallery",
        |w| w.act(vec![Action::SetView(0, ViewMode::Gallery), Action::Go(0, photos.clone())]),
        |w| w.lists(&["a.png", "one.txt"]),
    );
    let pick = |mode: &str| Picker::from_args(&["--pick", mode, "--name", "one.txt"].map(String::from)).map(|(p, ..)| p);
    w.step(
        "a file to save",
        |w| {
            w.app.picker = pick("save");
            w.draw(vec![]);
        },
        |w| w.says("Replace"),
    );
    choose(&mut w, &[&photos.join("a.png")]);
    w.step(
        "a file to open",
        |w| {
            w.app.picker = pick("open");
            w.draw(vec![]);
        },
        |w| w.says("\"a.png\""),
    );
    w.app.picker = None;
    w.step("two panes", |w| w.act(vec![Action::ToggleSplit, Action::Go(1, letters.clone())]), |w| w.says("three.txt"));
    w.step("one pane", |w| w.act(vec![Action::ToggleSplit]), |_| true);
    w.step(
        "a stick came",
        |w| {
            w.app.dev_tx.send(DevEvent::Changed).unwrap();
            w.draw(vec![]);
        },
        |w| w.lists(&["a.png", "one.txt"]),
    );
    w.step(
        "a folder on the command line",
        |_| {
            let argv = ["minos".into(), "--window".into(), letters.display().to_string()];
            assert_eq!(window_arg(&argv), Some(letters.clone()));
        },
        |_| true,
    );
    // without lsblk the mounted drives are shown, each with how full it is
    std::fs::remove_file(d.join("bin/lsblk")).unwrap();
    w.step(
        "This PC",
        |w| w.act(vec![Action::Go(0, places::this_pc()), Action::Reload]),
        |w| w.tab().pending.is_none() && !w.tab().entries.is_empty() && !w.app.drives.is_empty(),
    );
    let stick = d.join("stick");
    std::fs::create_dir(&stick).unwrap();
    w.step(
        "a stick mounted while they are asked",
        |w| {
            w.act(vec![Action::Reload]);
            let mounts = std::fs::read_to_string(d.join("mounts")).unwrap();
            std::fs::write(d.join("mounts"), format!("{mounts}/dev/sdb1 {} ext4 rw 0 0\n", stick.display())).unwrap();
            w.app.dev_tx.send(DevEvent::Changed).unwrap();
            w.draw(vec![]);
        },
        |w| w.app.drives.iter().any(|a| a.path == stick),
    );

    // the drive goes away, and what is in its folder then is on this computer only
    w.step("the drive's folder", |w| w.act(vec![Action::Go(0, at.clone())]), |w| w.tab().pending.is_none() && w.says("start.sh"));
    let marked = |w: &Window| w.tab().entries.iter().filter(|e| drive_avail(&w.app.st, e).is_some()).count();
    assert!(marked(&w) > 0, "its files are marked");
    w.drive.mounted(false);
    w.step("the drive went away", |_| {}, |w| w.says("(click to connect)") && w.says(" files not in Proton Drive yet") && marked(w) == 0);
    w.drive.mounted(true);
    w.step("it came back", |_| {}, |w| !w.says("(click to connect)") && w.says("1 file waiting, 1 failed") && marked(w) > 0);
    assert!(w.faults.is_empty(), "{}", w.faults.join("\n"));
}
