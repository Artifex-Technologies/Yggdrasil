//! Disks that a hibernated system may have open (YGG-560), and cloud drives (YGG-574): Minos's window with made-up ones, and stand-ins
//! for lsblk, pkexec and udisksctl that write down how they were called. Each test has a process of its own, for its home and its
//! programs.

use super::*;
use egui::accesskit::{Node, NodeId, Role, TreeUpdate};
use std::os::unix::fs::{symlink, PermissionsExt};
use yggdrasil_clouddrives as cd;

/// The folder of a test, set in its own process: `answers/sdb1` is what labyrinth-hibernated does when it is asked about sdb1,
/// `media/sdb1` is where that one is mounted, `calls` has a line for every call.
const APART: &str = "MINOS_DISK_TEST";

/// Runs the test `name`, which does `test`, in a process of its own.
fn apart(name: &str, test: impl FnOnce(&Path)) {
    if let Some(d) = std::env::var_os(APART) {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(120));
            eprintln!("this takes too long");
            std::process::exit(1);
        });
        return test(Path::new(&d));
    }
    let d = std::env::temp_dir().join(format!("minos-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for dir in ["home/Documents", "run", "tmp", "bin", "answers", "media", "block"] {
        std::fs::create_dir_all(d.join(dir)).unwrap();
    }
    std::fs::write(d.join("home/Documents/letter.txt"), "words\n").unwrap();
    std::fs::write(d.join("mountinfo"), "25 1 8:2 / / rw - ext4 /dev/sda2 rw\n").unwrap();
    std::fs::write(d.join("labyrinth-hibernated"), "").unwrap();
    for (name, does) in [
        // where a partition is mounted stands in disks.json as @sdb1@, and what is in an unlocked one as @in-sdb1@
        (
            "lsblk",
            "s=; at() { at=; [ -d media/$1 ] && at=\"\\\"$PWD/media/$1\\\"\"; }
at dm-7; in=\"{\\\"name\\\":\\\"dm-7\\\",\\\"type\\\":\\\"crypt\\\",\\\"fstype\\\":\\\"ext4\\\",\\\"label\\\":\\\"PHOTOS\\\",\\\"mountpoints\\\":[$at]}\"
for p in sdb sdb1 sdb2 sdb3 sdb4 sdb5 sdb6 sdc1 sdc2 sdc3; do at $p; has=; [ -e open-$p ] && has=$in; s=\"$s;s|@$p@|$at|;s|@in-$p@|$has|\"; done
/usr/bin/sed \"$s\" disks.json",
        ),
        ("pkexec", "echo \"pkexec $*\" >> calls; . \"$PWD/answers/${3##*/}\""),
        (
            "udisksctl",
            "echo \"udisksctl $*\" >> calls; for dev; do :; done; name=${dev##*/}; at=\"$PWD/media/$name\"
case $1 in
unmount) [ -e busy ] && echo \"Error unmounting $dev: GDBus.Error:org.freedesktop.UDisks2.Error.DeviceBusy: Error unmounting $dev: target is busy\" >&2 && exit 1
/usr/bin/sed -i \"\\|$dev |d\" mountinfo; exec /usr/bin/rmdir \"$at\";;
power-off) exit 1;;
lock) exec /usr/bin/rm -r block/dm-7 open-$name;;
unlock) IFS= read -r given; [ \"$given\" = \"$(/usr/bin/cat password)\" ] || { echo \"Error unlocking $dev: GDBus.Error:org.freedesktop.UDisks2.Error.Failed: Error unlocking $dev: Failed to activate device: Incorrect passphrase\" >&2; exit 1; }
/usr/bin/mkdir block/dm-7; echo 253:7 > block/dm-7/dev; : > open-$name; echo \"Unlocked $dev as /dev/dm-7.\"; exit;;
esac
case \"$*\" in *no-user*) [ -e inner ] && echo \"Error mounting $dev: GDBus.Error:org.freedesktop.UDisks2.Error.NotAuthorizedCanObtain: Not authorized to perform operation\" >&2 && exit 1;; esac
[ -e refuse ] && /usr/bin/rm refuse && echo \"Error mounting $dev: mount(2) system call failed: Device or resource busy\" >&2 && exit 1
/usr/bin/mkdir -p \"$at\"; echo \"50 25 8:33 / $at rw - ext4 $dev rw\" >> mountinfo; echo \"Mounted $dev at $at\"",
        ),
    ] {
        let does = format!("#!/bin/sh\n[ \"$1\" = settle ] && exit\ncd \"${APART}\"\n{does}\n");
        transfers::tests::script(&d.join("bin").join(name), &does);
    }
    let own = [("HOME", "home"), ("XDG_RUNTIME_DIR", "run"), ("TMPDIR", "tmp"), ("PATH", "bin"), ("MINOS_MOUNTINFO", "mountinfo")];
    let stand_ins = [("MINOS_HIBERNATED", "labyrinth-hibernated"), ("MINOS_SYS_BLOCK", "block")];
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("disk_tests::{name}"), "--exact", "--nocapture", "--test-threads=1"])
        .env_clear()
        .env(APART, &d)
        .envs(own.into_iter().chain(stand_ins).map(|(k, v)| (k, d.join(v))))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
}

/// The computer's own disk, as lsblk lists it.
const OWN: &str = r#"{"name":"sda","type":"disk","size":1000,"children":[{"name":"sda2","type":"part","size":1000,"fstype":"ext4","mountpoints":["/"]}]}"#;

