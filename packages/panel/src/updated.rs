//! After an update: what is left for the person at the computer to do. It says three things, and takes each away once it is over:
//!   * An update after which this computer may not start again (`hold::note`): a critical notice with the command that repairs it, at
//!     each sign-in and as soon as it happens. It stays on screen until somebody puts it away.
//!   * One that could not finish a start-up file which this computer starts without: an ordinary notice, once.
//!   * The kernel or the NVIDIA driver was replaced (`yggdrasil_conf::restart`): a question with Restart and Later, once for each
//!     kernel that runs and is not installed any more and for each driver, and never while the first of the three is there. Restart does
//!     what it does in the start menu: a countdown that can be cancelled, then `yggdrasil-logout`, which waits for an update that began
//!     meanwhile.
//!
//! A few small files are looked at, at the sign-in and when a file comes or goes where the operating system puts its marks or pacman its
//! lock; in between nothing wakes. Only when there is something new to say is it asked whether a game runs or an update still holds the
//! computer, and then it waits for the end of either. What was said once is kept in ~/.local/state/yggdrasil/update-notices.json, so
//! signing in does not say it again.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use yggdrasil_conf::hold::{self, Answer, Left, What};
use yggdrasil_conf::restart::{self, Not, Wanted};

use crate::folders::{self, FolderWatch};
use crate::notify::{self, NMsg, Notif};
use crate::slideshow;

