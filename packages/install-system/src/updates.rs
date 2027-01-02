//! `--updates`: the updates since the medium was made, fetched onto the new disk while the install goes on (Labyrinth LAB-230).
//! An OS asks for it with `updates = yes` in its installer integration. The install ends it when the rest of the choices has
//! come; what is not complete by then is deleted.
//!
//! The install starts it beside itself once the new system's file systems are mounted (`Ctx::start_updates`), in a process
//! namespace of its own: pacman's downloader and gpg-agent outlive a pacman that is ended, and either would keep the new
//! system mounted and its encryption open. In that namespace this program is the first process, so all of them end with it.
//! On its standard input come the choices (one line of JSON, as for `--prefetch`), then `whole` once the new system's own
//! package database is whole (the end of step 6), and the choices again whenever the person changed them on a page: the
//! install program passes them on (`told`). Then what they need more is fetched, too; until that is in, what was ready stays
//! ready. `hold` has it do nothing until `go on`: the updates go in meanwhile. When that input closes, it ends at once, whatever it
//! is doing; so it also ends when the install is killed.
//!
//! What is fetched is what `pacman -Su` and the chosen packages would take, with fresh lists, in a private database in the new
//! system's `FOLDER`: against the live system's list of installed packages while the copy runs, and against the new system's
//! afterwards, when what the medium or the hardware made unnecessary is gone from it. Packages come in batches, the smallest
//! first, so drivers and kernels come last and a stop loses little (pacman keeps nothing of a run that was ended). Keyring
//! packages come before all others: pacman checks each package's signature as it comes in, and one signed with a key newer
//! than the medium would fail. They go into a private copy of the live system's keyring.
//!
//! Lines: `UPDATES n total bytes total_bytes` (packages and bytes that are in), then `UPDATES READY` (all are in and checked)
//! or `UPDATES OFF why`; and from the install itself `UPDATES INSTALLED` once they are in the new system.
//!
//! The window asks the person at the Install click whether to wait for them. A plan in one piece (`--unattended`) waits by itself,
//! for at most WAIT_MS. It may say `"updates": false` (none are fetched) or `true` (also on a metered connection).
//!
//! When all are in and checked, they go into the new system: while the install waits for the Install click
//! (`Ctx::updates_before_the_click`), or else as the first thing of step 8 (`Ctx::install_updates`). It is one `pacman -Su`,
//! without a network and in a process namespace. What was not chosen is removed after the click only, and the chosen browsers
//! come after it, too: in that one transaction, or when it is over, in a second one with nothing else. pacman
//! checks everything before its first change; when it stops there, the system is as on the medium and the install goes on. It
//! ends with 0 when one of its hooks fails, so each kernel's start-up image and the boot loader are looked at afterwards, and
//! made once more by step 7's own code when they do not fit. When pacman breaks off in the middle, or they still do not fit,
//! the new system is taken off the disk and steps 4 to 7 run a second time without the updates: nothing of the person's is on
//! it yet, and the same code makes the partitions as the first time. The firmware's boot entry, the Secure Boot keys and the
//! start-up key come in steps 9 and 10, so there is only ever one of each.

use std::collections::HashSet;
use std::sync::mpsc::Receiver;

use crate::conf::Loader;
use crate::failure;
use crate::install::{copy_keyring, is_set, stop, Ctx, Work, CLOSED, FOLLOWED_STEP};
use crate::prefetch::wanted;
use crate::progress::Progress;
use crate::py::{self, Fail, R};
use crate::pyjson::{dict, Py};
use crate::sys::Beside;

/// In the new system: the private database, its pacman.conf and the packages.
pub const FOLDER: &str = "/var/cache/yggdrasil-install-updates";
/// On the live system, in memory: the private keyring.
pub const KEYS: &str = "/run/yggdrasil-install/updates";
/// Room left free on the new disk, beside the packages and what the copy is still going to take.
const MARGIN: i128 = 2 << 30;
/// A batch: at most this many packages, and at most this many bytes unless it is one package.
const BATCH: usize = 10;
const BATCH_BYTES: i128 = 128 << 20;
/// How often what is in is counted while pacman loads.
const COUNT_MS: u64 = 2000;
/// A download is tried this many times, this far apart.
const TRIES: usize = 3;
const APART_MS: u64 = 10_000;
/// An install with nobody at the window waits this long for them, and looks this often.
const WAIT_MS: u64 = 30 * 60 * 1000;
const LOOK_MS: u64 = 1000;

/// A package to fetch.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// repository/name
    pub name: String,
    pub file: String,
    pub size: i128,
    /// it is in, checked
    pub have: bool,
}

const FORMAT: &str = "%r/%n %s %f";

/// `pacman -Sup --print-format FORMAT`; `length` gives the size of a file that is in (pacman gives such a package's as 0).
fn listed(text: &str, length: &dyn Fn(&str) -> Option<i128>) -> Vec<Item> {
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let [name, size, file] = w[..] else { return None };
            let size: i128 = size.parse().ok()?;
            let there = length(file);
            name.contains('/').then(|| Item { name: name.into(), file: file.into(), size: there.unwrap_or(size), have: there.is_some() })
        })
        .collect()
}