/// Makes up the disk `name` beside the computer's own, with a partition for each of these names ("DATA=swap" is one with something
/// else than ext4 on it); sdc cannot be unplugged, and what can cannot be switched off, as a card in a card reader.
fn plug(d: &Path, name: &str, parts: &[&str]) {
    let of = d.join("devices").join(name);
    let mut listed = vec![];
    for (i, part) in parts.iter().enumerate() {
        let (label, fs) = part.split_once('=').unwrap_or((part, "ext4"));
        let part = format!("{name}{}", i + 1);
        std::fs::create_dir_all(of.join(&part)).unwrap();
        std::fs::write(of.join(&part).join("dev"), format!("8:{}\n", 33 + i)).unwrap();
        symlink(of.join(&part), d.join("block").join(&part)).unwrap();
        let inside = if ["crypto_LUKS", "BitLocker"].contains(&fs) { format!(r#","children":[@in-{part}@]"#) } else { String::new() };
        listed.push(format!(
            r#"{{"name":"{part}","type":"part","size":1000,"fstype":"{fs}","label":"{label}","mountpoints":[@{part}@]{inside}}}"#
        ));
    }
    std::fs::write(of.join("diskseq"), "7\n").unwrap();
    let (parts, rm) = (listed.join(","), name != "sdc");
    let disk = format!(r#"{{"name":"{name}","type":"disk","size":1000,"rm":{rm},"children":[{parts}]}}"#);
    std::fs::write(d.join("disks.json"), format!(r#"{{"blockdevices":[{OWN},{disk}]}}"#)).unwrap();
}

fn answer(d: &Path, part: &str, does: &str) {
    std::fs::write(d.join("answers").join(part), does).unwrap();
}

/// How labyrinth-hibernated is asked about `part`, and how that is mounted.
fn asked(d: &Path, part: &str) -> String {
    format!("pkexec --disable-internal-agent {}/labyrinth-hibernated /dev/{part}", d.display())
}

/// After a click. For a disk inside the computer udisks2 has the administrator's password asked for.
fn mounted(part: &str) -> String {
    format!("udisksctl mount -b /dev/{part}")
}

/// By itself: nobody is asked for a password.
fn mounted_quietly(part: &str) -> String {
    format!("udisksctl mount --no-user-interaction -b /dev/{part}")
}

/// The answer comes once the test has made the file `go`.
const WAITS: &str = "i=0; while [ ! -e go ] && [ $i -lt 140 ]; do /usr/bin/sleep 0.1; i=$((i+1)); done";
const IN_USE: &str = "echo image; echo 'the system on it is hibernated: /dev/sdc2 holds what was open'";
const NOT_KNOWN: &str = "echo unknown; echo 'a hibernated system in /dev/sdc3, which is encrypted and not open, may have it open'";

/// A part of the question: what it is and what it says.
type Part = (NodeId, Role, String);

/// Minos's window.
struct Desk<'a> {
    d: &'a Path,
    app: App,
    ctx: egui::Context,
    size: egui::Vec2,
    since: Instant,
    /// Its time, in seconds, when it does not go by.
    clock: Option<f64>,
    /// When it draws again without any doing.
    next: Duration,
    /// The words in it, and its scroll bars as "(a bar)": where they are and what is seen of that, as it was drawn last.
    words: Vec<(String, Rect, Rect)>,
    /// What a screen reader gets of it.
    tree: TreeUpdate,
}

impl<'a> Desk<'a> {
    fn new(d: &'a Path) -> Self {
        Self::started(d, None)
    }

    /// A window that was started for this disk, with `--open-disk`.
    fn started(d: &'a Path, disk: Option<&str>) -> Self {
        let mut app = App::new();
        if let Some(disk) = disk {
            app.show_disk(disk.into());
        }
        let ctx = egui::Context::default();
        theme::apply(&ctx, true, None);
        ctx.enable_accesskit();
        let mut blank = ctx.run_ui(Default::default(), |_| {});
        blank.textures_delta.clear();
        let (tree, size, since) = (blank.platform_output.accesskit_update.unwrap(), vec2(1200.0, 760.0), Instant::now());
        let mut w = Desk { d, app, ctx, size, since, clock: None, next: Duration::MAX, words: vec![], tree };
        w.draw(vec![]);
        w
    }

    /// A window that shows the partitions of the second system's disk, sdc: HOME, about which `does` answers.
    fn beside_a_second_system(d: &'a Path, does: &str) -> Self {
        plug(d, "sdc", &["HOME"]);
        answer(d, "sdc1", does);
        let mut w = Desk::new(d);
        w.go(places::disk_path("sdc"));
        w.until("its partitions are listed", |w| w.says("HOME (sdc1)"));
        w
    }

    /// Draws it a few times, as it is while somebody looks at it.
    fn draw(&mut self, events: Vec<egui::Event>) {
        fn read(s: &egui::Shape, clip: Rect, ground: Color32, words: &mut Vec<(String, Rect, Rect)>) {
            // a scroll bar counts where it can be told from the pop-up it is in
            let seen = |bar: Color32| (0..3).any(|i| bar[i].abs_diff(ground[i]) > 60);
            match s {
                egui::Shape::Text(t) => {
                    let at = t.visual_bounding_rect();
                    words.push((t.galley.text().into(), at, at.intersect(clip)));
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| read(s, clip, ground, words)),
                egui::Shape::Rect(r) if r.rect.width() < 12.0 && r.rect.height() > 2.0 * r.rect.width() && seen(r.fill) => {
                    words.push(("(a bar)".into(), r.rect, r.rect.intersect(clip)))
                }
                _ => {}
            }
        }
        let mut events = Some(events);
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.time()),
                events: events.take().unwrap_or_default(),
                ..Default::default()
            };
            let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(&mut self.app, ui, &mut eframe::Frame::_new_kittest()));
            out.textures_delta.clear();
            self.words.clear();
            let ground = self.ctx.global_style().visuals.window_fill;
            out.shapes.iter().for_each(|s| read(&s.shape, s.clip_rect, ground, &mut self.words));
            self.tree = out.platform_output.accesskit_update.unwrap();
            self.next = out.viewport_output.values().next().unwrap().repaint_delay;
        }
    }

    fn time(&self) -> f64 {
        self.clock.unwrap_or_else(|| self.since.elapsed().as_secs_f64())
    }

    /// Nothing is typed or clicked for a moment, as while somebody reads the question.
    fn read(&mut self) {
        std::thread::sleep(Duration::from_millis(720));
        self.draw(vec![]);
    }

    fn says(&self, words: &str) -> bool {
        self.words.iter().any(|(w, ..)| w.contains(words))
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.d.join("calls")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// Goes on drawing until it is so.
    fn until(&mut self, what: &str, is: impl Fn(&Self) -> bool) {
        let t = Instant::now();
        while !is(self) {
            let words: Vec<&str> = self.words.iter().map(|(w, ..)| w.as_str()).collect();
            assert!(
                t.elapsed() < Duration::from_secs(10),
                "not so: {what}. Called: {:#?}. The window says: {}",
                self.calls(),
                words.join(" | ")
            );
            std::thread::sleep(Duration::from_millis(20));
            self.draw(vec![]);
        }
    }

    fn go(&mut self, to: PathBuf) {
        self.app.apply(&self.ctx, vec![Action::Go(0, to)]);
        self.draw(vec![]);
    }

    fn dir(&self) -> PathBuf {
        self.dir_in(0)
    }

    fn dir_in(&self, pane: usize) -> PathBuf {
        self.app.panes[pane].tabs[self.app.panes[pane].active].dir()
    }

    /// Clicks on these words, as often as said.
    fn click(&mut self, words: &str, times: usize) {
        self.click_with(egui::PointerButton::Primary, words, times);
    }

    fn click_with(&mut self, button: egui::PointerButton, words: &str, times: usize) {
        let Some(at) = self.words.iter().rfind(|(w, ..)| w == words).map(|(_, r, _)| r.center()) else { panic!("no {words}") };
        let click = [true, false].map(|pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() });
        // a click soon after another one at the same place would be a double click
        std::thread::sleep(Duration::from_millis(400));
        self.draw(std::iter::once(egui::Event::PointerMoved(at)).chain((0..times).flat_map(|_| click.clone())).collect());
    }

    fn press(&mut self, key: egui::Key) {
        self.draw(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    }

    /// The question as a screen reader has it, in its order: the title, then its parts. None while nothing is asked.
    fn question(&self) -> Option<(String, Vec<Part>)> {
        let name = |n: &Node| n.label().or(n.value().filter(|_| n.role() == Role::Label)).unwrap_or("").to_string();
        let node = |id: &NodeId| self.tree.nodes.iter().find(|(n, _)| n == id).map(|(_, n)| n);
        let asks = |n: &Node| n.role() == Role::Window && ["This disk cannot be opened", "Open this disk?"].contains(&name(n).as_str());
        let window = self.tree.nodes.iter().map(|(_, n)| n).find(|n| asks(n))?;
        let (mut todo, mut parts): (Vec<NodeId>, _) = (window.children().iter().rev().copied().collect(), vec![]);
        while let Some(id) = todo.pop() {
            let Some(n) = node(&id) else { continue };
            todo.extend(n.children().iter().rev());
            parts.push((id, n.role(), name(n)));
        }
        Some((name(window), parts))
    }

    /// The question's buttons, the one that has the keyboard marked.
    fn buttons(&self) -> Vec<String> {
        let parts = self.question().map(|q| q.1).unwrap_or_default();
        let buttons = parts.into_iter().filter(|(_, role, _)| *role == Role::Button);
        buttons.map(|(id, _, name)| if id == self.tree.focus { format!("[{name}]") } else { name }).collect()
    }
}

/// The data loss: a disk of a hibernated system was opened by a double click.
#[test]
fn a_disk_that_a_hibernated_system_has_open_is_never_opened() {
    apart("a_disk_that_a_hibernated_system_has_open_is_never_opened", |d| {
        let mut w = Desk::beside_a_second_system(d, IN_USE);
        for key in [egui::Key::Enter, egui::Key::Escape] {
            w.click("HOME (sdc1)", 2);
            w.until("the window says why", |w| w.says("Opening it here would damage that system"));
            assert!(w.says("Start that system and shut it down"), "what to do");
            assert!(w.says("Reason: the system on it is hibernated: /dev/sdc2 holds what was open"));
            assert_eq!(w.buttons(), ["[Close]"]);
            w.press(key);
            assert!(!w.says("Opening it here would damage that system"), "{key:?} closes it");
            assert!(w.app.dev_busy.is_none(), "{key:?} started something");
        }
        assert_eq!(w.calls(), [asked(d, "sdc1"), asked(d, "sdc1")]);
        assert_eq!(w.dir(), places::disk_path("sdc"));
    });
}

#[test]
fn a_disk_nobody_can_tell_about_is_opened_only_when_the_person_says_so() {
    apart("a_disk_nobody_can_tell_about_is_opened_only_when_the_person_says_so", |d| {
        let mut w = Desk::beside_a_second_system(d, NOT_KNOWN);
        let ask = |w: &mut Desk| {
            w.click("HOME (sdc1)", 2);
            w.until("the window asks", |w| w.says("Minos could not find out whether a hibernated system has this disk open"));
            assert!(w.says("files can be lost"), "what happens if one does");
            assert!(w.says("Reason: a hibernated system in /dev/sdc3, which is encrypted and not open, may have it open"));
            assert_eq!(w.buttons(), ["[Cancel]", "Open anyway"]);
        };
        for key in [egui::Key::Enter, egui::Key::Escape] {
            ask(&mut w);
            w.press(key);
            assert_eq!(w.buttons(), [""; 0], "{key:?} is Cancel");
            assert!(w.app.dev_busy.is_none(), "{key:?} started something");
        }
        assert_eq!(w.calls(), [asked(d, "sdc1"), asked(d, "sdc1")]);
        ask(&mut w);
        w.read();
        w.press(egui::Key::Tab);
        assert_eq!(w.buttons(), ["Cancel", "[Open anyway]"]);
        w.press(egui::Key::Enter);
        w.until("it is open", |w| w.dir() == d.join("media/sdc1"));
        assert_eq!(w.buttons(), [""; 0]);
        assert_eq!(w.calls()[2..], [asked(d, "sdc1"), mounted("sdc1")], "once, and the same disk");
    });
}

#[test]
fn what_no_hibernated_system_has_open_is_opened_without_a_question() {
    apart("what_no_hibernated_system_has_open_is_opened_without_a_question", |d| {
        let mut w = Desk::beside_a_second_system(d, "echo other");
        // with the keyboard, as with the mouse
        w.press(egui::Key::ArrowDown);
        w.press(egui::Key::Enter);
        w.until("it is open", |w| w.dir() == d.join("media/sdc1"));
        assert_eq!(w.calls(), [asked(d, "sdc1"), mounted("sdc1")]);
    });
}

/// Yggdrasil on another distribution.
#[test]
fn without_the_program_nothing_is_asked() {
    apart("without_the_program_nothing_is_asked", |d| {
        std::fs::remove_file(d.join("labyrinth-hibernated")).unwrap();
        let mut w = Desk::beside_a_second_system(d, IN_USE);
        w.click("HOME (sdc1)", 2);
        w.until("it is open", |w| w.dir() == d.join("media/sdc1"));
        assert_eq!(w.calls(), [mounted("sdc1")]);
    });
}

/// By itself Minos opens only what no hibernated system has open, and asks nothing. About one of the drive's partitions the answer
/// takes its time, and two stay closed: none of them holds up another.
#[test]
fn a_drive_that_was_plugged_in_is_opened_by_itself_where_it_may_be() {
    apart("a_drive_that_was_plugged_in_is_opened_by_itself_where_it_may_be", |d| {
        plug(d, "sdb", &["PHOTOS", "ROOT", "DATA", "SLOW", "MUSIC", "FILMS"]);
        ["sdb1", "sdb5", "sdb6"].iter().for_each(|p| answer(d, p, "echo other"));
        answer(d, "sdb2", IN_USE);
        answer(d, "sdb3", NOT_KNOWN);
        answer(d, "sdb4", &format!("{WAITS}; echo none"));
        let mut w = Desk::new(d);
        w.until("the others are open", |_| ["sdb1", "sdb5", "sdb6"].iter().all(|p| d.join("media").join(p).exists()));
        assert!(!d.join("media/sdb4").exists(), "that one has not answered");
        std::fs::write(d.join("go"), "").unwrap();
        w.until("the window says what stays closed", |w| w.says("ROOT (sdb2) cannot be opened: a hibernated system has it open"));
        assert!(w.says("DATA (sdb3) was not opened by itself; a click opens it"));
        assert_eq!(w.buttons(), [""; 0], "nothing is asked");
        let mut calls = w.calls();
        calls.sort();
        let all = ["sdb1", "sdb2", "sdb3", "sdb4", "sdb5", "sdb6"].map(|p| asked(d, p));
        assert_eq!(calls, all.into_iter().chain(["sdb1", "sdb4", "sdb5", "sdb6"].map(mounted_quietly)).collect::<Vec<_>>());

        // the click it speaks of: on the drive, which shows its partitions while one of them can still be opened
        w.until("they are listed as open", |w| w.app.disks.iter().any(|d| d.parts.iter().filter(|p| !p.mounts.is_empty()).count() == 4));
        w.click("PHOTOS", 1);
        w.until("its partitions are listed", |w| w.says("DATA (sdb3)"));
        w.click("DATA (sdb3)", 2);
        w.until("the window asks", |w| w.buttons() == ["[Cancel]", "Open anyway"]);
    });
}

/// A disk that only an administrator may open: by itself Minos asks for no password, a click does (udisks2 asks then).
#[test]
fn a_disk_for_an_administrator_opens_at_a_click() {
    apart("a_disk_for_an_administrator_opens_at_a_click", |d| {
        plug(d, "sdb", &["PHOTOS"]);
        answer(d, "sdb1", "echo other");
        std::fs::write(d.join("inner"), "").unwrap();
        let mut w = Desk::new(d);
        w.until("the window says that it stays closed", |w| w.says("PHOTOS (sdb1) was not opened by itself; a click opens it"));
        w.click("PHOTOS", 1);
        w.until("it is open", |w| w.dir() == d.join("media/sdb1"));
        assert_eq!(w.calls(), [asked(d, "sdb1"), mounted_quietly("sdb1"), asked(d, "sdb1"), mounted("sdb1")]);
    });
}

#[test]
fn a_click_on_a_drive_that_was_not_opened_by_itself_asks() {
    apart("a_click_on_a_drive_that_was_not_opened_by_itself_asks", |d| {
        plug(d, "sdb", &["PHOTOS"]);
        answer(d, "sdb1", "exit 127");
        let mut w = Desk::new(d);
        w.until("the window says that it stays closed", |w| w.says("PHOTOS (sdb1) was not opened by itself; a click opens it"));
        w.click("PHOTOS", 1);
        w.until("the window asks", |w| w.says("Reason: the check ended with exit code 127"));
        assert_eq!(w.calls(), [asked(d, "sdb1"), asked(d, "sdb1")]);
        // the same drive in the window of a program that opens a file: Escape is for the question, not for that window
        w.app.picker = Picker::from_args(&["--pick", "open"].map(String::from)).map(|(p, ..)| p);
        w.press(egui::Key::Escape);
        assert!(!w.says("Open this disk?"));
        assert_eq!(w.calls().len(), 2);
        w.click("PHOTOS", 1);
        w.until("that window asks too", |w| w.buttons() == ["[Cancel]", "Open anyway"]);
        w.press(egui::Key::Escape);
        // so it is for what else asks there (it ends the program when it is for the window)
        let spec = archive::ExtractSpec::all(d.join("big.zip"), archive::Put::Here);
        let refusal =
            archive::Refusal { kind: "scan".into(), limit: None, value: 0, max: 0, allowable: false, why: "x".into(), listed: None };
        w.app.refusals.push(spec, refusal);
        w.until("it asks", |w| w.says("Not unpacked: big.zip"));
        w.press(egui::Key::Escape);
        assert!(w.app.refusals.current().is_none());
        // and with the drive's own menu
        w.click_with(egui::PointerButton::Secondary, "PHOTOS", 1);
        w.click("Open", 1);
        w.until("it asks once more", |w| w.buttons() == ["[Cancel]", "Open anyway"]);
        assert_eq!(w.calls().len(), 4);
    });
}

/// Eject, or Format, while a drive that was plugged in is still asked about: it would be opened after it was called safe to take out.
#[test]
fn a_drive_that_is_still_being_opened_is_not_ejected() {
    apart("a_drive_that_is_still_being_opened_is_not_ejected", |d| {
        plug(d, "sdb", &["PHOTOS"]);
        answer(d, "sdb1", &format!("{WAITS}; echo other"));
        let mut w = Desk::new(d);
        w.until("it is asked about", |w| w.calls().len() == 1);
        let busy = |w: &mut Desk, act: &dyn Fn(&mut Desk)| {
            w.app.bar = Default::default();
            act(w);
            w.draw(vec![]);
            assert!(w.says("Still busy: Opening PHOTOS"), "{:?}", w.words);
        };
        let eject = |w: &mut Desk| w.app.apply(&w.ctx, vec![Action::Eject("sdb".into())]);
        busy(&mut w, &eject);
        w.app.format_form = Some(FormatForm { disk: "sdb".into(), fs: 0, label: "NEW".into(), sure: true });
        w.draw(vec![]);
        busy(&mut w, &|w| w.click("Format", 1));
        w.app.format_form = None;

        // it is taken out and comes back while the first look still runs: the second one counts as well
        let there = std::fs::read_to_string(d.join("disks.json")).unwrap();
        let list = |w: &mut Desk, disks: &str| {
            std::fs::write(d.join("disks.json"), disks).unwrap();
            w.app.dev_tx.send(DevEvent::Changed).unwrap();
            w.draw(vec![]);
        };
        list(&mut w, &there.replace(r#""name":"sdb","type":"disk""#, r#""name":"sdb","type":"rom""#));
        assert!(w.app.disks.iter().all(|d| d.name != "sdb"), "it is out");
        std::fs::write(d.join("devices/sdb/diskseq"), "8\n").unwrap();
        answer(d, "sdb1", &format!("{}; echo other", WAITS.replace("-e go", "-e later")));
        list(&mut w, &there);
        w.until("it is asked about again", |w| w.calls().len() == 2);
        std::fs::write(d.join("go"), "").unwrap();
        w.until("the first look is over", |w| w.says("PHOTOS (sdb1) could not be opened: the drive was taken out"));
        busy(&mut w, &eject);
        assert_eq!(w.calls(), [asked(d, "sdb1"), asked(d, "sdb1")]);

        std::fs::write(d.join("later"), "").unwrap();
        w.until("it is open", |w| w.says("PHOTOS is ready"));
        assert!(d.join("media/sdb1").exists());
        eject(&mut w);
        w.until("it can be taken out", |w| w.says("PHOTOS can be removed safely"));
        assert!(!d.join("media/sdb1").exists());
        assert_eq!(w.calls()[2], mounted_quietly("sdb1"), "opened once, before that");
        assert!(w.calls()[3..].iter().all(|c| !c.contains(" mount ")));
    });
}

/// Which of them is meant only the person knows. A disk that cannot be unplugged is shown too, also with a single one.
#[test]
fn a_click_on_a_drive_with_several_partitions_shows_them() {
    apart("a_click_on_a_drive_with_several_partitions_shows_them", |d| {
        let shown = |disk: &str, open: usize| {
            let mut w = Desk::new(d);
            let opened =
                |w: &Desk| w.app.disks.iter().filter(|d| d.name == disk).flat_map(|d| &d.parts).filter(|p| !p.mounts.is_empty()).count();
            w.until("the drive is listed", |w| w.says("PHOTOS") && opened(w) == open);
            w.click("PHOTOS", 1);
            assert!(w.app.dev_busy.is_none(), "{disk}, {open} open: something was started");
            assert_eq!(w.dir(), places::disk_path(disk), "{open} open");
        };
        plug(d, "sdc", &["PHOTOS"]);
        shown("sdc", 0);
        plug(d, "sdb", &["PHOTOS", "DATA"]);
        ["sdb1", "sdb2"].iter().for_each(|p| answer(d, p, NOT_KNOWN));
        shown("sdb", 0);
        answer(d, "sdb1", "echo other");
        shown("sdb", 1);
    });
}

#[test]
fn the_disk_to_open_is_a_plain_name_in_dev() {
    let arg = |argv: &[&str]| disk_arg(&argv.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    assert_eq!(arg(&["--open-disk", "/dev/sdb1"]), Ok(Some("sdb1".into())));
    assert_eq!(arg(&["--open-disk", "/dev/mapper/luks-0a.b_c"]), Ok(Some("mapper/luks-0a.b_c".into())));
    assert_eq!(arg(&[]), Ok(None));
    assert_eq!(arg(&["/dev/sdb1"]), Ok(None));
    for bad in ["sdb1", "/dev/", "/dev/sdb1;reboot", "/dev/a b", "/dev/ü", "/etc/passwd", ""] {
        assert!(arg(&["--open-disk", bad]).is_err(), "{bad}");
    }
    assert!(arg(&["--open-disk"]).is_err());
}

/// `minos --open-disk`, which a click on the panel's notification about a new drive starts.
#[test]
fn a_window_started_for_a_disk_opens_it_as_a_click_does() {
    apart("a_window_started_for_a_disk_opens_it_as_a_click_does", |d| {
        plug(d, "sdb", &["PHOTOS", "DATA"]);
        answer(d, "sdb1", &format!("{WAITS}; {NOT_KNOWN}"));
        answer(d, "sdb2", "echo other");
        let mut w = Desk::started(d, Some("sdb1"));
        w.until("the other one is opened by itself", |w| w.says("PHOTOS is ready"));
        assert!(w.app.dev_busy.is_some(), "the first one has not answered");
        std::fs::write(d.join("go"), "").unwrap();
        w.until("the window asks", |w| w.buttons() == ["[Cancel]", "Open anyway"]);
        let mut calls = w.calls();
        calls.sort();
        assert_eq!(calls, [asked(d, "sdb1"), asked(d, "sdb2"), mounted_quietly("sdb2")], "each is asked about once");
        assert_eq!(w.dir(), places::this_pc());
        w.read();
        w.click("Open anyway", 1);
        w.until("it is open", |w| w.dir() == d.join("media/sdb1"));
        // the notification clicked again, and when the drive is gone
        let calls = w.calls();
        let mut app = App::new();
        app.show_disk("sdb1".into());
        assert_eq!(app.panes[0].tabs[app.panes[0].active].dir(), d.join("media/sdb1"), "it is mounted already");
        let mut w = Desk::started(d, Some("sdd1"));
        w.until("the window says why", |w| w.says("Could not open sdd1: it is not there any more"));
        assert_eq!(w.calls(), calls);
    });
}

/// A disk can take nine seconds to be looked at, longer than a message stays.
#[test]
fn the_window_goes_on_while_a_disk_is_looked_at() {
    apart("the_window_goes_on_while_a_disk_is_looked_at", |d| {
        let mut w = Desk::beside_a_second_system(d, &format!("{WAITS}; echo none"));
        w.click("HOME (sdc1)", 2);
        w.until("the window says what it does", |w| w.says("Checking whether a hibernated system has HOME (sdc1) open..."));
        let t = Instant::now();
        w.go(d.join("home/Documents"));
        w.until("the folder is listed", |w| w.says("letter.txt"));
        assert!(t.elapsed() < Duration::from_secs(3), "the window waited");
        std::thread::sleep(Duration::from_secs(9).saturating_sub(t.elapsed()));
        w.draw(vec![]);
        assert!(w.says("Checking whether a hibernated system has HOME (sdc1) open..."), "it still does that");
        std::fs::write(d.join("go"), "").unwrap();
        w.until("it is open", |w| w.dir() == d.join("media/sdc1"));
        assert!(!w.says("Checking whether"));
    });
}

/// The answer can come while somebody types: the question takes the keyboard, and an Enter that was meant for something else opens
/// nothing.
#[test]
fn the_question_takes_the_keyboard() {
    apart("the_question_takes_the_keyboard", |d| {
        let mut w = Desk::beside_a_second_system(d, &format!("{WAITS}; {NOT_KNOWN}"));
        w.click("HOME (sdc1)", 2);
        w.app.apply(&w.ctx, vec![Action::EditAddress(0)]);
        w.draw(vec![egui::Event::Text("/tmp".into())]);
        assert!(w.ctx.egui_wants_keyboard_input(), "the address has the keyboard");
        std::fs::write(d.join("go"), "").unwrap();
        w.until("the question has it", |w| w.buttons() == ["[Cancel]", "Open anyway"]);
        w.press(egui::Key::Enter);
        assert_eq!(w.buttons(), [""; 0]);
        assert!(w.app.dev_busy.is_none(), "something was started");
        assert_eq!(w.calls(), [asked(d, "sdc1")]);
    });
}

/// What is deleted for good is so only by its own button: Enter is for Cancel.
#[test]
fn enter_deletes_nothing_for_good() {
    apart("enter_deletes_nothing_for_good", |d| {
        let file = d.join("home/Documents/letter.txt");
        let mut w = Desk::new(d);
        let has = |w: &Desk, name: &str| {
            let on = w.tree.nodes.iter().find(|(id, _)| *id == w.tree.focus);
            on.is_some_and(|(_, n)| n.label() == Some(name))
        };
        let ask = |w: &mut Desk| {
            w.app.trash_ask = Some(TrashAsk::NoTrash("No trash takes it.".into(), vec![Asked::about(file.clone())], None));
            w.until("Cancel has the keyboard", |w| has(w, "Cancel"));
        };
        ask(&mut w);
        w.press(egui::Key::Enter);
        assert!(w.app.trash_ask.is_none() && w.app.dev_busy.is_none() && file.exists());
        ask(&mut w);
        w.press(egui::Key::Tab);
        assert!(has(&w, "Delete for good") && file.exists());
        w.press(egui::Key::Enter);
        w.until("it is gone", |_| !file.exists());
    });
}

/// The answer is about the disk that was asked about: another one can have its name when the answer comes.
#[test]
fn a_drive_that_came_in_the_place_of_another_is_not_opened() {
    apart("a_drive_that_came_in_the_place_of_another_is_not_opened", |d| {
        let mut w = Desk::beside_a_second_system(d, "echo 8 > devices/sdc/diskseq; echo other");
        w.click("HOME (sdc1)", 2);
        w.until("the window says why", |w| w.says("Could not open HOME (sdc1): the drive was taken out"));
        // and while the question is open
        answer(d, "sdc1", NOT_KNOWN);
        w.click("HOME (sdc1)", 2);
        w.until("the window asks", |w| w.says("Open anyway"));
        std::fs::write(d.join("devices/sdc/diskseq"), "9\n").unwrap();
        w.app.status = "asked".into();
        w.read();
        w.click("Open anyway", 1);
        w.until("the window says why", |w| w.says("Could not open HOME (sdc1): the drive was taken out"));
        // one that is not there at all is not asked about
        std::fs::remove_dir_all(d.join("devices")).unwrap();
        w.click("HOME (sdc1)", 2);
        w.until("the window says why", |w| w.says("Could not open HOME (sdc1): it is not there any more"));
        assert_eq!(w.calls(), [asked(d, "sdc1"), asked(d, "sdc1")]);
    });
}

/// Another window opened it meanwhile: the program says that it is mounted, which is no reason to ask.
#[test]
fn a_disk_that_is_mounted_already_is_shown_where_it_is() {
    apart("a_disk_that_is_mounted_already_is_shown_where_it_is", |d| {
        let at = d.join("media/sdc1");
        let line = format!("50 25 8:33 / {} rw - ext4 /dev/sdc1 rw", at.display());
        let mount = format!("/usr/bin/mkdir -p media/sdc1; echo '{line}' >> mountinfo");
        let mut w = Desk::beside_a_second_system(d, &format!("{mount}; echo unknown; echo 'it is mounted already'"));
        w.click("HOME (sdc1)", 2);
        w.until("it is shown", |w| w.dir() == at);
        assert_eq!(w.calls(), [asked(d, "sdc1")]);
        // the list has not heard of it yet
        w.go(places::disk_path("sdc"));
        w.app.apply(&w.ctx, vec![Action::Mount(0, "sdc1".into())]);
        w.until("it is shown again", |w| w.dir() == at);
        assert_eq!(w.calls(), [asked(d, "sdc1")]);
    });
}

/// A look at another disk can have this one mounted for a moment, and the kernel refuses a second mount then.
#[test]
fn a_mount_that_is_refused_once_is_tried_again() {
    apart("a_mount_that_is_refused_once_is_tried_again", |d| {
        std::fs::write(d.join("refuse"), "").unwrap();
        let mut w = Desk::beside_a_second_system(d, "echo none");
        w.click("HOME (sdc1)", 2);
        w.until("it is open", |w| w.dir() == d.join("media/sdc1"));
        assert_eq!(w.calls(), [asked(d, "sdc1"), mounted("sdc1"), mounted("sdc1")]);
    });
}

/// The smallest window with the largest text (640x400 at 250 %), and a screen reader.
#[test]
fn the_question_fits_a_small_window_and_can_be_read_out() {
    apart("the_question_fits_a_small_window_and_can_be_read_out", |d| {
        let mut w = Desk::beside_a_second_system(d, IN_USE);
        for (does, title, words, buttons) in [
            (IN_USE, "This disk cannot be opened", "Start that system and shut it down", vec!["Close"]),
            (NOT_KNOWN, "Open this disk?", "files can be lost", vec!["Cancel", "Open anyway"]),
        ] {
            answer(d, "sdc1", does);
            w.size = vec2(1200.0, 760.0);
            w.draw(vec![]);
            w.click("HOME (sdc1)", 2);
            w.until("the window says why", |w| w.says(words));
            let bar = |w: &Desk| w.words.iter().skip_while(|(t, ..)| t != title).any(|(t, ..)| t == "(a bar)");
            w.until("all of it fits", |w| !bar(w));
            w.size = vec2(256.0, 160.0);
            w.draw(vec![]);
            // (it fades in)
            w.until("a scroll bar shows that there is more to read", bar);
            let whole = |w: &Desk, words: &str| {
                let inside = Rect::from_min_size(egui::Pos2::ZERO, w.size);
                w.words.iter().rfind(|(t, ..)| t.contains(words)).is_some_and(|(_, at, seen)| {
                    inside.contains_rect(*seen) && seen.width() >= at.width() - 1.0 && seen.height() >= at.height() - 1.0
                })
            };
            for b in &buttons {
                assert!(whole(&w, b), "{b} is not seen: {:?}", w.words);
            }
            assert!(whole(&w, title) && whole(&w, "HOME (sdc1)"), "its title and the disk: {:?}", w.words);
            // the rest of the words with the keyboard
            let to_its_end = |w: &Desk| {
                let last = w.words.iter().rfind(|(t, ..)| t.starts_with("Reason: "));
                last.is_some_and(|(_, at, seen)| (seen.bottom() - at.bottom()).abs() < 1.0 && seen.height() > 5.0)
            };
            for _ in 0..100 {
                if to_its_end(&w) {
                    break;
                }
                w.press(egui::Key::PageDown);
                std::thread::sleep(Duration::from_millis(100));
                w.draw(vec![]);
            }
            assert!(to_its_end(&w), "the reason is not seen to its end: {:?}", w.words);
            let (name, parts) = w.question().unwrap();
            assert_eq!(name, title);
            let has = |role, words: &str| parts.iter().any(|(_, r, name)| *r == role && name.contains(words));
            assert!(["HOME (sdc1)", words, "Reason: "].iter().all(|t| has(Role::Label, t)), "{parts:?}");
            assert_eq!(w.buttons()[0], format!("[{}]", buttons[0]));
            w.press(egui::Key::Escape);
            assert_eq!(w.buttons(), [""; 0]);
        }
    });
}

/// The window behind the question can still be used. A click on another disk ends the question about the first one: its "Open anyway"
/// must not count for the other.
#[test]
fn a_question_does_not_become_one_about_another_disk() {
    apart("a_question_does_not_become_one_about_another_disk", |d| {
        plug(d, "sdc", &["HOME", "DATA"]);
        answer(d, "sdc1", NOT_KNOWN);
        answer(d, "sdc2", &format!("{WAITS}; {NOT_KNOWN}"));
        let mut w = Desk::new(d);
        w.go(places::disk_path("sdc"));
        let about = |w: &Desk, name: &str| w.question().is_some_and(|q| q.1.iter().any(|(_, _, words)| words == name));
        w.until("its partitions are listed", |w| w.says("DATA (sdc2)"));
        w.click("HOME (sdc1)", 2);
        w.until("the window asks", |w| about(w, "HOME (sdc1)"));
        w.click("DATA (sdc2)", 2);
        assert_eq!(w.buttons(), [""; 0], "that question is over");
        std::fs::write(d.join("go"), "").unwrap();
        w.until("it asks about the other", |w| about(w, "DATA (sdc2)"));
        // while a job runs a click starts nothing, and the question stays
        w.app.dev_busy = Some("Ejecting".into());
        w.click("HOME (sdc1)", 2);
        assert!(about(&w, "DATA (sdc2)") && w.says("Still busy: Ejecting"));
        w.app.dev_busy = None;
        w.read();
        w.click("Open anyway", 1);
        w.until("it is open", |w| w.dir() == d.join("media/sdc2"));
        assert_eq!(w.calls(), [asked(d, "sdc1"), asked(d, "sdc2"), mounted("sdc2")]);
    });
}

/// "Open anyway" could not open these, so there is nothing to ask.
#[test]
fn what_holds_no_files_is_not_asked_about() {
    apart("what_holds_no_files_is_not_asked_about", |d| {
        plug(d, "sdc", &["POOL=LVM2_member", "SPARE="]);
        let mut w = Desk::new(d);
        w.go(places::disk_path("sdc"));
        w.until("its partitions are listed", |w| w.says("SPARE (sdc2)"));
        for (name, why) in [("POOL (sdc1)", "it is only a part of a larger disk"), ("SPARE (sdc2)", "there is no file system on it")] {
            w.click(name, 2);
            assert!(w.says(&format!("{name} cannot be opened: {why}")), "{:?}", w.words);
        }
        assert!(w.app.dev_busy.is_none() && w.buttons().is_empty());
        assert_eq!(w.calls(), [""; 0]);
    });
}

const SECRET: &str = "geheim \u{e4} '$1";

impl Desk<'_> {
    fn write(&mut self, words: &str) {
        self.draw(vec![egui::Event::Text(words.into())]);
    }

    fn asks_password(&self) -> bool {
        self.says("This disk is encrypted")
    }
}

/// Minos's window with an encrypted stick, sdb, after a click on it.
fn at_the_password<'a>(d: &'a Path, fs: &str) -> Desk<'a> {
    std::fs::write(d.join("password"), SECRET).unwrap();
    plug(d, "sdb", &[&format!("SAFE={fs}")]);
    answer(d, "dm-7", "echo other");
    let mut w = Desk::new(d);
    w.until("the stick is listed", |w| w.says("locked, click to open"));
    assert!(!w.asks_password() && w.calls().is_empty(), "by itself nothing is asked: {:?}", w.calls());
    w.click("SAFE", 1);
    assert!(w.asks_password() && w.says("SAFE (sdb1)"), "{:?}", w.words);
    w
}

const UNLOCK: &str = "udisksctl unlock --key-file /dev/stdin -b /dev/sdb1";
const LOCK: &str = "udisksctl lock --no-user-interaction -b /dev/sdb1";

#[test]
fn an_encrypted_drive_is_opened_with_its_password_and_locked_by_eject() {
    apart("an_encrypted_drive_is_opened_with_its_password_and_locked_by_eject", |d| {
        let mut w = at_the_password(d, "crypto_LUKS");
        // Enter in the empty field is no answer
        w.press(egui::Key::Enter);
        assert!(w.asks_password() && w.calls().is_empty());
        w.write("wrong");
        w.press(egui::Key::Enter);
        w.until("it says that this was wrong", |w| w.says("That password does not open it."));
        assert!(!d.join("open-sdb1").exists());
        // the field is empty again and has the keyboard
        w.write(SECRET);
        assert!(!w.says("geheim"), "it is not shown");
        w.press(egui::Key::Enter);
        w.until("it is open", |w| w.dir() == d.join("media/dm-7"));
        assert!(!w.asks_password());
        assert_eq!(w.calls(), [UNLOCK.into(), UNLOCK.into(), asked(d, "dm-7"), mounted("dm-7")], "the password is nowhere in them");
        w.until("it is listed by the name inside", |w| w.says("PHOTOS") && !w.says("click to open"));
        assert!(d.join("open-sdb1").exists(), "it stays unlocked");

        w.app.apply(&w.ctx, vec![Action::Eject("sdb".into())]);
        w.until("it can be taken out", |w| w.says("can be removed safely"));
        let ends = ["udisksctl unmount --no-user-interaction -b /dev/dm-7", LOCK, "udisksctl power-off --no-user-interaction -b /dev/sdb"];
        assert_eq!(w.calls()[4..], ends);
        w.until("it is locked", |w| w.says("locked, click to open"));
    });
}

/// YGG-61: a drive that is still in use is not taken out; the programs that use it are listed, and once they have ended it is.
#[test]
fn a_drive_in_use_says_by_whom() {
    apart("a_drive_in_use_says_by_whom", |d| {
        plug(d, "sdb", &["DATA"]);
        answer(d, "sdb1", "echo other");
        let mut w = Desk::new(d);
        w.click("DATA", 1);
        w.until("it is open", |w| w.dir() == d.join("media/sdb1"));
        std::fs::write(d.join("media/sdb1/song.mp3"), "la").unwrap();
        let song = std::fs::File::open(d.join("media/sdb1/song.mp3")).unwrap();
        let mut plays = std::process::Command::new("/usr/bin/sleep").arg("100").stdin(song).spawn().unwrap();
        std::fs::write(d.join("busy"), "").unwrap();
        w.app.apply(&w.ctx, vec![Action::Eject("sdb".into())]);
        w.until("it says who has it", |w| w.says("Still in use") && w.says("sleep"));
        assert!(w.says("Has song.mp3 open") && w.says("DATA (sdb1) is still in use"), "{:?}", w.words);

        // ended only by the second click
        let named = |w: &Desk, name: &str| w.tree.nodes.iter().any(|(_, n)| n.label() == Some(name));
        assert!(named(&w, "End sleep"), "for a screen reader");
        // Tab goes round in it and nowhere else
        let mut at = vec![];
        for _ in 0..6 {
            w.press(egui::Key::Tab);
            w.draw(vec![]);
            at.push(w.tree.nodes.iter().find(|(id, _)| *id == w.tree.focus).and_then(|(_, n)| n.label()).unwrap_or("nothing").to_string());
        }
        assert_eq!(at, ["Eject again", "End sleep", "Close", "Eject again", "End sleep", "Close"]);
        w.click("End", 1);
        assert!(named(&w, "End for good: sleep") && w.says("What is not saved in it is lost") && plays.try_wait().unwrap().is_none());
        w.click("Keep it", 1);
        assert!(w.says("Has song.mp3 open"));
        w.click("End", 1);
        w.click("End it", 1);
        w.until("nobody has it", |w| w.says("None of your programs uses it any more."));
        plays.wait().unwrap();
        std::fs::remove_file(d.join("busy")).unwrap();
        std::fs::remove_file(d.join("media/sdb1/song.mp3")).unwrap();
        w.click("Eject again", 1);
        w.until("it can be taken out", |w| w.says("can be removed safely"));
        assert!(!w.says("Still in use"));
    });
}

/// Each window over the files is closed by Escape, and nothing is done.
#[test]
fn escape_closes_what_opens_over_the_files() {
    apart("escape_closes_what_opens_over_the_files", |d| {
        plug(d, "sdb", &["DATA"]);
        let mut w = Desk::new(d);
        w.until("the drive is there", |w| w.says("DATA"));
        let form = || crate::FormatForm { disk: "sdb".into(), fs: 0, label: String::new(), sure: true };
        type Opens<'a> = (&'a str, &'a dyn Fn(&mut Desk));
        let opens: [Opens; 5] = [
            ("Minos settings", &|w| w.app.apply(&w.ctx, vec![Action::OpenSettings])),
            ("Recent changes", &|w| w.app.apply(&w.ctx, vec![Action::RecentChanges])),
            ("Properties: ", &|w| w.app.apply(&w.ctx, vec![Action::Properties(0)])),
            ("Format ", &|w| w.app.format_form = Some(form())),
            ("Connect Proton Drive", &|w| w.app.proton_form = Some(Default::default())),
        ];
        let named = |w: &Desk, title: &str| w.words.iter().any(|(t, ..)| t.starts_with(title));
        for (title, open) in opens {
            open(&mut w);
            w.until(title, |w| named(w, title));
            w.press(egui::Key::Escape);
            w.draw(vec![]);
            assert!(!named(&w, title), "{title} stays");
        }
        // a job that came up over one of them and still runs stays, and does not keep the key from it
        opens[2].1(&mut w);
        w.until("the first", |w| named(w, "Properties: "));
        let (tx, rx) = std::sync::mpsc::channel();
        let (frac, name) = (Default::default(), "memo.wav".into());
        w.app.scrubs.push(crate::ScrubJob { id: 1, name, frac, pid: 0, rx, result: None, stopped: false });
        w.until("the job", |w| named(w, "Scrub location sounds"));
        w.press(egui::Key::Escape);
        w.draw(vec![]);
        assert!(!named(&w, "Properties: ") && named(&w, "Scrub location sounds"));
        tx.send(Err("made up".into())).unwrap();
        w.until("it ended", |w| w.app.scrubs[0].result.is_some());
        w.press(egui::Key::Escape);
        assert!(w.app.scrubs.is_empty());
        // (the drive is asked about by itself as it comes)
        assert!(w.calls().iter().all(|c| *c == asked(d, "sdb1")), "{:?}", w.calls());
    });
}

#[test]
fn the_list_of_a_busy_drive_goes_with_the_drive() {
    apart("the_list_of_a_busy_drive_goes_with_the_drive", |d| {
        plug(d, "sdb", &["DATA"]);
        answer(d, "sdb1", "echo other");
        let mut w = Desk::new(d);
        w.click("DATA", 1);
        w.until("it is open", |w| w.dir() == d.join("media/sdb1"));
        std::fs::write(d.join("busy"), "").unwrap();
        w.app.apply(&w.ctx, vec![Action::Eject("sdb".into())]);
        w.until("it is there", |w| w.says("Still in use"));
        // nothing else opens over it, and nothing behind it takes a click
        assert!(!w.app.finder_may_open(&w.ctx));
        // pulled out, and another one has its name by now
        std::fs::write(d.join("devices/sdb/diskseq"), "8\n").unwrap();
        w.until("it is gone", |w| !w.says("Still in use") && w.says("DATA was taken out"));
        assert!(!w.calls().iter().any(|c| c.contains("power-off")));
    });
}

#[test]
fn without_a_password_an_encrypted_drive_stays_as_it_is() {
    apart("without_a_password_an_encrypted_drive_stays_as_it_is", |d| {
        let mut w = at_the_password(d, "BitLocker");
        assert!(w.says("Password or recovery key"), "Windows gives out one: {:?}", w.words);
        w.write("abc");
        // (as long as a field takes to remember what stands in it)
        let typed = Instant::now();
        w.until("a moment has passed", |_| typed.elapsed() > Duration::from_millis(1500));
        w.press(egui::Key::Escape);
        assert!(!w.asks_password());
        w.click("SAFE", 1);
        // Ctrl+Z does not bring back what was typed before
        let ctrl = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
        for modifiers in [ctrl, ctrl | egui::Modifiers::SHIFT, ctrl] {
            w.draw(vec![egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed: true, repeat: false, modifiers }]);
        }
        w.press(egui::Key::Enter);
        assert!(w.asks_password() && w.calls().is_empty(), "the field is empty: {:?}", w.calls());
        w.click("Cancel", 1);
        assert!(!w.asks_password());
        // a click on another disk ends the question about this one
        w.click("SAFE", 1);
        w.app.apply(&w.ctx, vec![Action::Mount(0, "sda2".into())]);
        w.draw(vec![]);
        assert!(!w.asks_password());
        assert!(w.calls().iter().all(|c| !c.contains("sdb1")), "{:?}", w.calls());
    });
}