/// How soon something that waits for the end of an update is tried again, unless that end is seen in the folders.
const AGAIN: Duration = Duration::from_secs(15);
/// And something that waits for the end of a game, for a system that does not answer or for a place in the list.
const LATER: Duration = Duration::from_secs(slideshow::GAME_WAIT as u64);
/// How long after a start the ordinary note may take to come again: the operating system writes it anew once it has looked at the files
/// that the computer starts with. None by then means that there is nothing to repair any more.
const NOTE_COMES: Duration = Duration::from_secs(10 * 60);
/// How often it is looked when the folders cannot be watched (the inotify limit is reached).
const UNWATCHED: Duration = Duration::from_secs(60);
/// Several files come and go together.
const QUIET: Duration = Duration::from_millis(500);
/// What the links of these notices begin with. A click on one that opens (`Notif::opens`) brings Agora's Updates page, which says all
/// of it (`OPEN`).
const LINK: &str = "updates:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Broken,
    Left,
    Restart,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Broken, Kind::Left, Kind::Restart];

    /// Its name in a notice's link and in the file of what was said.
    fn name(self) -> &'static str {
        match self {
            Kind::Broken => "broken",
            Kind::Left => "left",
            Kind::Restart => "restart",
        }
    }

    fn of(n: &Notif) -> Option<Kind> {
        let name = n.link.strip_prefix(LINK)?;
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// Whether `n` is one of these: what a click on it opens is Agora's Updates page (`OPEN`).
pub fn is_one(n: &Notif) -> bool {
    Kind::of(n).is_some()
}

/// Whether `n` is a question that pops up through Do not disturb and over a full-screen window, as each program's does. The one about
/// the restart can wait: it stays in the list with its buttons.
pub fn cannot_wait(n: &Notif) -> bool {
    n.asks.is_some() && !is_restart(n)
}

/// Whether `n` is the question about the restart.
pub fn is_restart(n: &Notif) -> bool {
    Kind::of(n) == Some(Kind::Restart)
}

/// What starts for a click on one of these: Agora on its Updates page.
pub const OPEN: [&str; 3] = ["env", "AGORA_PAGE=updates", "agora"];

/// Whether button `i` of the question about the restart is Restart, its first. Later only puts it away.
pub fn restarts(i: usize) -> bool {
    i == 0
}

/// How things stand after the last update.
#[derive(Clone, Debug, PartialEq)]
struct Now {
    left: Option<Left>,
    restart: Option<Wanted>,
}

/// What the watch asks of the computer (the tests' stand-in answers with a made-up one).
trait Computer {
    fn now(&self) -> Now;
    fn game(&self) -> bool;
    /// Whether an update holds the computer.
    fn updating(&self) -> Answer;
    /// Whether packages are being changed, or will be again in a moment.
    fn changing(&self) -> Option<Not>;
    /// How long ago it was started.
    fn up(&self) -> Duration;
}

struct Real;

impl Computer for Real {
    fn now(&self) -> Now {
        Now { left: hold::left(), restart: restart::wanted() }
    }

    fn game(&self) -> bool {
        slideshow::game_running()
    }

    fn updating(&self) -> Answer {
        hold::ask_for(What::Shutdown, |h| h.update)
    }

    fn changing(&self) -> Option<Not> {
        restart::changing()
    }

    fn up(&self) -> Duration {
        Duration::from_secs(rustix::time::clock_gettime(rustix::time::ClockId::Boottime).tv_sec.unsigned_abs())
    }
}

/// Words a notice is known by: it is new when it has one that was not said.
type Words = Vec<String>;

impl Now {
    /// What is to be said, with the words each is known by. NOT: why no restart is proposed.
    fn says(&self, not: Option<Not>) -> Vec<(Kind, Words)> {
        let mut says = vec![];
        if let Some(Left { note, may_restart }) = &self.left {
            let kind = if *may_restart { Kind::Left } else { Kind::Broken };
            says.push((kind, vec![note.title.clone(), note.text.clone(), note.command.clone()]));
        }
        if let Some(wanted) = self.restart.as_ref().filter(|_| not != Some(Not::Broken)) {
            let first = self.left.as_ref().map(|_| "repair first".to_string());
            says.push((Kind::Restart, wanted.words().into_iter().chain(first).collect()));
        }
        says
    }

    fn notice(&self, kind: Kind) -> Option<Notif> {
        let (summary, body) = match kind {
            Kind::Restart => (restart::TITLE.into(), self.restart.as_ref()?.says(self.left.is_some())),
            _ => self.left.as_ref().map(|l| (l.note.title.clone(), l.body()))?,
        };
        let button = |(key, label): (&str, &str)| (key.to_string(), label.to_string());
        let (id, asks) = match kind {
            Kind::Left => (notify::next_id(), None),
            // these stay on screen until somebody has seen them
            Kind::Broken | Kind::Restart => notify::own_question(),
        };
        Some(Notif {
            id,
            app: "Software update".into(),
            entry: String::new(),
            icon: "agora".into(),
            summary,
            body,
            urgency: if kind == Kind::Broken { 2 } else { 1 },
            time: notify::now_secs(),
            actions: match kind {
                Kind::Restart => [("restart", "Restart"), ("later", "Later")].map(button).into(),
                _ => vec![button(("show", "Show in Agora"))],
            },
            link: [LINK, kind.name()].concat(),
            image: String::new(),
            sound: String::new(),
            asks,
            from: None,
            reply: String::new(),
        })
    }
}

/// One of these that is in the list, or was until it was put away.
struct Up {
    id: u32,
    kind: Kind,
    words: Words,
}

struct Watch {
    said: BTreeMap<Kind, Words>,
    up: Vec<Up>,
    file: PathBuf,
    /// What the file holds: it is written when that differs, and again later when a full drive had no room for it.
    saved: BTreeMap<Kind, Words>,
    /// Whether there was a note since the sign-in.
    noted: bool,
}

impl Watch {
    /// `kept`: these in the list as it was kept from before.
    fn load(file: PathBuf, kept: Vec<(u32, Kind)>) -> Watch {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let mut read: BTreeMap<String, Words> = serde_json::from_str(&text).unwrap_or_default();
        let said: BTreeMap<Kind, Words> = Kind::ALL.into_iter().filter_map(|k| Some((k, read.remove(k.name())?))).collect();
        let up = kept.into_iter().map(|(id, kind)| Up { id, kind, words: said.get(&kind).cloned().unwrap_or_default() }).collect();
        Watch { saved: said.clone(), said, up, file, noted: false }
    }

    /// What is kept of what was said: a computer that may not start again is said at every sign-in.
    fn to_keep(&self) -> BTreeMap<Kind, Words> {
        self.said.iter().filter(|(k, _)| **k != Kind::Broken).map(|(k, w)| (*k, w.clone())).collect()
    }

    fn save(&mut self) {
        let keep = self.to_keep();
        if keep == self.saved {
            return;
        }
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let named: BTreeMap<&str, &Words> = keep.iter().map(|(k, w)| (k.name(), w)).collect();
        let tmp = self.file.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::json!(named).to_string()).is_ok() && std::fs::rename(&tmp, &self.file).is_ok() {
            self.saved = keep;
        }
    }

    /// When to look again by itself: something waits to be said, or the operating system's note may still come.
    fn look(&mut self, pc: &dyn Computer, send: &mut dyn FnMut(NMsg)) -> Option<Duration> {
        let now = pc.now();
        let not = now.restart.as_ref().and_then(|_| restart::not_now(now.left.as_ref(), || pc.changing()));
        let says = now.says(not);
        self.noted |= now.left.is_some();
        let comes = self.note_comes(pc);
        self.forget(&says, comes.is_some(), send);
        let waits = self.say(pc, &now, not, says, send);
        self.save();
        waits.into_iter().chain(comes).min()
    }

    /// The ordinary notice was said before, and the computer was started only now: how long its note may still take to come again.
    fn note_comes(&self, pc: &dyn Computer) -> Option<Duration> {
        (self.said.contains_key(&Kind::Left) && !self.noted)
            .then(|| NOTE_COMES.checked_sub(pc.up()))
            .flatten()
            .filter(|rest| !rest.is_zero())
    }

    /// What is over is taken away, also during a game, and would be said again if it came again. NOTE_COMES: the ordinary notice may not
    /// be over.
    fn forget(&mut self, says: &[(Kind, Words)], note_comes: bool, send: &mut dyn FnMut(NMsg)) {
        let said = &mut self.said;
        self.up.retain(|up| {
            let there = says.iter().any(|(kind, words)| (kind, words) == (&up.kind, &up.words));
            let stays = there || note_comes && up.kind == Kind::Left;
            if !stays {
                // (what is left of it is said in its place: nobody may have answered yet)
                said.remove(&up.kind);
                send(NMsg::Close(up.id));
            }
            stays
        });
        self.said.retain(|kind, said| {
            if note_comes && *kind == Kind::Left {
                return true;
            }
            let words = says.iter().find(|(k, _)| k == kind).map(|(_, words)| words);
            said.retain(|w| words.is_some_and(|words| words.contains(w)));
            !said.is_empty()
        });
    }

    /// What is new is said, unless a game runs or the update is not over. When to try again, if something waits for that.
    fn say(
        &mut self,
        pc: &dyn Computer,
        now: &Now,
        not: Option<Not>,
        says: Vec<(Kind, Words)>,
        send: &mut dyn FnMut(NMsg),
    ) -> Option<Duration> {
        let is_new = |(kind, words): &(Kind, Words)| words.iter().any(|w| !self.said.get(kind).is_some_and(|said| said.contains(w)));
        let mut new: Vec<(Kind, Words)> = says.into_iter().filter(is_new).collect();
        let mut waits = None;
        if not.is_some() && new.iter().any(|(kind, _)| *kind == Kind::Restart) {
            new.retain(|(kind, _)| *kind != Kind::Restart);
            waits = (not == Some(Not::Agora)).then_some(AGAIN);
        }
        if new.is_empty() {
            return waits;
        }
        if pc.game() {
            return Some(LATER);
        }
        let answer = pc.updating();
        // (the note is written before the hold goes: it may have come since it was looked for)
        if matches!(answer, Answer::Held(_)) || pc.now() != *now {
            return Some(AGAIN);
        }
        for (kind, words) in new {
            // a system that does not answer may be the one that the update broke
            if answer == Answer::Silent && kind != Kind::Broken {
                waits = waits.or(Some(LATER));
                continue;
            }
            let Some(notice) = now.notice(kind) else { continue };
            let id = notice.id;
            // only what the list has was said: a panel that ends before that leaves it to the next one
            let (kept, listed) = std::sync::mpsc::channel();
            send(NMsg::Alert(Box::new(notice), kept));
            if listed.recv().is_err() {
                waits = waits.or(Some(LATER));
                continue;
            }
            self.up.push(Up { id, kind, words: words.clone() });
            self.said.insert(kind, words);
        }
        waits
    }
}