/// What is still to be fetched, the smallest first, in batches.
fn batches(items: &[Item]) -> Vec<Vec<Item>> {
    let mut left: Vec<Item> = items.iter().filter(|i| !i.have).cloned().collect();
    left.sort_by(|a, b| (a.size, &a.name).cmp(&(b.size, &b.name)));
    let mut out: Vec<Vec<Item>> = vec![];
    for item in left {
        match out.last_mut().filter(|b| b.len() < BATCH && b.iter().map(|i| i.size).sum::<i128>() + item.size <= BATCH_BYTES) {
            Some(batch) => batch.push(item),
            None => out.push(vec![item]),
        }
    }
    out
}

fn is_keyring(item: &Item) -> bool {
    item.name.ends_with("-keyring")
}

/// The installed size of every package in a pacman database's `local` folder: what a copy of that system takes at most.
fn installed_size(local: &str) -> i128 {
    let size = |package: &String| -> Option<i128> {
        let desc = std::fs::read_to_string(format!("{local}/{package}/desc")).ok()?;
        desc.lines().skip_while(|l| *l != "%SIZE%").nth(1)?.trim().parse().ok()
    };
    py::listdir(local).unwrap_or_default().iter().filter_map(size).sum()
}

fn file_length(path: &str) -> Option<i128> {
    std::fs::symlink_metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len() as i128)
}

/// pacman's own folders for a running download, in the package folder.
pub(crate) fn unfinished(pkg: &str) -> Vec<String> {
    py::listdir(pkg).unwrap_or_default().into_iter().filter(|f| f.starts_with("download-")).map(|f| py::join(pkg, &f)).collect()
}

/// The bytes of a batch that are in so far.
fn bytes_in(pkg: &str, batch: &[Item]) -> i128 {
    let done: i128 = batch.iter().filter_map(|i| file_length(&py::join(pkg, &i.file))).sum();
    let coming: i128 = unfinished(pkg)
        .iter()
        .flat_map(|d| py::listdir(d).unwrap_or_default().into_iter().map(move |f| py::join(d, &f)))
        .filter_map(|f| file_length(&f))
        .sum();
    (done + coming).min(batch.iter().map(|i| i.size).sum())
}

/// What is in, of all of them, with `coming` bytes of the batch that is being loaded.
fn count(items: &[Item], coming: i128) -> String {
    let have = || items.iter().filter(|i| i.have);
    let bytes: i128 = have().map(|i| i.size).sum();
    format!("{} {} {} {}", have().count(), items.len(), bytes + coming, items.iter().map(|i| i.size).sum::<i128>())
}

/// Why nothing more is fetched, for the `UPDATES OFF` line; None: the updates are ready, or the install has ended.
type Off = Option<&'static str>;

/// In FOLDER, once everything is in and checked: the chosen packages among them, one a line.
const READY: &str = "ready";
/// In FOLDER, while `--updates` does nothing until it is told to go on: the updates are going in.
const HELD: &str = "held";
/// Until where the updates go in the followed step.
const UPDATED: f64 = 0.5;
/// With the updates in already: until where what was not chosen goes.
const REMOVED: f64 = 0.1;
/// When they broke off: until where steps 4 to 7 go the second time, by the time each took in a VM.
const AGAIN: [f64; 4] = [0.51, 0.65, 0.74, 0.8];

/// What the install tells `--updates` while it runs.
#[derive(Debug, PartialEq)]
pub enum News {
    /// The new system's own package database is whole.
    Whole,
    /// The choices as they are now, a line of JSON.
    Choices(String),
    /// The updates are to go in now: nothing may use the new system's package database until `GoOn`.
    Hold,
    /// They are in.
    GoOn,
}

impl News {
    pub fn of(line: &str) -> News {
        match line {
            "whole" => News::Whole,
            "hold" => News::Hold,
            "go on" => News::GoOn,
            _ => News::Choices(line.into()),
        }
    }
}

enum Fetched {
    All,
    Not,
    News(News),
}

/// The running `--updates`, for the install and for the thread that reads the window's lines.
pub(crate) type Fetching = std::sync::Arc<std::sync::Mutex<Option<Box<dyn Beside>>>>;

fn lock(fetching: &Fetching) -> std::sync::MutexGuard<'_, Option<Box<dyn Beside>>> {
    fetching.lock().unwrap_or_else(|e| e.into_inner())
}

/// A line of the window's that only has new choices (`"stage": "choices"`) is passed on to `--updates`; whether it was one.
pub(crate) fn told(fetching: &Fetching, line: &str) -> bool {
    let Ok(plan) = crate::read_plan(line.trim().as_bytes()) else { return false };
    if plan.at("stage").as_str() != Some("choices") {
        return false;
    }
    if let Some(running) = lock(fetching).as_mut() {
        running.tell(&choices_of(&plan));
    }
    true
}

/// Only what decides the packages, and whether they are wanted on a metered connection, too: never a password.
fn choices_of(plan: &Py) -> String {
    dict(["browsers", "extras", "updates"].into_iter().filter_map(|k| Some((k, plan.get(k)?.clone()))).collect()).dumps()
}

const NO_PACKAGE: &str = "a package couldn't be downloaded or checked";

/// How much the files in `dir` are together.
fn bytes_of(dir: &str) -> i128 {
    py::listdir(dir).unwrap_or_default().iter().filter_map(|f| file_length(&py::join(dir, f))).sum()
}