/// Nobody can tell whether a hibernated system has it open, and the person says no: it does not stay unlocked behind the window.
#[test]
fn what_was_unlocked_and_not_opened_is_locked_again() {
    apart("what_was_unlocked_and_not_opened_is_locked_again", |d| {
        let mut w = at_the_password(d, "crypto_LUKS");
        answer(d, "dm-7", NOT_KNOWN);
        w.write(SECRET);
        w.click("Open", 1);
        w.until("the window asks", |w| w.buttons() == ["[Cancel]", "Open anyway"]);
        assert!(d.join("open-sdb1").exists());
        w.press(egui::Key::Escape);
        w.until("it is locked", |_| !d.join("open-sdb1").exists());
        assert_eq!(w.calls(), [UNLOCK.to_string(), asked(d, "dm-7"), LOCK.into()]);

        // and when it cannot be mounted
        answer(d, "dm-7", "echo other");
        std::fs::write(d.join("refuse"), "").unwrap();
        w.until("it is listed as locked", |w| w.says("locked, click to open"));
        w.click("SAFE", 1);
        w.write(SECRET);
        w.press(egui::Key::Enter);
        w.until("the second try opens it", |w| w.dir() == d.join("media/dm-7"));
        assert!(d.join("open-sdb1").exists());
    });
}

