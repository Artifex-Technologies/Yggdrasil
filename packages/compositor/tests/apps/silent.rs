//! A compositor that is busy and answers nothing for a while (YGG-815): the panel draws on and the screenshot picker shows its picture,
//! and what hangs on an answer is done when that has come. The pictures go to the real compositor. What a program asks it goes
//! through a stand-in for its control socket, which can keep silent.

use super::words::Desk;
use super::*;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, Ordering};

/// As long as the compositor is silent at least: the old way gave every question two seconds, and then drew on.
const LONG_SILENCE: Duration = Duration::from_secs(5);

/// The display the programs under test are on: the compositor's own, with this stand-in's control socket.
const DISPLAY: (&str, &str) = ("WAYLAND_DISPLAY", "silent");

struct Silent {
    silent: Arc<AtomicBool>,
    /// What was asked by who gave up waiting for an answer.
    given_up: Arc<Mutex<Vec<String>>>,
    since: Instant,
}

impl Silent {
    /// Silent from the start.
    fn before(comp: &Compositor) -> Silent {
        let run = comp.wayland.parent().unwrap();
        std::os::unix::fs::symlink(&comp.wayland, run.join("silent")).unwrap();
        let listener = UnixListener::bind(run.join("yggdrasil-compositor-silent.ctl")).unwrap();
        let (silent, given_up) = (Arc::new(AtomicBool::new(true)), Arc::new(Mutex::new(vec![])));
        let (ctl, still, gone) = (comp.ctl.clone(), silent.clone(), given_up.clone());
        std::thread::spawn(move || {
            for asker in listener.incoming().map_while(Result::ok) {
                let (ctl, still, gone) = (ctl.clone(), still.clone(), gone.clone());
                std::thread::spawn(move || {
                    let mut question = String::new();
                    // (the night light has a thread of its own, and two seconds)
                    if Silent::pass(asker, &mut question, &ctl, &still).is_none() && !question.starts_with("ctm ") {
                        gone.lock().unwrap().push(question);
                    }
                });
            }
        });
        Silent { silent, given_up, since: Instant::now() }
    }

    /// Hands a question on and what is answered back, but not while it is silent. None: the one who asked was gone before that.
    fn pass(asker: UnixStream, question: &mut String, ctl: &Path, still: &AtomicBool) -> Option<()> {
        let mut asker = BufReader::new(asker);
        asker.read_line(question).ok()?;
        asker.get_ref().set_read_timeout(Some(Duration::from_millis(20))).ok()?;
        let mut waits = || {
            while still.load(Ordering::SeqCst) {
                // (nothing more is asked on it: an end is that of the one who asked)
                if matches!(asker.read_line(&mut String::new()), Ok(0)) {
                    return None;
                }
            }
            Some(())
        };
        waits()?;
        let mut compositor = UnixStream::connect(ctl).ok()?;
        compositor.write_all(question.as_bytes()).ok()?;
        let mut to = asker.get_ref().try_clone().ok()?;
        let mut said = [0; 4096];
        // (`watch` goes on until one of them ends)
        while let Ok(n @ 1..) = compositor.read(&mut said) {
            let mut asker = asker.get_ref();
            while still.load(Ordering::SeqCst) {
                if matches!(asker.read(&mut [0; 1]), Ok(0)) {
                    return None;
                }
            }
            if to.write_all(&said[..n]).is_err() {
                break;
            }
        }
        Some(())
    }

    fn silent_again(&mut self) {
        self.silent.store(true, Ordering::SeqCst);
        self.since = Instant::now();
    }

    /// It has been silent for this long, and nobody has given up on it: what was seen until now was there without an answer.
    fn for_so_long(&self, time: Duration, log: &str) {
        std::thread::sleep(time.saturating_sub(self.since.elapsed()));
        assert!(self.silent.load(Ordering::SeqCst));
        let given_up = self.given_up.lock().unwrap();
        assert!(given_up.is_empty(), "somebody waited for an answer and gave up: {given_up:?}\n{log}");
    }

    fn speaks(&self) {
        self.silent.store(false, Ordering::SeqCst);
    }
}