impl Ctx<'_> {
    fn updates_pacman(&self, dir: &str, args: &[&str]) -> Vec<String> {
        let keys = py::join(&self.host.updates, "gnupg");
        let mut all = vec!["--gpgdir", &keys];
        all.extend(args);
        self.pacman(dir, &all)
    }

    /// `what` until it works, TRIES times.
    fn tries(&mut self, what: &mut dyn FnMut(&mut Self) -> R<bool>) -> R<bool> {
        for n in 0..TRIES {
            if n > 0 {
                self.sys.sleep_ms(APART_MS);
            }
            if what(self)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A property of NetworkManager's (a number, as busctl prints it); empty without an answer.
    fn network_manager(&mut self, property: &str) -> R<String> {
        let nm = "org.freedesktop.NetworkManager";
        let argv = ["busctl", "get-property", nm, "/org/freedesktop/NetworkManager", nm, property].map(String::from);
        Ok(self.sys.run(&argv, None)?.stdout.trim().to_string())
    }

    /// NetworkManager's word on the connection: 1 metered, 3 probably (2 and 4: not; without an answer: not).
    pub(crate) fn metered(&mut self) -> R<bool> {
        Ok(matches!(self.network_manager("Metered")?.as_str(), "u 1" | "u 3"))
    }

    /// Why a browser that cannot be had with the lists there are must not bring all the updates that newer lists have, if so:
    /// they did not go in when the install tried, nobody asked for them ("Install now", an answer file), or they would come over
    /// a metered connection.
    pub(crate) fn updates_not_wanted(&mut self, p: &Py) -> R<Option<&'static str>> {
        Ok(match p.at("updates") {
            _ if self.updates_failed => Some("they couldn't be installed"),
            Py::Bool(true) => None,
            Py::Bool(false) => Some("as chosen"),
            _ => self.metered()?.then_some("the connection is metered"),
        })
    }

    /// Whether NetworkManager says that there is no network: 10 switched off, 20 not connected, 30 disconnecting.
    fn offline(&mut self) -> R<bool> {
        Ok(matches!(self.network_manager("State")?.as_str(), "u 10" | "u 20" | "u 30"))
    }

    /// The private copy of the live system's keyring.
    fn updates_keyring(&mut self) -> R<()> {
        let to = py::join(&self.host.updates, "gnupg");
        let _ = std::fs::remove_dir_all(&to);
        py::makedirs(&self.host.updates)?;
        copy_keyring(std::path::Path::new(&self.host.pacman_gnupg), std::path::Path::new(&to)).map_err(|e| py::oserror(&e, &to))
    }

    /// The keys of the keyring packages that have come in, into the private keyring. When that fails, the packages signed with
    /// a new key fail their check, which says so.
    fn new_keys(&mut self, dir: &str, items: &[Item]) -> R<()> {
        const KEYRINGS: &str = "usr/share/pacman/keyrings";
        let unpacked = py::join(dir, "keyrings");
        py::makedirs(&unpacked)?;
        for item in items.iter().filter(|i| i.have && is_keyring(i)) {
            // a package that only sounds like one (gnome-keyring) has no such folder
            let file = py::join(&py::join(dir, "pkg"), &item.file);
            self.sys.run(&["bsdtar", "-xf", &file, "-C", &unpacked, KEYRINGS].map(String::from), None)?;
        }
        let from = py::join(&unpacked, KEYRINGS);
        let files = py::listdir(&from).unwrap_or_default();
        let names: Vec<&str> = files.iter().filter_map(|f| f.strip_suffix(".gpg")).collect();
        if names.is_empty() {
            return Ok(());
        }
        let (keys, conf) = (py::join(&self.host.updates, "gnupg"), py::join(dir, "pacman.conf"));
        let mut argv = vec!["pacman-key", "--gpgdir", &keys, "--config", &conf, "--populate-from", &from, "--populate"];
        argv.extend(names);
        self.sys.run(&argv.into_iter().map(String::from).collect::<Vec<_>>(), None)?;
        Ok(())
    }

    /// The chosen packages that the system lacks.
    fn updates_chosen(&mut self, dir: &str, choices: &Py) -> R<Vec<String>> {
        let mut asked: Vec<String> = vec![];
        wanted(choices, &self.os, &mut |x: &str| {
            if !asked.iter().any(|a| a == x) {
                asked.push(x.to_string());
            }
            false
        });
        if asked.is_empty() {
            return Ok(vec![]);
        }
        let mut args = vec!["-Q"];
        args.extend(asked.iter().map(String::as_str));
        let r = self.sys.run(&self.updates_pacman(dir, &args), None)?;
        let have: HashSet<&str> = r.stdout.lines().filter_map(|l| l.split_whitespace().next()).collect();
        Ok(wanted(choices, &self.os, &mut |x: &str| have.contains(x)))
    }

    /// Room for so many `bytes` more; `copying`: the new system is not whole yet, and what its copy still takes counts as taken.
    fn updates_room(&mut self, dir: &str, bytes: i128, copying: bool) -> R<bool> {
        let r = self.sys.run(&["df", "--output=avail,used", "-B1", dir].map(String::from), None)?;
        let numbers: Vec<i128> = r.stdout.lines().nth(1).unwrap_or("").split_whitespace().filter_map(|w| w.parse().ok()).collect();
        let [avail, used] = numbers[..] else { return Ok(false) };
        let copy = if copying { (installed_size(&py::join(&self.host.pacman_db, "local")) - used).max(0) } else { 0 };
        Ok(bytes + copy + MARGIN <= avail)
    }

    /// One batch, whole and checked, or not.
    fn updates_batch(&mut self, dir: &str, items: &[Item], batch: &[Item]) -> R<bool> {
        let pkg = py::join(dir, "pkg");
        for left in unfinished(&pkg) {
            let _ = std::fs::remove_dir_all(left);
        }
        let mut args = vec!["-Swdd"];
        args.extend(batch.iter().map(|i| i.name.as_str()));
        let argv = self.updates_pacman(dir, &args);
        let mut last = count(items, 0);
        let (code, _) = self.sys.stream(&argv, Some(COUNT_MS), &mut |line| {
            let now = count(items, bytes_in(&pkg, batch));
            let news = line.is_none() && now != last;
            Ok(news.then(|| {
                last = now;
                format!("UPDATES {last}")
            }))
        })?;
        Ok(code == 0)
    }

    /// Everything on the list, unless `news` comes between two batches.
    fn updates_fetch(&mut self, dir: &str, mut items: Vec<Item>, new_keys: &mut bool, news: &Receiver<News>) -> R<Fetched> {
        self.say("UPDATES", &count(&items, 0))?;
        let (first, rest): (Vec<Item>, Vec<Item>) = items.iter().cloned().partition(is_keyring);
        let first = batches(&first);
        let keyrings = first.len();
        for (n, batch) in first.into_iter().chain(batches(&rest)).enumerate() {
            if n == keyrings && std::mem::take(new_keys) {
                self.new_keys(dir, &items)?;
            }
            if let Ok(news) = news.try_recv() {
                return Ok(Fetched::News(news));
            }
            if !self.tries(&mut |me| me.updates_batch(dir, &items, &batch))? {
                return Ok(Fetched::Not);
            }
            for item in items.iter_mut().filter(|i| batch.iter().any(|b| b.name == i.name)) {
                item.have = true;
            }
            self.say("UPDATES", &count(&items, 0))?;
        }
        Ok(Fetched::All)
    }

    /// `went_in`: set once the updates are in the new system.
    fn updates_run(&mut self, mut choices: Py, dir: &str, news_in: &Receiver<News>, went_in: &mut bool) -> R<Off> {
        if self.sys.euid() != 0 {
            return Ok(Some("it needs root"));
        }
        // known at once: an Install click during the tries would ask whether to wait for the updates
        if self.offline()? {
            return Ok(Some("your computer is offline"));
        }
        if choices.at("updates") != &Py::Bool(true) && self.metered()? {
            return Ok(Some("the connection is metered"));
        }
        self.updates_keyring()?;
        self.private_db(dir, &|conf| conf.to_string())?;
        let sync = self.updates_pacman(dir, &["-Sy"]);
        if !self.tries(&mut |me| Ok(me.sys.run(&sync, None)?.code == 0))? {
            return Ok(Some("couldn't reach the package servers"));
        }
        // what was fetched while the person was still on the first pages. Once only: the install can begin with what is ready
        // while a later list is worked through, and a package being written again would be cut off
        let prefetched = bytes_of(&py::join(&self.host.prefetch, "pkg"));
        if self.updates_room(dir, prefetched, true)? {
            self.copy_prefetched(&py::join(dir, "pkg"))?;
        }
        let mut whole = false;
        let mut new_keys = true;
        loop {
            let names = self.updates_chosen(dir, &choices)?;
            let mut asked = names.clone();
            let r = loop {
                let mut args = vec!["-Sup", "--print-format", FORMAT];
                args.extend(asked.iter().map(String::as_str));
                let r = self.sys.run(&self.updates_pacman(dir, &args), None)?;
                // a chosen package the mirrors do not have: the updates alone
                if r.code == 0 || asked.is_empty() {
                    break r;
                }
                asked.clear();
            };
            if r.code != 0 {
                return Ok(Some("couldn't work out which updates are needed"));
            }
            let pkg = py::join(dir, "pkg");
            let items = listed(&r.stdout, &|file| file_length(&py::join(&pkg, file)));
            let missing = items.iter().filter(|i| !i.have).map(|i| i.size).sum();
            if !self.updates_room(dir, missing, !whole)? {
                return Ok(Some("there isn't enough space on the disk"));
            }
            let news = match self.updates_fetch(dir, items, &mut new_keys, news_in)? {
                Fetched::Not => return Ok(Some(NO_PACKAGE)),
                Fetched::News(news) => Some(news),
                Fetched::All if whole => {
                    // all of them once more as one update: every signature and checksum
                    let mut args = vec!["-Suw"];
                    args.extend(asked.iter().map(String::as_str));
                    if self.sys.run(&self.updates_pacman(dir, &args), None)?.code != 0 {
                        return Ok(Some(NO_PACKAGE));
                    }
                    let (ready, part) = (py::join(dir, READY), py::join(dir, "ready.part"));
                    py::write_text(&part, &asked.iter().map(|n| format!("{n}\n")).collect::<String>())?;
                    std::fs::rename(&part, &ready).map_err(|e| py::oserror(&e, &ready))?;
                    self.say("UPDATES", "READY")?;
                    None
                }
                // the first list is in; the second needs the new system's own database
                Fetched::All => None,
            };
            // with all of it in, only what changes the list makes it anew
            let complete = news.is_none();
            let mut next = news;
            loop {
                match next.take().or_else(|| news_in.recv().ok()) {
                    None => return Ok(None),
                    Some(News::Whole) => {
                        whole = true;
                        let local = py::join(&py::join(dir, "db"), "local");
                        std::fs::remove_file(&local).map_err(|e| py::oserror(&e, &local))?;
                        py::symlink(&format!("{}/var/lib/pacman/local", self.os.target), &local)?;
                        break;
                    }
                    Some(News::Choices(line)) => {
                        if let Ok(new) = crate::read_plan(line.as_bytes()) {
                            choices = new;
                        }
                        if !complete || self.updates_chosen(dir, &choices)? != names {
                            break;
                        }
                    }
                    Some(News::Hold) => {
                        py::write_text(&py::join(dir, HELD), "")?;
                        loop {
                            match news_in.recv() {
                                Err(_) => return Ok(None),
                                Ok(News::GoOn) => break,
                                Ok(News::Choices(line)) => {
                                    if let Ok(new) = crate::read_plan(line.as_bytes()) {
                                        choices = new;
                                    }
                                }
                                Ok(News::Whole | News::Hold) => {}
                            }
                        }
                        // what is left to fetch is what was chosen, and the new system lacks
                        *went_in = true;
                        break;
                    }
                    Some(News::GoOn) => {}
                }
            }
        }
    }

    /// The whole --updates run (see the module's text); `news`: what comes on standard input later. The exit code.
    pub fn updates(&mut self, choices: Py, news: &Receiver<News>) -> R<i32> {
        let dir = format!("{}{FOLDER}", self.os.target);
        let mut went_in = false;
        let why = match self.updates_run(choices, &dir, news, &mut went_in) {
            Ok(None) => return Ok(0),
            // only something chosen since is missing: the install fetches it itself
            _ if went_in => return self.say("UPDATES", "INSTALLED").map(|()| 3),
            Ok(Some(why)) => why.to_string(),
            Err(Fail::Stop(m) | Fail::Crash(m)) => format!("unexpected: {m}"),
        };
        self.say("UPDATES", &format!("OFF {why}"))?;
        Ok(3)
    }

    /// The install's side: `--updates` started beside it, when the OS asks for it. Never a reason to stop.
    pub(crate) fn start_updates(&mut self, p: &Py) -> R<()> {
        let asked = p.at("updates");
        if !self.os.updates {
            // only a plan that names them hears of it
            return if asked == &Py::Bool(true) { self.say("UPDATES", "OFF this installer doesn't download them") } else { Ok(()) };
        }
        if asked == &Py::Bool(false) {
            return self.say("UPDATES", "OFF the plan leaves them out");
        }
        // asked here: in a process namespace of its own systemctl gets no answer from systemd
        if !self.live_keyring_ready()? {
            return self.say("UPDATES", "OFF the installer's package keyring isn't ready yet");
        }
        let program = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let argv = ["unshare", "--pid", "--fork", "--mount-proc", &program, "--updates"].map(String::from);
        match self.sys.beside(&argv) {
            Ok(mut running) => {
                running.tell(&choices_of(p));
                *lock(&self.fetching) = Some(running);
                // the window may tell of new choices from now on
                self.say("UPDATES", "0 0 0 0")
            }
            Err(Fail::Stop(m) | Fail::Crash(m)) => self.say("INFO", &format!("the updates can't be downloaded: {m}")),
        }
    }

    /// The new system's own package database is whole (the end of step 6).
    pub(crate) fn updates_system_whole(&mut self) {
        if let Some(running) = lock(&self.fetching).as_mut() {
            running.tell("whole");
        }
    }

    /// Nobody is there to click Install: waits until the updates are ready or cannot be had, for at most WAIT_MS.
    pub(crate) fn wait_for_updates(&mut self) -> R<()> {
        let ready = self.t(&py::join(FOLDER, READY));
        let waits = |me: &Self| !py::isfile(&ready) && lock(&me.fetching).as_mut().is_some_and(|running| running.runs());
        if !waits(self) {
            return Ok(());
        }
        let minutes = WAIT_MS / 60_000;
        self.say("INFO", &format!("waiting for updates, for up to {minutes} minutes"))?;
        self.timed("waiting for the updates", |me| {
            let from = me.timing.now();
            while waits(me) {
                if me.timing.now().saturating_sub(from) >= WAIT_MS {
                    return me.say("UPDATES", &format!("OFF they weren't ready after {minutes} minutes"));
                }
                me.sys.sleep_ms(LOOK_MS);
            }
            Ok(())
        })
    }

    /// The Install click has not come yet: once the updates are all in and checked, they go into the new system already. Nothing
    /// that can still be chosen changes them; what was not chosen goes and what was comes after the click, as ever. `p` is the
    /// plan's first part. Whether to look again.
    pub(crate) fn updates_before_the_click(&mut self, p: &Py, work: &Work, secure_boot: bool) -> R<bool> {
        // an EFI partition kept as it is may hold another system's start-up files: nothing of the updates before the click there
        if !work.esp_formatted() {
            return Ok(false);
        }
        let [ready, held] = [READY, HELD].map(|f| self.t(&py::join(FOLDER, f)));
        {
            let mut fetching = lock(&self.fetching);
            let running = fetching.as_mut().and_then(|running| running.runs().then_some(running));
            if !py::isfile(&ready) {
                return Ok(running.is_some());
            }
            if let Some(running) = running {
                if !py::isfile(&held) {
                    if !std::mem::replace(&mut self.asked_to_hold, true) {
                        running.tell("hold");
                    }
                    return Ok(true);
                }
            }
        }
        let mut base = crate::pyjson::Dict::default();
        for (k, v) in p.as_dict().into_iter().flat_map(|p| p.iter()) {
            if !["browsers", "default_browser", "extras"].contains(&k.as_str()) {
                base.insert(k.clone(), v.clone());
            }
        }
        let base = Py::Dict(base);
        self.early = true;
        self.progress = Some(Progress::new(FOLLOWED_STEP, self.timing.now()));
        self.updates_into_the_system(&base, work, secure_boot, true)?;
        if self.synced {
            // `ready` stays: what it names was fetched with the same lists, and can go in after the click
            let _ = std::fs::remove_file(&held);
            if let Some(running) = lock(&self.fetching).as_mut() {
                running.tell("go on");
            }
        } else {
            self.drop_updates();
        }
        // the click came meanwhile: step 8 goes on from here
        if !self.shown()? {
            self.early = false;
            self.progress = None;
            self.updates_share = 0.0;
        }
        Ok(false)
    }

    /// Ends `--updates` and waits until everything it started is gone; what is not complete is deleted.
    pub(crate) fn end_updates(&mut self) {
        if self.end_fetching() && !py::isfile(&self.t(&py::join(FOLDER, READY))) {
            self.drop_updates();
        }
    }

    /// The first half of that; whether it was there to be ended.
    fn end_fetching(&mut self) -> bool {
        let running = lock(&self.fetching).take();
        running.map(|mut running| running.end()).is_some()
    }

    /// Deletes what was fetched.
    pub(crate) fn drop_updates(&mut self) {
        if self.os.updates {
            let _ = std::fs::remove_dir_all(self.t(FOLDER));
            let _ = std::fs::remove_dir_all(&self.host.updates);
        }
    }

    /// The updates into the new system when they are all in and checked, as the first thing after the rest of the choices came.
    /// When they went in before the click, only what was chosen since and has been fetched for it.
    pub(crate) fn install_updates(&mut self, p: &Py, work: &Work, secure_boot: bool) -> R<()> {
        if py::isfile(&self.t(&py::join(FOLDER, READY))) {
            self.updates_into_the_system(p, work, secure_boot, false)?;
            self.drop_updates();
        }
        Ok(())
    }

    /// All of them or none, while nothing of the person's is on the disk. pacman breaking off in the middle of its changes leaves
    /// a mixture; then the system is made a second time, without them (`Ctx::new_system`). `secure_boot`: what step 7 decided.
    /// `before_click`: the person is still at the pages.
    fn updates_into_the_system(&mut self, p: &Py, work: &Work, secure_boot: bool, before_click: bool) -> R<()> {
        let ready = py::read_text(&self.t(&py::join(FOLDER, READY)))?;
        let already = self.synced;
        let share = self.updates_share;
        if already {
            self.updates_stretch(REMOVED, "removing what you didn't choose")?;
        } else {
            self.updates_stretch(UPDATED, "installing updates")?;
        }
        // the images of the updates stay right when only what was chosen since comes in
        let from = if already { std::time::UNIX_EPOCH } else { std::time::SystemTime::now() };
        // how long pacman's log is when the updates' own pacman starts (the removals before it write there too)
        let mut before = None;
        let took = self.timed("updates (pacman -Su)", |me| me.updates_transaction(p, &ready, &mut before));
        if before_click && is_set(&self.hung_up) {
            return stop(CLOSED);
        }
        // pacman writes this line after its checks, right before the first change
        let started = before.is_some_and(|before| {
            let log = std::fs::read(self.t(PACMAN_LOG)).unwrap_or_default();
            String::from_utf8_lossy(log.get(before..).unwrap_or(&log)).contains("transaction started")
        });
        let took = match took {
            Ok(packages) => Took::All(packages),
            Err(Fail::Stop(why) | Fail::Crash(why)) if started => Took::Some(why),
            Err(Fail::Stop(why) | Fail::Crash(why)) => Took::None(why),
        };
        let broke_off = match took {
            // a medium with nothing newer to be had has nothing to check
            Took::All(packages) => match if started { self.after_updates(work, secure_boot, from) } else { Ok(()) } {
                Ok(()) => {
                    self.synced = true;
                    self.forget_used_prefetched();
                    self.keep_for_later(p)?;
                    if packages > 0 || !already {
                        let text = if packages == 1 {
                            "updates installed (1 package)".to_string()
                        } else {
                            format!("updates installed ({packages} packages)")
                        };
                        self.say("INFO", &text)?;
                    }
                    if !already {
                        self.say("UPDATES", "INSTALLED")?;
                    }
                    None
                }
                Err(Fail::Stop(m) | Fail::Crash(m)) => Some(m),
            },
            Took::None(why) => {
                self.end_fetching();
                let _ = std::fs::remove_file(self.t("/var/lib/pacman/db.lck"));
                // the updates themselves are in; a chosen browser is fetched as if it had not been (set_up_browsers)
                if already {
                    self.say("SAID", &format!("what was chosen did not go in from the downloaded packages: {why}"))?;
                } else {
                    self.forget_update_lists();
                    self.not_updated(&why, before_click)?;
                }
                None
            }
            Took::Some(why) => Some(why),
        };
        if let Some(why) = broke_off {
            self.end_fetching();
            self.synced = false;
            self.updates_share = share;
            let again = self.timed("the system again, without the updates", |me| me.updates_broke_off(p, work, secure_boot));
            if before_click && is_set(&self.hung_up) {
                return stop(CLOSED);
            }
            again?;
            self.updates_share = share + (1.0 - share) * AGAIN[3];
            self.not_updated(&why, before_click || already)?;
        }
        Ok(())
    }

    /// A part of the step begins, `part` of what is left of it; what comes after it has the rest.
    fn updates_stretch(&mut self, part: f64, text: &str) -> R<()> {
        self.stretch(part, text)?;
        self.updates_share += (1.0 - self.updates_share) * part;
        Ok(())
    }

    /// `window`: the window has to know (the pages are still open, or it was told that they are in), and says it on its last page.
    fn not_updated(&mut self, why: &str, window: bool) -> R<()> {
        self.updates_failed = true;
        if window {
            return self.say("UPDATES", &format!("OFF they couldn't be installed: {why}"));
        }
        self.say(
            "WARN",
            &format!(
                "couldn't install the updates: {why}. The system is the version on the USB stick. You can update it after you restart"
            ),
        )
    }

    /// The fetched lists into the new system, and the keyring with the new keys.
    fn updates_lists(&mut self) -> R<()> {
        let (from, to) = (self.t(&format!("{FOLDER}/db/sync")), self.t("/var/lib/pacman/sync"));
        py::makedirs(&to)?;
        for f in py::listdir(&from)?.into_iter().filter(|f| f.ends_with(".db") || f.ends_with(".db.sig")) {
            let list = py::join(&to, &f);
            yggdrasil_updates::copy_list(py::join(&from, &f), &list).map_err(|e| py::oserror(&e, &f))?;
            self.copied_lists.push(list);
        }
        self.place_keyring(&py::join(&self.host.updates, "gnupg"))
    }

    /// The one transaction: what was not chosen goes first, then `pacman -Su` with the packages on the disk and no network.
    /// How many packages it installed, or why it failed. `log`: how long pacman's log was right before it.
    fn updates_transaction(&mut self, p: &Py, ready: &str, log: &mut Option<usize>) -> R<usize> {
        let browsers = self.remove_what_was_not_chosen(p)?;
        let have = self.installed_of(&browsers, true)?;
        let names: Vec<String> = browsers.into_iter().filter(|b| !have.contains(b) && ready.lines().any(|r| r == b)).collect();
        if self.synced {
            // the lists and the keyring are in since the updates
            if names.is_empty() {
                return Ok(0);
            }
            self.updates_stretch(UPDATED, "installing what you chose")?;
        } else {
            self.updates_lists()?;
        }
        // without a network namespace's connections it can load nothing; whatever it or a hook leaves running ends with it
        let pkg = format!("{FOLDER}/pkg");
        let mut argv: Vec<String> =
            ["unshare", "--net", "--pid", "--fork", "--kill-child", "pacman", "-Su", "--noconfirm", "--cachedir", &pkg]
                .map(String::from)
                .to_vec();
        argv.extend(names);
        *log = Some(file_length(&self.t(PACMAN_LOG)).unwrap_or(0) as usize);
        let r = self.inside(&argv, None, false)?;
        if r.code == 0 {
            // a hook that fails is no failure of pacman's
            if r.stderr.contains(HOOK_FAILED) {
                self.log_failure("a program that pacman runs", &r)?;
            }
            let packages = r.stdout.lines().find_map(|l| l.strip_prefix("Package")?.split_once('(')?.1.split_once(')')?.0.parse().ok());
            return Ok(packages.unwrap_or(0));
        }
        self.log_failure("pacman -Su", &r)?;
        stop(failure::pacman(&r.stderr).sentence("pacman"))
    }

    /// pacman's hooks have made the start-up images, as in every later update, unless one failed. Any that is not of this
    /// update is made by the install itself, once.
    fn after_updates(&mut self, work: &Work, secure_boot: bool, from: std::time::SystemTime) -> R<()> {
        let Some(why) = self.boot_files_wrong(work, from) else { return Ok(()) };
        self.say("INFO", &format!("creating the startup files again: {why}"))?;
        self.boot_files(work, Some(secure_boot))?;
        match self.boot_files_wrong(work, from) {
            Some(why) => stop(format!("after the updates, the startup files aren't correct: {why}")),
            None => Ok(()),
        }
    }

    /// What of the start-up files does not fit the packages installed now, if anything: each kernel's copy, its image (made
    /// after `from`, and for this kernel's version), and systemd-boot's program on an EFI partition that already has it.
    fn boot_files_wrong(&mut self, work: &Work, from: std::time::SystemTime) -> Option<String> {
        let systemd_boot = self.os.boot_loader == Loader::SystemdBoot;
        // FAT keeps even seconds only
        let from = from - std::time::Duration::from_secs(2);
        let modules = self.t("/usr/lib/modules");
        let mut kernels = 0;
        for version in py::listdir(&modules).unwrap_or_default() {
            let dir = py::join(&modules, &version);
            let (Ok(base), Ok(kernel)) = (py::read_text(&py::join(&dir, "pkgbase")), std::fs::read(py::join(&dir, "vmlinuz"))) else {
                continue;
            };
            let base = base.trim();
            kernels += 1;
            let copy = if systemd_boot { self.kernel_copy(base) } else { format!("/boot/vmlinuz-{base}") };
            if std::fs::read(self.t(&copy)).map_or(true, |have| have != kernel) {
                return Some(format!("{copy} isn't the kernel {version}"));
            }
            let image = self.image_of(base);
            let path = self.t(&image);
            if std::fs::metadata(&path).and_then(|m| m.modified()).map_or(true, |made| made < from) {
                return Some(format!("{image} wasn't created after the update"));
            }
            let made_for = crate::systemd_boot::uname_of(std::path::Path::new(&path));
            if systemd_boot && made_for.as_ref().is_some_and(|v| *v != version) {
                return Some(format!("{image} isn't for the kernel {version}"));
            }
        }
        if kernels == 0 {
            return Some("there's no kernel installed".into());
        }
        let modules = ["/usr/lib/grub", "/boot/grub"].map(|d| std::fs::read(self.t(&format!("{d}/x86_64-efi/normal.mod"))).ok());
        if !systemd_boot && modules[0] != modules[1] {
            return Some("GRUB on the EFI partition isn't the installed version".into());
        }
        if systemd_boot && work.esp_formatted() && !self.loader_is_the_packages() {
            return Some("systemd-boot on the EFI partition isn't the installed version".into());
        }
        None
    }

    /// The chosen optional parts are installed at the first login: their packages stay in pacman's cache.
    fn keep_for_later(&mut self, p: &Py) -> R<()> {
        let mut asked = vec![];
        wanted(p, &self.os, &mut |x: &str| {
            asked.push(x.to_string());
            false
        });
        let have = self.installed_of(&asked, true)?;
        let names = wanted(p, &self.os, &mut |x: &str| have.contains(x));
        if names.is_empty() {
            return Ok(());
        }
        let mut argv: Vec<String> = ["pacman", "-Sp", "--print-format", "%f"].map(String::from).to_vec();
        argv.extend(names);
        let r = self.inside(&argv, None, false)?;
        let (from, to) = (self.t(&format!("{FOLDER}/pkg")), self.t("/var/cache/pacman/pkg"));
        py::makedirs(&to)?;
        for f in r.stdout.lines().map(str::trim).filter(|f| f.contains(".pkg.tar.") && !f.contains('/')) {
            for f in [f.to_string(), format!("{f}.sig")] {
                let _ = std::fs::rename(py::join(&from, &f), py::join(&to, &f));
            }
        }
        Ok(())
    }

    /// What was fetched beforehand and came with the updates is in the new system: not into its package cache as well
    /// (`use_prefetched`).
    fn forget_used_prefetched(&self) {
        let (memory, used) = (py::join(&self.host.prefetch, "pkg"), self.t(&format!("{FOLDER}/pkg")));
        for f in py::listdir(&used).unwrap_or_default() {
            let _ = std::fs::remove_file(py::join(&memory, &f));
        }
    }

    /// The fetched lists out of the new system again: with them `pacman -S` would be a partial upgrade.
    fn forget_update_lists(&mut self) {
        for list in std::mem::take(&mut self.copied_lists) {
            let _ = std::fs::remove_file(list);
        }
    }

    /// Step `n` (4 to 7) begins a second time: a stretch of the step the window is in.
    pub(crate) fn again(&mut self, n: usize) -> R<()> {
        if is_set(&self.hung_up) {
            return stop(CLOSED);
        }
        self.stretch(AGAIN[n - 4], "couldn't install the updates, so setting up the system without them")
    }

    /// The way back: steps 4 to 7 once more, as the first time.
    fn updates_broke_off(&mut self, p: &Py, work: &Work, secure_boot: bool) -> R<()> {
        self.copied_lists.clear();
        if std::fs::File::open(&self.os.sfs).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut [0; 4])).is_err() {
            return stop(
                "the updates stopped partway, and the USB stick can't be read anymore to set up the system again without them. Plug it \
                 back in, restart your computer from it, and install again",
            );
        }
        self.take_off(work)?;
        match self.new_system(p, work, Some(secure_boot)) {
            Ok(_) => Ok(()),
            Err(Fail::Stop(m) | Fail::Crash(m)) => {
                stop(format!("the updates stopped partway, and the system couldn't be set up again without them: {m}"))
            }
        }
    }
}