/// The question can come nine seconds after the click, while somebody does something else: a yes counts only after a moment without
/// a key or a click.
#[test]
fn a_yes_in_passing_opens_nothing() {
    apart("a_yes_in_passing_opens_nothing", |d| {
        let mut w = Desk::beside_a_second_system(d, NOT_KNOWN);
        w.click("HOME (sdc1)", 2);
        w.clock = Some(w.time());
        w.until("the window asks", |w| w.says("Open anyway"));
        let asked_at = w.time();
        let stays = |w: &Desk, what: &str| {
            assert!(w.app.dev_busy.is_none() && w.says("Open anyway"), "{what}");
            assert_eq!(w.calls(), [asked(d, "sdc1")], "{what}");
        };
        // the next folder of the list and into it
        w.press(egui::Key::ArrowRight);
        assert_eq!(w.buttons(), ["Cancel", "[Open anyway]"]);
        w.press(egui::Key::Enter);
        stays(&w, "Right and Enter at once");
        w.click("Open anyway", 1);
        stays(&w, "a click at once");
        // the moment begins anew with each of them
        w.clock = Some(asked_at + 0.6);
        w.press(egui::Key::Enter);
        w.clock = Some(asked_at + 1.2);
        w.draw(vec![]);
        assert!(w.next <= Duration::from_millis(101), "the window does not draw again when the moment is over: {:?}", w.next);
        w.press(egui::Key::Enter);
        stays(&w, "0.6 seconds after the last key");
        w.clock = Some(asked_at + 2.0);
        w.press(egui::Key::Enter);
        stays(&w, "a key pressed before the window was drawn");
        w.clock = Some(asked_at + 2.8);
        w.draw(vec![]);
        w.press(egui::Key::Enter);
        w.until("it is open", |w| w.dir() == d.join("media/sdc1"));
    });
}