/// The panel behind such a compositor, which is silent as it starts.
fn behind(screens: &[&str], panel: &Path, conf: &str, setup: impl FnOnce(&Path)) -> (Asked, Silent) {
    let comp = Compositor::start_with(screens, |dir| {
        let home = dir.join("home/.config/yggdrasil");
        std::fs::write(home.join("panel.conf"), conf).unwrap();
        std::fs::write(home.join("dock"), NOTHING_PINNED).unwrap();
        std::fs::write(home.join("wallpaper"), NO_PICTURE).unwrap();
        std::fs::write(dir.join("ding.oga"), "x").unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::os::unix::fs::symlink("/usr/bin/fc-match", dir.join("bin/fc-match")).unwrap();
        setup(dir);
    });
    let silent = Silent::before(&comp);
    let (bus, eye) = (Bus::start(&comp.dir), Eye::new(&comp));
    let p = Asked::panel(&comp, &bus, panel, &[DISPLAY]);
    (Asked { p, eye, bus, comp }, silent)
}

/// It starts, shows a question and opens its list while the compositor says nothing. A press on the question does not answer it
/// meanwhile, for only the compositor knows how long the screen has shown it; it does once that is known, but not when that took so
/// long that nobody waits for it any more.
#[test]
fn the_panel_draws_on_while_the_compositor_keeps_silent() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "a silent compositor");
    let (mut t, mut silent) = behind(ONE_SCREEN, &panel, NOTCH.conf, |_| {});
    let mut q = t.ask("Firewall", "Asked in silence", &ALLOW_OR_DENY);
    t.wait(10, "its pop-up", |t| t.has_buttons(&[3]));
    let (allow, deny) = (t.card_buttons()[0][0], t.card_buttons()[0][2]);
    t.click(allow);
    let pressed = Instant::now();
    t.panel_call(NOTCH.open);
    t.wait(5, "the list", |t| t.lists(NOTCH, 3));
    t.comp.must("key Escape");
    t.wait(5, "the list closed", |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
    t.panel_call(&["ToggleShortcuts"]);
    silent.for_so_long(LONG_SILENCE, &t.p.log());
    let sheet = |t: &Asked| layer(&t.comp.layers(), "yggdrasil-shortcuts").is_some_and(|l| l.size.0 > 0);
    assert!(t.waits(&mut q) && !sheet(&t), "neither answered nor shown without the compositor");

    // the press is forgotten after ten seconds. The shortcuts were asked for after it: they are there, so it was looked at
    silent.for_so_long(pressed.duration_since(silent.since) + Duration::from_secs(11), &t.p.log());
    silent.speaks();
    t.wait(10, "the shortcuts", sheet);
    std::thread::sleep(Duration::from_millis(500));
    assert!(t.waits(&mut q), "a press from long ago");
    t.panel_call(&["ToggleShortcuts"]);
    t.wait(5, "the shortcuts away", |t| !sheet(t) && t.has_buttons(&[3]));
    std::thread::sleep(3 * SEEN);

    silent.silent_again();
    // (the first of several presses is the answer)
    [allow, deny, allow].iter().for_each(|button| t.click(*button));
    silent.for_so_long(Duration::from_secs(3), &t.p.log());
    assert!(t.waits(&mut q), "it is not known how long the question was in sight");
    silent.speaks();
    t.answer(&mut q, "allow");
    t.wait(5, "its pop-up gone", |t| !t.pops_up());
}

/// What is asked for meanwhile comes once the compositor has answered: a new desktop, the shortcuts on the screen in use, the zones
/// for the window in front.
#[test]
fn what_a_silent_compositor_is_asked_is_done_later() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "asked of a silent compositor");
    let (mut t, mut silent) = behind(&["--outputs", "2", "--size", "1600x900"], &panel, NOTCH.conf, |_| {});
    silent.speaks();
    let mut c = t.comp.connect();
    let w = c.window("test.terminal", "Terminal");
    c.draw(&w, (640, 400), 0xff20_20c0);
    t.comp.wait(10, "the window", |x| x.window("test.terminal").is_some_and(|w| w.rect().2 > 0));
    let shows = |t: &Asked, ns: &str| layer(&t.comp.layers(), ns).is_some_and(|l| l.size.0 > 0);

    silent.silent_again();
    t.panel_call(&["ZonesPick"]);
    t.tell("Drawn meanwhile", &[]);
    t.wait(5, "a pop-up", |t| t.pops_up());
    t.wait(5, "gone after its time", |t| !t.pops_up());
    silent.for_so_long(LONG_SILENCE, &t.p.log());
    assert!(!shows(&t, "yggdrasil-popup"));
    silent.speaks();
    t.wait(10, "the zones", |t| shows(t, "yggdrasil-popup"));
    t.panel_call(&["ZonesPick"]);
    t.wait(5, "the zones away", |t| !shows(t, "yggdrasil-popup"));

    silent.silent_again();
    // (the "+" after the one desktop there is)
    t.click((81, 14));
    t.panel_call(&["ToggleShortcuts"]);
    t.tell("And again", &[]);
    t.wait(5, "a pop-up", |t| t.pops_up());
    silent.for_so_long(LONG_SILENCE, &t.p.log());
    assert!(t.comp.must("workspace") == ["1"] && !shows(&t, "yggdrasil-shortcuts"));
    silent.speaks();
    t.wait(10, "the new desktop and the shortcuts", |t| t.comp.must("workspace") == ["2"] && shows(t, "yggdrasil-shortcuts"));
}