/// How the transaction ended: all of it done (so many packages); nothing changed; or broken off in the middle.
enum Took {
    All(usize),
    None(String),
    Some(String),
}

const PACMAN_LOG: &str = "/var/log/pacman.log";
/// What pacman says of a hook or a package's script that failed; its exit code is 0 all the same.
const HOOK_FAILED: &str = "command failed to execute correctly";

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, size: i128) -> Item {
        Item { name: name.into(), file: format!("{name}.pkg"), size, have: false }
    }

    #[test]
    fn pacmans_list_and_what_is_in() {
        let text = "core/nano 661059 nano-9-1.pkg.tar.zst\ncore/less 0 less-1:710-1.pkg.tar.zst\n:: a question with words\nwarning: x y\n";
        let items = listed(text, &|f| f.starts_with("less").then_some(172_837));
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].size, items[0].have), (661_059, false));
        assert_eq!((items[1].size, items[1].have), (172_837, true), "pacman says 0 for one that is in");
        assert_eq!(count(&items, 1000), "1 2 173837 833896");
    }

    #[test]
    fn small_ones_first_ten_at_a_time_and_a_big_one_alone() {
        let mut items: Vec<Item> = (0..12).map(|n| item(&format!("core/p{n:02}"), 1000 - n)).collect();
        items.push(item("core/driver", 350 << 20));
        items.push(item("core/kernel", 150 << 20));
        items.push(Item { have: true, ..item("core/in", 5) });
        let b = batches(&items);
        assert_eq!(b.iter().map(Vec::len).collect::<Vec<_>>(), [10, 2, 1, 1]);
        assert_eq!(b[0][0].name, "core/p11");
        assert_eq!((b[2][0].name.as_str(), b[3][0].name.as_str()), ("core/kernel", "core/driver"));
        assert!(batches(&[]).is_empty());
    }
}