/// These folders, watched for a file that comes, goes or is written. None where that cannot be (the inotify limit is reached).
fn watched(folders: Vec<PathBuf>) -> Option<FolderWatch> {
    use rustix::fs::inotify::WatchFlags as W;
    FolderWatch::new(folders, W::CREATE | W::CLOSE_WRITE | W::MOVED_TO | W::MOVED_FROM | W::DELETE).ok()
}

/// When to look again though no file came or went.
fn next(waits: Option<Duration>, watched: bool) -> Option<Duration> {
    waits.into_iter().chain((!watched).then_some(UNWATCHED)).min()
}

/// `list`: the notifications as they were kept from before.
pub fn spawn<'a>(tx: calloop::channel::Sender<NMsg>, list: impl Iterator<Item = &'a Notif>) {
    let kept = list.filter_map(|n| Some((n.id, Kind::of(n)?))).collect();
    std::thread::spawn(move || {
        let note = hold::note_place().0;
        // (before the first look, so that nothing is missed between the two)
        let mut folders = watched(restart::folders().into_iter().chain(note.parent().map(PathBuf::from)).collect());
        let mut watch = Watch::load(yggdrasil_conf::dirs::state().join("update-notices.json"), kept);
        loop {
            let waits = watch.look(&Real, &mut |m| {
                let _ = tx.send(m);
            });
            if folders::wait(folders.as_ref().map(FolderWatch::fd), None, next(waits, folders.is_some())).0 {
                std::thread::sleep(QUIET);
                folders.as_mut().map(FolderWatch::changed);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use yggdrasil_conf::hold::{Hold, Note};

    /// A made-up computer. It counts how often it was asked whether a game runs and whether an update holds.
    struct Fake {
        now: RefCell<Now>,
        /// How things stand from the second look on, when that is another way.
        then: RefCell<Option<Now>>,
        game: Cell<bool>,
        updating: RefCell<Answer>,
        changing: Cell<Option<Not>>,
        up: Cell<Duration>,
        asked: Cell<u32>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                now: RefCell::new(Now { left: None, restart: None }),
                then: RefCell::default(),
                game: Cell::default(),
                updating: RefCell::new(Answer::Free),
                changing: Cell::default(),
                up: Cell::new(Duration::from_secs(3 * 3600)),
                asked: Cell::default(),
            }
        }

        fn left(&self, left: Option<Left>) {
            self.now.borrow_mut().left = left;
        }

        fn restart(&self, kernel: Option<&str>, driver: Option<&str>) {
            let wanted = Wanted { kernel: kernel.map(String::from), driver: driver.map(String::from) };
            self.now.borrow_mut().restart = (!wanted.words().is_empty()).then_some(wanted);
        }

        fn updates(&self) {
            *self.updating.borrow_mut() =
                Answer::Held(vec![Hold { who: hold::UPDATE.into(), why: String::new(), uid: 0, update: true, far: None }]);
        }
    }

    impl Computer for Fake {
        fn now(&self) -> Now {
            let now = self.now.borrow().clone();
            if let Some(then) = self.then.take() {
                self.now.replace(then);
            }
            now
        }

        fn game(&self) -> bool {
            self.asked.set(self.asked.get() + 1);
            self.game.get()
        }

        fn updating(&self) -> Answer {
            self.asked.set(self.asked.get() + 1);
            self.updating.borrow().clone()
        }

        fn changing(&self) -> Option<Not> {
            self.changing.get()
        }

        fn up(&self) -> Duration {
            self.up.get()
        }
    }

    fn note(text: &str, may_restart: bool) -> Option<Left> {
        let title = if may_restart { "Some start-up files are not finished" } else { "This computer may not start again" };
        Some(Left { note: Note { title: title.into(), text: text.into(), command: "run0 made-up repair".into() }, may_restart })
    }

    /// A state folder of the test's own.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("yggdrasil-updated-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Dir(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("state/update-notices.json")
        }

        /// A sign-in, with these notices still in the list.
        fn watch(&self, kept: &[&Notif]) -> Watch {
            Watch::load(self.file(), kept.iter().map(|n| (n.id, Kind::of(n).unwrap())).collect())
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One look: the notices that came, and the numbers of those taken away. Nothing waits after it.
    fn look(w: &mut Watch, pc: &Fake) -> (Vec<Notif>, Vec<u32>) {
        let (came, went, waits) = looks(w, pc);
        assert_eq!(waits, None, "the next look comes only when a file does");
        (came, went)
    }

    /// One look that says nothing and has something wait: when it is looked again.
    fn waits(w: &mut Watch, pc: &Fake) -> Duration {
        let (came, went, waits) = looks(w, pc);
        assert_eq!((came, went), (vec![], vec![]));
        waits.expect("something waits")
    }

    fn looks(w: &mut Watch, pc: &Fake) -> (Vec<Notif>, Vec<u32>, Option<Duration>) {
        let (mut came, mut went) = (vec![], vec![]);
        let waits = w.look(pc, &mut |m| match m {
            NMsg::Alert(n, kept) => {
                came.push(*n);
                // (a full drive keeps the list from being written: it has the notice all the same)
                kept.send(false).unwrap();
            }
            NMsg::Close(id) => went.push(id),
            _ => panic!("nothing else is sent"),
        });
        (came, went, waits)
    }

    /// One look that brings one notice and takes none away.
    fn one(w: &mut Watch, pc: &Fake) -> Notif {
        let (mut came, went) = look(w, pc);
        assert_eq!((came.len(), went), (1, vec![]));
        came.remove(0)
    }

    fn labels(n: &Notif) -> Vec<&str> {
        notify::toast_actions(n).iter().map(|(_, l)| l.as_str()).collect()
    }

    #[test]
    fn after_an_update_with_a_new_kernel_it_is_asked_once() {
        let (dir, pc) = (Dir::new("once"), Fake::new());
        let mut w = dir.watch(&[]);
        assert_eq!(look(&mut w, &pc), (vec![], vec![]));
        assert_eq!(pc.asked.get(), 0, "nothing to say, so nobody is asked anything");
        assert!(!dir.file().exists(), "and nothing is written");
        pc.restart(Some("7.3.8-1"), None);
        let n = one(&mut w, &pc);
        assert_eq!((n.summary.as_str(), n.urgency, labels(&n)), ("Restart to finish the update", 1, vec!["Restart", "Later"]));
        assert!(n.asks.is_some() && is_restart(&n) && is_one(&n), "a question that stays until it is answered");
        assert_eq!([0, 1].map(restarts), [true, false]);
        let asked = pc.asked.get();
        assert_eq!(look(&mut w, &pc), (vec![], vec![]), "once");
        // the next sign-in without a restart in between: what is in the list stays, and nothing is asked again
        let mut w = dir.watch(&[&n]);
        assert_eq!(look(&mut w, &pc), (vec![], vec![]));
        assert_eq!(pc.asked.get(), asked, "nothing new to say");
        // after a restart with a kernel that the next update replaced
        pc.restart(Some("7.3.9-1"), None);
        let (came, went) = look(&mut w, &pc);
        assert_eq!((came.len(), went), (1, vec![n.id]), "it is asked anew, in place of the old one");
        // the restart
        pc.restart(None, None);
        let mut w = dir.watch(&[&came[0]]);
        assert_eq!(look(&mut w, &pc), (vec![], vec![came[0].id]));
        assert_eq!(std::fs::read_to_string(dir.file()).unwrap(), "{}", "nothing of it is kept");
    }

    #[test]
    fn a_new_graphics_driver_asks_too_and_both_are_one_question() {
        let (dir, pc) = (Dir::new("driver"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.restart(None, Some("620.90"));
        let driver = one(&mut w, &pc);
        assert!(driver.body.contains("graphics driver") && !driver.body.contains("kernel"), "{}", driver.body);
        pc.restart(Some("7.3.8-1"), Some("620.90"));
        let (came, went) = look(&mut w, &pc);
        assert_eq!((came.len(), went), (1, vec![driver.id]));
        assert!(came[0].body.contains("kernel") && came[0].body.contains("graphics driver"), "{}", came[0].body);
        // the kernel that runs was installed again: the driver alone is asked about, in the place of both
        pc.restart(None, Some("620.90"));
        let (driver, went) = look(&mut w, &pc);
        assert_eq!((driver.len(), went), (1, vec![came[0].id]));
        assert!(!driver[0].body.contains("kernel"), "{}", driver[0].body);
        assert_eq!(look(&mut w, &pc), (vec![], vec![]));
        // the next panel, with what is left of a question that somebody put away: it was answered
        pc.restart(Some("7.3.8-1"), Some("620.90"));
        assert_eq!(look(&mut w, &pc).0.len(), 1);
        pc.restart(None, Some("620.90"));
        assert_eq!(look(&mut dir.watch(&[]), &pc), (vec![], vec![]));
        pc.restart(Some("7.3.8-1"), Some("620.90"));
        assert_eq!(look(&mut dir.watch(&[]), &pc).0.len(), 1, "a kernel beside it is new, also one that was gone");
    }

    /// The question says what has to be repaired first only for as long as that is so.
    #[test]
    fn the_question_follows_the_repair() {
        let (dir, pc) = (Dir::new("follows"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.restart(Some("7.3.8-1"), None);
        let alone = one(&mut w, &pc);
        pc.left(note("Some start-up files.", true));
        let (came, went) = look(&mut w, &pc);
        assert_eq!((came.len(), went), (2, vec![alone.id]));
        assert!(is_restart(&came[1]) && came[1].body.contains("do that first"), "{}", came[1].body);
        assert_eq!(look(&mut dir.watch(&[&came[0], &came[1]]), &pc), (vec![], vec![]), "nor again at the next sign-in");
        pc.left(None);
        let (again, went) = look(&mut w, &pc);
        assert_eq!((again.len(), went), (1, vec![came[0].id, came[1].id]));
        assert_eq!(again[0].body, alone.body);
    }

    #[test]
    fn a_computer_that_may_not_start_again_is_said_at_every_sign_in() {
        let (dir, pc) = (Dir::new("broken"), Fake::new());
        pc.left(note("The kernel is only half installed.", false));
        let mut w = dir.watch(&[]);
        let n = one(&mut w, &pc);
        assert_eq!((n.summary.as_str(), n.urgency, labels(&n)), ("This computer may not start again", 2, vec!["Show in Agora"]));
        assert!(
            n.body.starts_with("Don't restart or shut down yet. To fix this, run this command in a terminal: run0 made-up"),
            "{}",
            n.body
        );
        assert!(n.asks.is_some() && is_one(&n) && !is_restart(&n), "it stays until somebody has seen it");
        assert_eq!(look(&mut w, &pc), (vec![], vec![]), "once at each");
        let mut w = dir.watch(&[&n]);
        let (came, went) = look(&mut w, &pc);
        assert_eq!((came.len(), went), (1, vec![n.id]), "at the next sign-in anew, in place of the old one");
        // another note, then none
        pc.left(note("The start-up files are missing.", false));
        let (next, went) = look(&mut w, &pc);
        assert_eq!((next.len(), went), (1, vec![came[0].id]));
        pc.left(None);
        assert_eq!(look(&mut w, &pc), (vec![], vec![next[0].id]));
        pc.left(note("The start-up files are missing.", false));
        assert_eq!(look(&mut w, &pc).0.len(), 1, "the same again later is new");
    }

    #[test]
    fn beside_a_computer_that_may_not_start_again_nobody_proposes_a_restart() {
        let (dir, pc) = (Dir::new("beside"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.restart(Some("7.3.8-1"), None);
        let question = one(&mut w, &pc);
        pc.left(note("Half installed.", false));
        let (came, went) = look(&mut w, &pc);
        assert_eq!((came.iter().map(|n| n.urgency).collect::<Vec<_>>(), went), (vec![2], vec![question.id]));
        // repaired: now the restart can be asked for, although it was before
        pc.left(None);
        let (again, went) = look(&mut w, &pc);
        assert_eq!((again.len(), went), (1, vec![came[0].id]));
        assert!(is_restart(&again[0]));
    }

    #[test]
    fn an_update_that_lets_the_computer_start_is_said_once_and_calmly() {
        let (dir, pc) = (Dir::new("mild"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.left(note("Some programs may be only half updated.", true));
        pc.restart(Some("7.3.8-1"), None);
        let (came, went) = look(&mut w, &pc);
        assert_eq!((came.len(), went), (2, vec![]), "the restart may be asked for beside it");
        let (n, question) = (&came[0], &came[1]);
        assert_eq!((n.summary.as_str(), n.urgency, labels(n)), ("Some start-up files are not finished", 1, vec!["Show in Agora"]));
        assert!(n.body.starts_with("You can still restart. To fix this"), "{}", n.body);
        assert!(n.asks.is_none() && !is_restart(n), "it goes by itself");
        assert!(is_restart(question) && question.body.ends_with("do that first, then restart."), "{}", question.body);
        let mut w = dir.watch(&[n, question]);
        assert_eq!(look(&mut w, &pc), (vec![], vec![]), "not again at the next sign-in");
        // the same update turns out worse: critical now
        pc.left(note("Some programs may be only half updated.", false));
        let (came, went) = look(&mut w, &pc);
        assert_eq!((came.len(), came[0].urgency, went), (1, 2, vec![n.id, question.id]));
    }

    /// That note is written anew some seconds after each start, for as long as it is so: a quick sign-in comes before it.
    #[test]
    fn a_note_that_comes_again_after_a_start_is_not_said_again() {
        let (dir, pc) = (Dir::new("comes"), Fake::new());
        let mild = || note("This computer starts with the kernel from before the update.", true);
        pc.left(mild());
        let n = one(&mut dir.watch(&[]), &pc);
        // a sign-in half a minute after a start: it stays in the list, and once more it is looked by itself
        pc.left(None);
        pc.up.set(Duration::from_secs(30));
        let mut w = dir.watch(&[&n]);
        assert_eq!(waits(&mut w, &pc), Duration::from_secs(9 * 60 + 30));
        pc.left(mild());
        assert_eq!(look(&mut w, &pc), (vec![], vec![]));
        // repaired: it goes at once, however short the time since the start
        pc.left(None);
        assert_eq!(look(&mut w, &pc), (vec![], vec![n.id]));
        pc.left(mild());
        let n = one(&mut w, &pc);
        // the same where nobody has it in the list any more, and at a later sign-in
        pc.left(None);
        waits(&mut dir.watch(&[]), &pc);
        // a computer that never had one waits for none
        let other = Dir::new("comes-to-none");
        assert_eq!(look(&mut other.watch(&[]), &pc), (vec![], vec![]));
        // and what else was said is not kept for it: the restart that was asked for is this start
        pc.up.set(Duration::from_secs(3 * 3600));
        pc.left(mild());
        pc.restart(Some("7.3.8-1"), None);
        let question = one(&mut dir.watch(&[&n]), &pc);
        pc.left(None);
        pc.restart(None, None);
        pc.up.set(Duration::from_secs(30));
        let (came, went, again) = looks(&mut dir.watch(&[&n, &question]), &pc);
        assert_eq!((came, went, again), (vec![], vec![question.id], Some(Duration::from_secs(9 * 60 + 30))));
        assert!(!std::fs::read_to_string(dir.file()).unwrap().contains("restart"));
        // no note by then, or another one: it is over
        pc.left(note("Half installed.", false));
        assert_eq!(look(&mut dir.watch(&[&n]), &pc).1, [n.id]);
        std::fs::write(dir.file(), r#"{"left":["x"]}"#).unwrap();
        pc.left(None);
        pc.up.set(NOTE_COMES);
        assert_eq!(look(&mut dir.watch(&[&n]), &pc), (vec![], vec![n.id]));
        assert_eq!(std::fs::read_to_string(dir.file()).unwrap(), "{}");
    }

    /// Agora installs the packages first and then builds the ones from the AUR, which can take long.
    #[test]
    fn no_restart_is_proposed_while_agora_still_works() {
        let (dir, pc) = (Dir::new("agora"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.changing.set(Some(Not::Pacman));
        pc.restart(Some("7.3.8-1"), None);
        assert_eq!(look(&mut w, &pc), (vec![], vec![]), "the end of pacman's lock is seen, also of one that was left behind");
        pc.changing.set(Some(Not::Agora));
        assert_eq!((waits(&mut w, &pc), pc.asked.get()), (AGAIN, 0), "and nobody is asked anything");
        pc.left(note("Half installed.", false));
        assert_eq!(one(&mut w, &pc).urgency, 2, "that a repair is needed can be said");
        pc.left(None);
        assert_eq!(looks(&mut w, &pc).2, Some(AGAIN));
        pc.changing.set(None);
        assert!(is_restart(&one(&mut w, &pc)));
        // what the update could not finish is said beside it, and the restart waits on
        let mild = Dir::new("agora-mild");
        let mut w = mild.watch(&[]);
        pc.changing.set(Some(Not::Agora));
        pc.left(note("Some programs may be only half updated.", true));
        // (logind does not answer: the sooner of the two waits)
        pc.updating.replace(Answer::Silent);
        assert_eq!(waits(&mut w, &pc), AGAIN);
        pc.updating.replace(Answer::Free);
        let (came, went, again) = looks(&mut w, &pc);
        assert_eq!((came.len(), went, again), (1, vec![], Some(AGAIN)));
        assert_eq!(Kind::of(&came[0]), Some(Kind::Left));
    }

    #[test]
    fn nothing_is_said_during_a_game_and_what_is_over_goes_all_the_same() {
        let (dir, pc) = (Dir::new("game"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.game.set(true);
        pc.restart(Some("7.3.8-1"), None);
        pc.left(note("Half installed.", false));
        assert_eq!(waits(&mut w, &pc), LATER);
        assert_eq!(pc.asked.get(), 1, "logind is not asked either");
        pc.game.set(false);
        let n = one(&mut w, &pc);
        pc.game.set(true);
        pc.left(None);
        assert_eq!(looks(&mut w, &pc), (vec![], vec![n.id], Some(LATER)), "what is over goes, and the restart waits");
        pc.game.set(false);
        assert!(is_restart(&one(&mut w, &pc)), "after the game");
    }

    #[test]
    fn nothing_new_is_said_while_an_update_runs() {
        let (dir, pc) = (Dir::new("runs"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.updates();
        pc.restart(Some("7.3.8-1"), None);
        assert_eq!(waits(&mut w, &pc), AGAIN);
        // (it may be the repair that runs)
        pc.left(note("Half installed.", false));
        waits(&mut w, &pc);
        pc.updating.replace(Answer::Free);
        assert_eq!(one(&mut w, &pc).urgency, 2);
    }

    /// The kernel's mark is there before the update is over, and the note comes just before the hold goes: between the look at the files
    /// and logind's answer.
    #[test]
    fn a_note_that_comes_while_logind_is_asked_is_seen() {
        let (dir, pc) = (Dir::new("between"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.restart(Some("7.3.8-1"), None);
        let after = Now { left: note("Half installed.", false), ..pc.now() };
        pc.updating.replace(Answer::Broken(after.left.clone().unwrap().note));
        pc.then.replace(Some(after));
        waits(&mut w, &pc);
        assert_eq!(one(&mut w, &pc).urgency, 2);
        // the same of the kernel's mark, which goes
        let gone = Dir::new("between-gone");
        let mut w = gone.watch(&[]);
        *pc.now.borrow_mut() = Now { left: None, restart: None };
        pc.updating.replace(Answer::Free);
        pc.restart(Some("7.3.8-1"), None);
        pc.then.replace(Some(Now { left: None, restart: None }));
        waits(&mut w, &pc);
        assert_eq!(look(&mut w, &pc), (vec![], vec![]));
    }

    /// The panel ends before its list has the notice, or the list has no place for it: nobody saw it, so it is said later.
    #[test]
    fn what_never_got_into_the_list_was_not_said() {
        let (dir, pc) = (Dir::new("ends"), Fake::new());
        pc.restart(Some("7.3.8-1"), None);
        let mut w = dir.watch(&[]);
        assert_eq!(w.look(&pc, &mut drop), Some(LATER));
        assert!(!dir.file().exists());
        assert!(is_restart(&one(&mut dir.watch(&[]), &pc)), "by the next panel");
        assert!(is_restart(&one(&mut w, &pc)), "or by this one");
    }

    /// Everything that a mark, a note or pacman's lock does in its folder is heard, and reading them is not.
    #[test]
    fn a_file_that_comes_goes_or_is_written_wakes_the_watch() {
        let dir = Dir::new("wakes");
        let (run, elsewhere) = (dir.0.join("run"), dir.0.join("elsewhere"));
        for d in [&run, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (mark, away) = (run.join("mark"), elsewhere.join("mark"));
        let mut folders = watched(vec![run]).unwrap();
        let mut wakes = |what: &str, does: &dyn Fn()| {
            does();
            let woke = folders::wait(Some(folders.fd()), None, Some(Duration::ZERO)).0;
            folders.changed();
            (what.to_string(), woke)
        };
        let all = [
            wakes("comes", &|| std::fs::write(&mark, "a").unwrap()),
            wakes("is written anew in place", &|| std::fs::File::options().write(true).open(&mark).unwrap().set_len(0).unwrap()),
            wakes("is moved away", &|| std::fs::rename(&mark, &away).unwrap()),
            wakes("is moved in", &|| std::fs::rename(&away, &mark).unwrap()),
            wakes("is read", &|| assert_eq!(std::fs::read_to_string(&mark).unwrap(), "")),
            wakes("goes", &|| std::fs::remove_file(&mark).unwrap()),
        ];
        assert_eq!(all.iter().filter(|(_, woke)| !woke).map(|(what, _)| what.as_str()).collect::<Vec<_>>(), ["is read"]);
    }

    #[test]
    fn a_clock_is_needed_only_for_what_waits_and_where_folders_cannot_be_watched() {
        assert_eq!(next(None, true), None);
        assert_eq!(next(Some(LATER), true), Some(LATER));
        assert_eq!(next(None, false), Some(UNWATCHED));
        assert_eq!((next(Some(LATER), false), next(Some(AGAIN), false)), (Some(UNWATCHED), Some(AGAIN)));
    }

    #[test]
    fn a_system_that_does_not_answer_may_be_the_broken_one() {
        let (dir, pc) = (Dir::new("silent"), Fake::new());
        let mut w = dir.watch(&[]);
        pc.updating.replace(Answer::Silent);
        pc.restart(Some("7.3.8-1"), None);
        assert_eq!(waits(&mut w, &pc), LATER);
        pc.left(note("Some programs may be only half updated.", true));
        waits(&mut w, &pc);
        pc.left(note("Half installed.", false));
        assert_eq!(one(&mut w, &pc).urgency, 2);
    }

    #[test]
    fn what_could_not_be_written_is_written_later() {
        let (dir, pc) = (Dir::new("unwritten"), Fake::new());
        std::fs::write(&dir.0, "in the folder's place").unwrap();
        let mut w = dir.watch(&[]);
        pc.restart(Some("7.3.8-1"), None);
        one(&mut w, &pc);
        std::fs::remove_file(&dir.0).unwrap();
        assert_eq!(look(&mut w, &pc), (vec![], vec![]));
        assert_eq!(std::fs::read_to_string(dir.file()).unwrap(), r#"{"restart":["kernel:7.3.8-1"]}"#);
        // a damaged file only means that it is asked once more
        std::fs::write(dir.file(), "{\"restart\":7}").unwrap();
        assert_eq!(look(&mut dir.watch(&[]), &pc).0.len(), 1);
    }

    /// The question about the restart can wait, so Do not disturb holds it back; a computer that may not start again cannot.
    #[test]
    fn do_not_disturb_holds_back_all_but_the_critical_one() {
        let now = Now { left: note("x", false), restart: Some(Wanted { kernel: Some("7.3.8-1".into()), driver: None }) };
        let rules = yggdrasil_conf::notifyrules::NotifyRules::default();
        let pops = |kind| {
            let n = now.notice(kind).unwrap();
            rules.pops_up(&n.group_key(), n.urgency, cannot_wait(&n), true, 720)
        };
        assert_eq!(Kind::ALL.map(pops), [true, false, false]);
    }
}