/// The network and Bluetooth come from other programs: what these say is in the bar while the compositor says nothing (YGG-829).
#[test]
fn the_bar_knows_the_network_while_the_compositor_keeps_silent() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the network in silence");
    let (mut t, silent) = behind(ONE_SCREEN, &panel, NOTCH.conf, |dir| {
        // an adapter that is found once the bar was looked at without it
        let (there, sleep) = (dir.join("adapter"), "/usr/bin/sleep 0.1");
        let find = format!("while ! [ -e '{}' ]; do {sleep}; done", there.display());
        let show = format!("#!/bin/sh\n[ \"$3\" = show ] || exit 0\n{find}\necho 'Controller AA:BB'\necho ' Powered: yes'\n");
        write_script(&dir.join("bin/timeout"), &show);
    });
    // how far the pills at the bar's right end reach to the left
    let reach = |t: &Asked| {
        let p = t.eye.look((1000, 4, 600, 20));
        (0..600).find(|x| (0..20).any(|y| p.at(*x, y) != p.at(0, y))).unwrap_or(600)
    };
    t.wait(10, "the bar with its clock", |t| reach(t) < 600);
    std::thread::sleep(Duration::from_secs(1));
    let before = reach(&t);
    std::fs::write(t.comp.dir.join("adapter"), "").unwrap();
    // (the clock's next minute moves them less than that)
    t.wait(10, "Bluetooth beside the network", |t| reach(t) + 15 < before);
    silent.for_so_long(LONG_SILENCE, &t.p.log());
}

/// The frozen picture is there without the compositor, and an area of it can be taken. A click waits until it is known where the windows
/// are, and takes the one it was on, wherever the pointer is by then.
#[test]
fn the_picker_shows_its_picture_while_the_compositor_keeps_silent() {
    let _l = limit(120, "a picture in silence");
    let Some(d) = Desk::with("YGGDRASIL_TEST_SHOT_TOOL", "--text", "eng\\n", "words\n") else { return };
    let mut c = Client::connect(&d.comp.wayland);
    let w = c.window("letters", "Letters");
    c.draw(&w, (240, 100), 0xffffffff);
    d.comp.wait(10, "the window", |x| x.window("letters").is_some_and(|w| w.rect().2 > 0));
    let (x, y, ww, wh) = d.comp.window("letters").unwrap().rect();
    let silent = Silent::before(&d.comp);

    let mut app = d.choosing_on(&[DISPLAY]);
    d.comp.must(&format!("pointer {} {}", x + ww / 2, y + wh / 2));
    d.comp.must("click");
    d.comp.must("pointer 5 5");
    silent.for_so_long(LONG_SILENCE, &app.log());
    assert!(app.running() && layer(&d.comp.layers(), "yggdrasil-shot").is_some(), "the click waits: {}", app.log());
    for line in ["pointer 100 100", "press", "pointer 300 160", "release"] {
        d.comp.must(line);
    }
    assert_eq!(app.wait_exit(20), Some(0), "{}", app.log());
    assert_eq!(d.picture().0, (200 * 3 + 60, 60 * 3 + 60), "an area needs no answer");

    let mut app = d.choosing_on(&[DISPLAY]);
    d.comp.must(&format!("pointer {} {}", x + ww / 2, y + wh / 2));
    d.comp.must("click");
    d.comp.must("pointer 5 5");
    std::thread::sleep(Duration::from_secs(1));
    assert!(app.running(), "the click waits: {}", app.log());
    silent.speaks();
    assert_eq!(app.wait_exit(20), Some(0), "{}", app.log());
    assert_eq!(d.picture().0, ((ww * 3 + 60) as usize, (wh * 3 + 60) as usize), "the window that was clicked");
}