#[test]
fn a_disk_is_opened_in_the_pane_where_it_was_clicked() {
    apart("a_disk_is_opened_in_the_pane_where_it_was_clicked", |d| {
        plug(d, "sdc", &["HOME", "DATA"]);
        ["sdc1", "sdc2"].iter().for_each(|p| answer(d, p, NOT_KNOWN));
        let mut w = Desk::new(d);
        let split = |w: &mut Desk| {
            w.app.apply(&w.ctx, vec![Action::ToggleSplit]);
            w.draw(vec![]);
        };
        let ask = |w: &mut Desk, part: &str| {
            w.app.apply(&w.ctx, vec![Action::Mount(1, part.into())]);
            w.until("the window asks", |w| w.says("Open anyway"));
            w.read();
        };
        split(&mut w);
        let left = w.dir();
        ask(&mut w, "sdc1");
        w.click("Open anyway", 1);
        w.until("it is open on the right", |w| w.dir_in(1) == d.join("media/sdc1"));
        assert_eq!(w.dir(), left);
        // the right pane is closed while the question is open
        ask(&mut w, "sdc2");
        split(&mut w);
        w.click("Open anyway", 1);
        w.until("it is open in the only one", |w| w.dir() == d.join("media/sdc2"));
    });
}

/// Cloud drives of these names, off, as Settings adds and mounts them: their folders. The stand-ins write down what is asked of
/// rclone and systemctl; that one starts nothing.
fn cloud_drives<const N: usize>(d: &Path, names: [&str; N]) -> [PathBuf; N] {
    for (name, ends) in [("rclone", 0), ("systemctl", 1)] {
        let p = d.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho \"{name} $*\" >> \"${APART}/calls\"\nexit {ends}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(d.join("bin/fusermount3"), "").unwrap();
    // (with no disk listed Minos shows what is mounted on the computer that runs the test, once each of those has said how full it is)
    std::fs::write(d.join("disks.json"), format!(r#"{{"blockdevices":[{OWN}]}}"#)).unwrap();
    let paths = cd::Paths::user();
    let drive = |name| cd::Kind::Remote { provider: "drive".into(), mount: cd::default_mount(&paths.home, name) };
    let drives = names.map(|name| cd::Drive { name: name.into(), kind: drive(name) });
    cd::save(&paths, &drives).unwrap();
    drives.map(|drive| {
        cd::write_unit(&paths, &drive, &d.join("bin/rclone"), &d.join("bin/fusermount3")).unwrap();
        std::fs::create_dir_all(drive.path()).unwrap();
        drive.path().into()
    })
}

/// That one is mounted from now on.
fn cloud_is_on(d: &Path, name: &str, at: &Path) {
    let table = std::fs::read_to_string(d.join("mountinfo")).unwrap();
    std::fs::write(d.join("mountinfo"), format!("{table}60 25 0:60 / {} rw - fuse.rclone {name}: rw\n", at.display())).unwrap();
}

#[test]
fn what_is_not_in_a_cloud_drive_yet_is_said_under_its_row() {
    use std::io::{Read, Write};
    apart("what_is_not_in_a_cloud_drive_yet_is_said_under_its_row", |d| {
        let [work, _] = cloud_drives(d, ["work", "mail"]);
        std::fs::write(work.join("a.txt"), "saved while it was off").unwrap();
        let mut w = Desk::new(d);
        w.until("a file waits for it", |w| w.says("1 file not in work yet"));
        assert!(!w.says("not in mail yet"), "nothing waits for that one");
        w.click("1 file not in work yet", 1);
        w.until("it is listed", |w| w.says("Not in work yet") && w.says("a.txt") && w.says("Waits for the drive"));
        w.click("Open folder", 1);
        assert_eq!(w.dir(), work);
        assert!(!w.says("Waits for the drive"), "the list is closed then");
        assert!(w.calls().is_empty(), "no program is asked: {:?}", w.calls());

        // the next start sets it aside, and then the cloud refuses another one
        let aside = d.join("home/.local/share/minos/cloud-waiting/work");
        std::fs::create_dir_all(aside.join("saved 2026-12-23 09.00.00")).unwrap();
        std::fs::rename(work.join("a.txt"), aside.join("saved 2026-12-23 09.00.00/a.txt")).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(d.join("run/yggdrasil-cloud-work.sock")).unwrap();
        std::thread::spawn(move || {
            for mut s in socket.incoming().flatten() {
                let _ = s.read(&mut [0; 1024]);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n{\"queue\":[{\"id\":1,\"name\":\"b.txt\",\"tries\":2}]}");
            }
        });
        cloud_is_on(d, "work", &work);
        w.until("two files wait", |w| w.says("2 files wait, 1 failed"));
        w.click("2 files wait, 1 failed", 1);
        w.until("both are listed", |w| w.says("b.txt") && w.says("Waits for its turn") && w.says("Retry"));
        w.click("Open folder", 1);
        assert_eq!(w.dir(), aside.join("saved 2026-12-23 09.00.00"));
        assert_eq!(w.calls(), ["rclone about work: --json --ask-password=false"], "as for any drive that is on");
    });
}

/// What the line under the drive and the bottom bar say.
#[test]
fn what_was_stopped_or_saved_once_more_is_not_counted() {
    use cloudside::tests::counts;
    use minos_core::{drives::CloudDrive, uploads};
    use std::io::{Read, Write};
    apart("what_was_stopped_or_saved_once_more_is_not_counted", |d| {
        let [work] = cloud_drives(d, ["work"]);
        let systemctl = "#!/bin/sh\nprintf 'Id=yggdrasil-cloud-work.service\\nActiveState=inactive\\nUnitFileState=\\n'\n";
        transfers::tests::script(&d.join("bin/systemctl"), systemctl);
        for (part, text) in [("vfs", "text"), ("vfsMeta", r#"{"Size":4,"Rs":[{"Pos":0,"Size":4}],"Fingerprint":"","Dirty":true}"#)] {
            let at = d.join("home/.cache/rclone").join(part).join("work");
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("a.txt"), text).unwrap();
        }
        let drive = cd::load(&cd::Paths::user()).remove(0);
        let stop = || {
            let cloud = CloudDrive::new(drive.clone()).unwrap();
            uploads::keep_here(&cloud, &uploads::list(&cloud, true).uploads[0]).unwrap();
        };
        assert_eq!(counts(&drive, None, [&|| {}, &stop]), [(1, 0), (0, 0)]);

        // a program saves b.txt again while the last save of it goes up, and the cloud refuses c.txt
        let socket = std::os::unix::net::UnixListener::bind(d.join("run/yggdrasil-cloud-work.sock")).unwrap();
        std::thread::spawn(move || {
            for mut s in socket.incoming().flatten() {
                let mut asked = [0; 1024];
                let n = s.read(&mut asked).unwrap();
                let says = if String::from_utf8_lossy(&asked[..n]).starts_with("POST /vfs/queue ") {
                    r#"{"queue":[{"id":1,"name":"b.txt","tries":2,"uploading":true},{"id":2,"name":"c.txt","tries":1}]}"#
                } else {
                    r#"{"transferred":[{"name":"b.txt","error":"context canceled"},{"name":"c.txt","error":"no such host"}]}"#
                };
                let _ = write!(s, "HTTP/1.0 200 OK\r\n\r\n{says}");
            }
        });
        assert_eq!(counts(&drive, Some(&work), [&|| {}, &|| {}]), [(1, 1), (2, 1)], "one that takes longer waits");
    });
}

/// The gallery read every picture of a cloud drive, and so downloaded all of them.
#[test]
fn the_gallery_downloads_no_picture_of_a_cloud_drive() {
    apart("the_gallery_downloads_no_picture_of_a_cloud_drive", |d| {
        let [work, _] = cloud_drives(d, ["work", "mail"]);
        let proton = d.join("home/ProtonDrive");
        std::fs::create_dir_all(&proton).unwrap();
        for (at, name) in [(&proton, "proton"), (&work, "work")] {
            cloud_is_on(d, name, at);
            let [files, records] = ["vfs", "vfsMeta"].map(|dir| d.join("home/.cache/rclone").join(dir).join(name));
            std::fs::create_dir_all(&files).unwrap();
            std::fs::create_dir_all(&records).unwrap();
            for (n, missing) in [("whole.png", Some(0)), ("part.png", Some(20)), ("cloud.png", None)] {
                image::RgbImage::from_pixel(60, 20, image::Rgb([200, 30, 30])).save(at.join(n)).unwrap();
                let Some(missing) = missing else { continue };
                let here = std::fs::copy(at.join(n), files.join(n)).unwrap() - missing;
                std::fs::write(records.join(n), format!(r#"{{"Rs":[{{"Pos":0,"Size":{here}}}],"Dirty":false}}"#)).unwrap();
            }
        }
        let mut w = Desk::new(d);
        w.app.st.drive_status = false; // the marks are no matter in this
        let ctx = w.ctx.clone();
        let made = || thumbs::with(&ctx, |t| t.pictures()).into_iter().map(|(path, _)| path).collect::<Vec<_>>();
        w.app.apply(&ctx, vec![Action::SetView(0, ViewMode::Gallery), Action::Go(0, proton.clone())]);
        w.until("the one that is here is made small", |w| w.says("cloud.png") && made().len() == 1);
        w.app.apply(&ctx, vec![Action::Go(0, work.clone())]);
        w.until("so is that of another drive", |w| w.dir() == work && made().len() > 1);
        let until = Instant::now() + Duration::from_millis(300);
        w.until("some more frames", |_| Instant::now() > until);
        let mut whole = [proton.join("whole.png"), work.join("whole.png")];
        whole.sort();
        assert_eq!(made(), whole);
    });
}

/// A sync app's folder may have any name.
#[test]
fn a_folder_called_proton_drive_is_not_the_drive() {
    apart("a_folder_called_proton_drive_is_not_the_drive", |d| {
        let paths = cd::Paths::user();
        let path = paths.home.join("Synced");
        std::fs::create_dir_all(&path).unwrap();
        cd::save(&paths, &[cd::Drive { name: "Proton Drive".into(), kind: cd::Kind::Folder { path } }]).unwrap();
        let aside = d.join("home/.local/share/minos/proton-waiting/saved 2026-12-23 09-00-00");
        std::fs::create_dir_all(&aside).unwrap();
        std::fs::write(aside.join("a.txt"), "saved while it was off").unwrap();
        let mut w = Desk::new(d);
        let line = "1 file not in Proton Drive yet";
        w.until("a file waits for Proton Drive", |w| w.says(line));
        assert_eq!(w.words.iter().filter(|(words, ..)| words == line).count(), 1, "{:?}", w.words);
    });
}

#[test]
fn a_cloud_drive_that_stays_off_says_why() {
    apart("a_cloud_drive_that_stays_off_says_why", |d| {
        let [work] = cloud_drives(d, ["work"]);
        std::fs::write(d.join("run/yggdrasil-cloud-work.why"), "~/Cloud/work is not empty.\n").unwrap();
        let mut w = Desk::new(d);
        let rest_on = |w: &mut Desk, words: &str| {
            let at = w.words.iter().find(|(w, ..)| w == words).unwrap().1.center();
            w.draw(vec![egui::Event::PointerMoved(at)]);
        };
        rest_on(&mut w, "work");
        w.until("its row says why", |w| w.says("Google Drive: ~/Cloud/work is not empty."));
        w.click("work", 1);
        w.until("so does Mount", |w| w.says("could not mount work: ~/Cloud/work is not empty."));
        // the person emptied the folder and mounted it by hand
        cloud_is_on(d, "work", &work);
        // right after a click no tooltip shows
        std::thread::sleep(Duration::from_millis(200));
        rest_on(&mut w, "Places");
        rest_on(&mut w, "work");
        w.until("it is on", |w| w.says("Google Drive: Mounted"));
    });
}
