//! Jobs that outlived their Agora (YGG-546). What the administrator helper does goes on when the desktop ends (agora-helpers'
//! service.rs), and the next Agora takes it up: it shows what is printed, from the beginning, and how it ends, or how it ended
//! meanwhile. For the job's name, and for what was to come after that step, Agora keeps a note of each job that runs (`Note`),
//! with a lock on it that ends with the program: a note that nobody holds is of an Agora that is gone. What had not begun by then
//! is not begun here either. The card says what was not done, and Retry does it.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pkg_root::service::{self, Transaction};
use serde_json::{from_value, json, Value};
use yggdrasil_conf::restart;

use crate::install::{self, Job, Names, Op, Shared, Status, Step, System, Undo, AUR, JOINED};

/// Where the helper's transactions stand, where Agora's notes are, and whose transactions are looked for.
#[derive(Clone)]
pub struct Place {
    pub run: PathBuf,
    pub state: PathBuf,
    pub uid: u32,
}

impl Place {
    pub fn here() -> Place {
        let uid = fs::metadata("/proc/self").map_or(u32::MAX, |m| m.uid());
        Place { run: service::RUN.into(), state: install::state_dir(), uid }
    }

    fn notes(&self) -> PathBuf {
        restart::job_notes(&self.state)
    }

    /// The names of the notes.
    fn noted(&self) -> Vec<String> {
        let files = fs::read_dir(self.notes()).into_iter().flatten().flatten().filter_map(|f| f.file_name().into_string().ok());
        files.filter_map(|name| name.strip_suffix(".json").map(str::to_string)).collect()
    }

    /// This account's transactions, the oldest first.
    fn transactions(&self) -> Vec<Transaction> {
        service::all(&self.run).into_iter().filter(|t| t.uid == self.uid).collect()
    }

    /// The ones whose end an Agora has shown, by their IDs.
    fn seen(&self) -> Vec<String> {
        self.seen_here().map(|(seen, _)| seen).unwrap_or_default()
    }

    /// They, and the file, which is this caller's alone as long as it is held: two jobs can end at once.
    fn seen_here(&self) -> Option<(Vec<String>, File)> {
        let mut file = File::options().read(true).write(true).create(true).truncate(false).open(self.state.join("seen")).ok()?;
        file.lock().ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        Some((text.lines().map(str::to_string).collect(), file))
    }
}

/// Whether the helper does, or did, something for this account that no Agora shows and no note speaks of.
pub fn another(place: &Place) -> bool {
    let (seen, notes) = (place.seen(), place.noted());
    place.transactions().iter().any(|t| !seen.contains(&t.id) && !notes.iter().any(|note| is(t, note)))
}

/// Whether a transaction is the note's: every request of a job names the job's cancel file, and so does its note. A transaction
/// that had no note gets one by its ID.
fn is(t: &Transaction, note: &str) -> bool {
    t.id == note || Path::new(&t.argv[0]).file_stem().is_some_and(|stem| stem == note)
}

/// The note of one job, this Agora's as long as it has the lock.
pub struct Note {
    place: Place,
    name: String,
    file: File,
}

/// What a note says.
struct Kept {
    id: String,
    title: String,
    op: Op,
    steps: Vec<Step>,
    step: usize,
    names: Names,
    undo: Undo,
    note: String,
}

impl Note {
    /// None when another Agora has it, or when no file can be had: then the job goes without.
    pub fn take(place: &Place, name: &str) -> Option<Note> {
        fs::create_dir_all(place.notes()).ok()?;
        let path = place.notes().join(format!("{name}.json"));
        let file = File::options().read(true).write(true).create(true).truncate(false).open(path).ok()?;
        // (somebody who only looks whether a job runs, restart.rs, has it for a moment)
        let mut tries = 1;
        while file.try_lock().is_err() {
            if tries == 10 {
                return None;
            }
            tries += 1;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Some(Note { place: place.clone(), name: name.into(), file })
    }

    /// The step begins at which `job` is.
    pub fn step(&mut self, job: &Job, steps: &[Step], undo: &Undo) {
        // what the steps before it did is not this one's
        self.saw();
        let dirs: Vec<_> = undo.dirs.iter().map(|d| d.to_string_lossy()).collect();
        let text = json!({
            "id": job.id, "title": job.title, "op": job.op.verb(), "steps": steps, "step": job.step, "left": job.names.left,
            "gone": job.names.gone, "dirs": dirs, "flatpak": undo.flatpak, "note": job.note,
        })
        .to_string();
        // in place: the lock is this file's
        let _ = self.file.rewind().and_then(|()| self.file.write_all(text.as_bytes()));
        let _ = self.file.set_len(text.len() as u64);
    }

    /// None for one that is new or damaged.
    fn read(&mut self) -> Option<Kept> {
        let mut text = String::new();
        self.file.read_to_string(&mut text).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        let of = |key: &str| v[key].clone();
        let verb: String = from_value(of("op")).ok()?;
        let kept = Kept {
            id: from_value(of("id")).ok()?,
            title: from_value(of("title")).ok()?,
            op: [Op::Install, Op::Reinstall, Op::Remove, Op::UpdateAll].into_iter().find(|op| op.verb() == verb)?,
            steps: from_value(of("steps")).ok()?,
            step: from_value(of("step")).ok()?,
            names: Names { left: from_value(of("left")).ok()?, gone: from_value(of("gone")).ok()? },
            undo: Undo { dirs: from_value(of("dirs")).ok()?, flatpak: from_value(of("flatpak")).ok()? },
            note: from_value(of("note")).ok()?,
        };
        (kept.step < kept.steps.len()).then_some(kept)
    }

    /// Remembers that an Agora showed the end of what the job's transactions did so far; the ones that are gone are forgotten.
    fn saw(&self) {
        let Some((before, mut file)) = self.place.seen_here() else { return };
        let mine = |t: &Transaction| is(t, &self.name) || before.contains(&t.id);
        let now: Vec<String> = self.place.transactions().into_iter().filter(mine).map(|t| t.id).collect();
        if now != before {
            let text = now.join("\n");
            let _ = file.set_len(0).and_then(|()| file.rewind()).and_then(|()| file.write_all(text.as_bytes()));
        }
    }

    /// The job is over.
    pub fn over(self) {
        self.saw();
        // empty first, for another Agora that has just opened it
        let _ = self.file.set_len(0);
        let _ = fs::remove_file(self.place.notes().join(format!("{}.json", self.name)));
    }
}

/// A job whose Agora is gone, this one's from here on.
pub struct Found {
    pub job: Shared,
    pub steps: Vec<Step>,
    pub undo: Undo,
    /// An Agora began it, as its note says; else Settings did, or the device offer.
    pub ours: bool,
    transaction: Option<Transaction>,
    /// What the helper installed for the step the job was at, by name.
    installed: Vec<String>,
    note: Note,
}

/// The jobs that no Agora follows, and what of this account's nobody has shown the end of.
pub fn find(place: &Place) -> Vec<Found> {
    let mine = place.transactions();
    let mut notes = place.noted();
    for t in &mine {
        if !notes.iter().any(|note| is(t, note)) {
            notes.push(t.id.clone());
        }
    }
    notes.iter().filter_map(|note| found(place, note, &mine)).collect()
}

fn found(place: &Place, name: &str, mine: &[Transaction]) -> Option<Found> {
    let mut note = Note::take(place, name)?;
    // read with the lock held: another Agora may have been through with it just now
    let seen = place.seen();
    let its = || mine.iter().filter(|t| is(t, name) && !seen.contains(&t.id));
    let transaction = its().next_back().cloned();
    let kept = note.read();
    let ours = kept.is_some();
    let Some(k) = kept.or_else(|| unnamed(transaction.as_ref()?)) else {
        note.over();
        return None;
    };
    let job = install::queued(&k.id, &k.title, k.op);
    {
        let mut g = job.lock().unwrap();
        install::begin(&mut g, &k.steps);
        (g.step, g.names, g.note) = (k.step, k.names, k.note);
        g.cut = k.step + 1 < k.steps.len();
        if let Some(t) = &transaction {
            g.cancel_file = t.argv[0].clone().into();
        }
    }
    Some(Found { job, steps: k.steps, undo: k.undo, ours, transaction, installed: vec![], note })
}

/// The packages that a transaction which ended well installed.
fn installed(t: &Transaction) -> Vec<String> {
    let plan = pkg_root::plan(&t.argv, &t.uid.to_string(), &|_| true).ok().filter(|p| p.installing);
    plan.filter(|_| t.end.is_some_and(|(code, _)| code == 0)).map_or(vec![], |p| p.packages.iter().map(|p| package(p)).collect())
}

/// The programs that a dead Agora's job of this name left running: yay and what it started, which may build on for a while when
/// only Agora was killed. Each has the job's cancel file in its environment. One that made itself a session of its own is a
/// daemon that stays for others (gpg's agent).
fn left_running(name: &str) -> Vec<i32> {
    let of_the_job = |pid: &i32| {
        let environ = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
        let files = environ.split(|b| *b == 0).filter_map(|v| v.strip_prefix(b"AGORA_CANCEL_FILE="));
        files.into_iter().any(|f| Path::new(OsStr::from_bytes(f)).file_stem().is_some_and(|stem| stem == name))
    };
    let daemon = |pid: &i32| {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        // after the name, which can hold anything: state, parent, group, session
        stat.rsplit(')').next().and_then(|rest| rest.split_whitespace().nth(3)?.parse().ok()) == Some(*pid)
    };
    let all = fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok());
    all.filter(|pid| of_the_job(pid) && !daemon(pid)).collect()
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Ends them, as Cancel does; whoever is still there after five seconds is killed.
fn stop_the_rest(name: &str) {
    let until = Instant::now() + Duration::from_secs(5);
    let mut told = vec![];
    loop {
        let left = left_running(name);
        if left.is_empty() || Instant::now() > until + Duration::from_secs(5) {
            return;
        }
        let late = Instant::now() > until;
        for pid in left {
            if late || !told.contains(&pid) {
                // SAFETY: a signal to a process of this account, by the number it has now
                unsafe { kill(pid, if late { 9 } else { 15 }) };
                told.push(pid);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What a transaction says of itself where no note does: the packages' names are the title.
fn unnamed(t: &Transaction) -> Option<Kept> {
    let words = &t.argv[1..];
    let (id, title, op) = match words {
        [first, verb, ids @ ..] if first == "component" => {
            (t.id.clone(), install::listed(ids).0, if verb == "setup" { Op::Install } else { Op::Remove })
        }
        _ => {
            let plan = pkg_root::plan(&t.argv, &t.uid.to_string(), &|_| true).ok()?;
            if plan.args.iter().any(|a| a == "-Syu") {
                ("*update*".into(), "All updates".into(), Op::UpdateAll)
            } else {
                let names: Vec<String> = plan.packages.iter().map(|p| package(p)).collect();
                (t.id.clone(), install::listed(&names).0, if plan.installing { Op::Install } else { Op::Remove })
            }
        }
    };
    let steps = vec![install::request(words)];
    Some(Kept { id, title, op, steps, step: 0, names: Names::default(), undo: Undo::default(), note: String::new() })
}

/// The name of a package given by its name or as a file (/x/krita-5.3-1-x86_64.pkg.tar.zst).
fn package(given: &str) -> String {
    let file = given.rsplit('/').next().unwrap_or(given);
    let name = if given.starts_with('/') { file.rsplitn(4, '-').last() } else { None };
    name.unwrap_or(given).to_string()
}

/// Shows a job that was found, to its end, as `install::run` does it with one of this Agora's own.
pub fn run(mut f: Found, system: System, repaint: impl Fn() + Send + Sync + 'static, done: impl FnOnce(Status) + Send + 'static) {
    let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(repaint);
    std::thread::spawn(move || {
        if f.ours {
            // its Agora is gone, and what it asked for next would find nobody: no Retry starts beside it
            stop_the_rest(&f.note.name);
        }
        let code = f.transaction.as_ref().map(|t| follow(&f.note.place.run, &t.id, &f.job, &repaint));
        let (seen, name) = (f.note.place.seen(), &f.note.name);
        let its = f.note.place.transactions().into_iter().filter(|t| is(t, name) && !seen.contains(&t.id));
        f.installed = its.flat_map(|t| installed(&t)).collect();
        let end = end(&f, code, &system);
        // a transaction may have ended long before this Agora began
        let over = f.transaction.as_ref().and_then(|t| f.note.place.transactions().into_iter().find(|n| n.id == t.id)?.end);
        let status = install::finish(&f.job, end, &f.undo, over.map_or_else(install::unix_now, |(_, at)| at / 1000));
        f.note.over();
        repaint();
        done(status);
    });
}

/// What a transaction prints goes into the job as it comes; its exit code.
fn follow(run: &Path, id: &str, job: &Shared, repaint: &Arc<dyn Fn() + Send + Sync>) -> i32 {
    let Ok((from, to)) = std::io::pipe() else { return service::follow(run, id, std::io::sink(), std::io::sink()) };
    let reader = install::read_into(Box::new(from), job.clone(), repaint.clone());
    let code = service::follow(run, id, &to, &to);
    drop(to);
    let _ = reader.join();
    code
}

/// How the job ended, for `install::finish`: by the exit code of the transaction that was followed (None: there was none, so the
/// step was cut off), and by what comes after it, which nobody began.
fn end(f: &Found, code: Option<i32>, system: &System) -> Result<Option<i32>, String> {
    let after_update = |step: usize| f.steps.get(step).is_some_and(|(prog, _)| [JOINED, AUR].contains(&prog.as_str()));
    let mut g = f.job.lock().unwrap();
    // a request to the helper is all of a step; of the several that yay and a component's command make the setup is known to be the
    // last, and so is the one after which every app that yay was asked for is installed
    let all_in = |names: &[&str]| !names.is_empty() && names.iter().all(|n| f.installed.iter().any(|i| i == n));
    let setup = f.transaction.as_ref().is_some_and(|t| t.argv[1..].starts_with(&["component", "setup"].map(String::from)));
    g.cut = false;
    match code {
        Some(0) if f.steps[g.step].0 == "pkexec" || setup || all_in(&install::aur_apps(&f.steps[g.step])) => {
            g.names.step_done();
            g.next_step();
        }
        Some(c) if c != 0 && !after_update(g.step) => {
            // maybe the Agora that is gone was told to
            g.cancel_requested |= c == 130;
            return Ok(code);
        }
        _ => {}
    }
    let step = g.step;
    if step == f.steps.len() || g.cancel_requested {
        return Ok(Some(0));
    }
    g.cut = true;
    if !after_update(step) {
        return Err(if g.names.partly() {
            "Agora was closed before the rest was removed".into()
        } else if step > 0 {
            // an install that began with the whole system's update (`install::steps`)
            format!("the system was updated, but Agora was closed before {} was {}", g.title, g.op.done())
        } else {
            "Agora was closed before it finished".into()
        });
    }
    drop(g);
    // the update is done; whether there is anything left to do after it, this computer knows
    let mut left: Vec<(usize, String)> = vec![];
    for (n, (prog, known)) in f.steps.iter().enumerate().skip(step) {
        if prog == JOINED && !(system.joined)().is_empty() {
            left.push((n, format!("the new software for {} was installed", crate::catalog::system_name())));
        } else if prog == AUR && n == step && all_in(&known.iter().map(String::as_str).collect::<Vec<_>>()) {
            // the updates that were known before are all in
        } else if prog == AUR && (system.outside)().is_none_or(|o| !o.foreign.iter().all(|p| o.skip.contains(p))) {
            left.push((n, "the apps from the AUR were updated".into()));
        }
    }
    let mut g = f.job.lock().unwrap();
    g.cut = !left.is_empty();
    if let Some((first, _)) = left.first() {
        g.step = *first;
        let what: Vec<String> = left.into_iter().map(|(_, what)| what).collect();
        let said = if g.note.is_empty() { String::new() } else { format!("{}; ", g.note) };
        g.note = format!("{said}Agora was closed before {}", install::listed(&what).0);
    }
    Ok(Some(0))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::catalog::{system_name, Joined, Outside};

    /// The folders of a computer: the helper's transactions as root writes them down, and an Agora's own state.
    pub struct World(PathBuf);

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The cancel file of a job, whose name is the note's.
    pub fn cancel(name: &str) -> String {
        format!("/run/user/1000/agora/{name}.cancel")
    }

    pub fn step(words: &[&str]) -> Step {
        install::request(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
    }

    /// Looks until it is so, ten seconds at most.
    fn soon(what: &str, so: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !so() {
            assert!(Instant::now() < until, "never came: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    impl World {
        pub fn new(tag: &str) -> World {
            let d = std::env::temp_dir().join(format!("agora-outlived-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("run")).unwrap();
            World(d)
        }

        pub fn place(&self) -> Place {
            Place { run: self.0.join("run"), state: self.0.join("state"), uid: 1000 }
        }

        /// A transaction of the account 1000, with the exit code when it is over.
        pub fn transaction(&self, id: &str, cancel: &str, words: &[&str], code: Option<i32>) {
            self.transaction_of(1000, id, cancel, words, code);
        }

        fn transaction_of(&self, uid: u32, id: &str, cancel: &str, words: &[&str], code: Option<i32>) {
            let mut v = json!({"uid": uid, "cancel": cancel, "words": words, "began": 1});
            if let Some(code) = code {
                (v["code"], v["ended"]) = (code.into(), 2_000_000.into());
            }
            fs::write(self.0.join(format!("run/{id}.new")), v.to_string()).unwrap();
            fs::rename(self.0.join(format!("run/{id}.new")), self.0.join(format!("run/{id}.json"))).unwrap();
        }

        fn says(&self, id: &str, text: &str) {
            let log = File::options().append(true).create(true).open(self.0.join(format!("run/{id}.log")));
            log.unwrap().write_all(text.as_bytes()).unwrap();
        }

        /// Its service runs, as long as this is held.
        pub fn runs(&self, id: &str) -> File {
            let pipe = self.0.join(format!("run/{id}.alive"));
            assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
            File::options().read(true).write(true).open(pipe).unwrap()
        }

        /// An Agora begins the job's step `at`, and is gone.
        pub fn was_at(&self, name: &str, (id, title, op): (&str, &str, Op), steps: &[Step], at: usize) {
            self.was_at_with(name, (id, title, op), steps, at, |_| {}, &Undo::default());
        }

        fn was_at_with(&self, name: &str, job: (&str, &str, Op), steps: &[Step], at: usize, also: impl Fn(&mut Job), undo: &Undo) {
            let job = install::queued(job.0, job.1, job.2);
            let mut g = job.lock().unwrap();
            also(&mut g);
            g.step = at;
            // now or soon (`found_in`): the step before had it too
            let until = Instant::now() + Duration::from_secs(10);
            let mut note = Note::take(&self.place(), name);
            while note.is_none() {
                assert!(Instant::now() < until, "nobody has this note");
                std::thread::sleep(Duration::from_millis(10));
                note = Note::take(&self.place(), name);
            }
            note.unwrap().step(&g, steps, undo);
        }

        fn find(&self) -> Vec<Found> {
            find(&self.place())
        }

        /// The one job that is there to find.
        fn found(&self) -> Found {
            found_in(&self.place())
        }

        /// It, shown to its end, on a computer with this left to do after an update.
        fn ends(&self, joined: usize, foreign: &[&str]) -> Job {
            let f = self.found();
            let job = f.job.clone();
            run_to_its_end(f, joined, foreign);
            assert!(self.find().is_empty(), "it is found once");
            assert_eq!(fs::read_dir(self.place().notes()).unwrap().count(), 0, "no note is left");
            let j = job.lock().unwrap().clone();
            j
        }
    }

    /// The one job that is there to find, now or soon: a program that another test starts has a copy of the lock until its exec.
    fn found_in(place: &Place) -> Found {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let mut found = find(place);
            assert!(found.len() < 2 && Instant::now() < until, "one job is found, not {}", found.len());
            if let Some(f) = found.pop() {
                return f;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn run_to_its_end(f: Found, joined: usize, foreign: &[&str]) {
        let foreign: Vec<String> = foreign.iter().map(|p| p.to_string()).collect();
        let mut system = System::here();
        system.joined = Box::new(move || vec![Joined { package: "notes".into(), name: "Notes".into(), line: String::new() }; joined]);
        system.outside = Box::new(move || Some(Outside { foreign: foreign.clone(), skip: vec!["own-build".into()] }));
        let (job, (tx, rx)) = (f.job.clone(), std::sync::mpsc::channel());
        run(f, system, || {}, move |status| tx.send(status).unwrap());
        let told = rx.recv_timeout(Duration::from_secs(10)).expect("the job ends");
        assert_eq!(told, job.lock().unwrap().status, "the desktop is told what the card says");
    }

    const KRITA: (&str, &str, Op) = ("krita", "Krita", Op::Install);
    pub const INSTALL: [&str; 5] = ["pacman", "-S", "--needed", "--noconfirm", "krita"];

    /// The point of it all: the install that ran on is a job like any other, from its first line to its end.
    #[test]
    fn what_ran_on_is_shown_from_its_beginning_to_its_end() {
        let w = World::new("runs");
        w.was_at("krita-7", KRITA, &[step(&INSTALL)], 0);
        w.transaction("1-1", &cancel("krita-7"), &INSTALL, None);
        w.says("1-1", ":: Retrieving packages...\n(1/2) installing krita-libs...\n");
        let service = w.runs("1-1");
        let f = w.found();
        assert!(w.find().is_empty(), "another Agora leaves it to this one");
        let job = f.job.clone();
        {
            let g = job.lock().unwrap();
            assert_eq!((g.id.as_str(), g.title.as_str(), g.op, &g.status), ("krita", "Krita", Op::Install, &Status::Running));
            assert_eq!(g.cancel_file, Path::new(&cancel("krita-7")), "a cancel is the transaction's");
            assert!(f.ours && !g.full_update());
        }
        let ends = std::thread::spawn(move || run_to_its_end(f, 0, &[]));
        soon("what it printed before", || job.lock().unwrap().log.len() == 2);
        assert_eq!(job.lock().unwrap().whole(), Some(0.0), "the bar is where the install is");
        w.says("1-1", "(2/2) installing krita...\n");
        soon("what it prints", || job.lock().unwrap().whole() == Some(0.5));
        assert_eq!(job.lock().unwrap().status, Status::Running);
        w.transaction("1-1", &cancel("krita-7"), &INSTALL, Some(0));
        drop(service);
        ends.join().unwrap();
        let g = job.lock().unwrap();
        assert_eq!((&g.status, g.log.last().unwrap().as_str(), g.cut), (&Status::Done, "(2/2) installing krita...", false));
        assert!(w.find().is_empty(), "it was shown");
    }

    /// One that ended while no Agora was there is shown once, with the words of today for how it ended.
    #[test]
    fn what_ended_meanwhile_is_shown_once() {
        for (code, status) in [(0, Status::Done), (1, Status::Failed("it stopped with an error (code 1)".into())), (130, Status::Cancelled)]
        {
            let w = World::new("over");
            w.was_at("krita-7", KRITA, &[step(&INSTALL)], 0);
            w.transaction("1-1", &cancel("krita-7"), &INSTALL, Some(code));
            w.says("1-1", "(1/1) installing krita...\n");
            let j = w.ends(0, &[]);
            assert_eq!((&j.status, j.log.len(), j.cut), (&status, 1, false));
            assert_eq!(j.ended, 2000, "it ended then, not now");
        }
        // a service that was killed wrote no end
        let w = World::new("killed");
        w.was_at("krita-7", KRITA, &[step(&INSTALL)], 0);
        w.transaction("1-1", &cancel("krita-7"), &INSTALL, None);
        assert_eq!(w.ends(0, &[]).status, Status::Failed("it stopped with an error (code 247)".into()));
        // another Agora opened the note just before this one was through with it
        let w = World::new("late");
        w.was_at("krita-7", KRITA, &[step(&INSTALL)], 0);
        let file = File::open(w.place().notes().join("krita-7.json")).unwrap();
        w.ends(0, &[]);
        assert!(Note { place: w.place(), name: "krita-7".into(), file }.read().is_none(), "nothing is left to show");
    }

    /// Settings and the device offer leave no note, and one can be damaged: the packages are the title then.
    #[test]
    fn without_a_note_the_packages_are_the_title() {
        let built = "/home/x/.cache/yay/zoom/zoom-6.1-1-x86_64.pkg.tar.zst";
        for (words, title, op) in [
            (&INSTALL[..], "krita", Op::Install),
            (&["pacman", "-S", "--noconfirm", "hunspell-de", "qt6-base", "vlc"], "hunspell-de, qt6-base, and vlc", Op::Install),
            (&["SNAP_PAC_SKIP=y", "pacman", "-S", "--noconfirm", "notes"], "notes", Op::Install),
            (&["pacman", "-U", "--noconfirm", "--config", "/etc/pacman.conf", "--", built], "zoom", Op::Install),
            (&["pacman", "-Rs", "--noconfirm", "hunspell-de"], "hunspell-de", Op::Remove),
            (&["pacman", "-Syu", "--noconfirm"], "All updates", Op::UpdateAll),
            (&["component", "setup", "waydroid", "razer"], "waydroid and razer", Op::Install),
            (&["component", "teardown", "waydroid"], "waydroid", Op::Remove),
        ] {
            let past = r#"{"id": "k", "title": "K", "op": "Installing", "steps": [], "step": 0, "left": [], "gone": [], "dirs": [], "flatpak": null, "note": ""}"#;
            for note in [None, Some(""), Some("{\"id\": \"krita\", \"title\": \"Kri"), Some("[1]"), Some("{\"id\": 7}"), Some(past)] {
                let w = World::new("unnamed");
                if let Some(text) = note {
                    fs::create_dir_all(w.place().notes()).unwrap();
                    fs::write(w.place().notes().join("x-7.json"), text).unwrap();
                }
                w.transaction("1-1", &cancel("x-7"), words, Some(0));
                assert!(!w.found().ours, "{words:?} {note:?}");
                let j = w.ends(1, &["zoom"]);
                assert_eq!((j.title.as_str(), j.op, &j.status, j.cut), (title, op, &Status::Done, false), "{words:?} {note:?}");
                assert_eq!(j.id, if op == Op::UpdateAll { "*update*" } else { "1-1" });
            }
        }
    }

    /// What the device offer asked for is two of them, whose ends are shown at once: neither is shown again.
    #[test]
    fn two_that_end_at_once_are_each_shown_once() {
        for _ in 0..100 {
            let w = World::new("at-once");
            w.transaction("1-1", &cancel("sudo-7"), &INSTALL, Some(0));
            w.transaction("1-2", &cancel("sudo-8"), &["component", "setup", "razer"], Some(0));
            let mut found = vec![];
            while found.len() < 2 {
                found.extend(w.find());
            }
            let ends: Vec<_> = found.into_iter().map(|f| std::thread::spawn(move || run_to_its_end(f, 0, &[]))).collect();
            ends.into_iter().for_each(|end| end.join().unwrap());
            assert_eq!(w.place().seen().len(), 2);
        }
    }

    /// What nobody asked this account for, what a damaged note says of nothing, and what was seen, is no job.
    #[test]
    fn others_and_nothing_are_no_job() {
        let w = World::new("others");
        w.transaction_of(1001, "1-1", "/run/user/1001/agora/krita-7.cancel", &INSTALL, None);
        fs::create_dir_all(w.place().notes()).unwrap();
        fs::write(w.place().notes().join("krita-7.json"), "{").unwrap();
        fs::write(w.0.join("run/1-2.json"), "{\"uid\": 1000, \"cancel\":").unwrap();
        assert!(w.find().is_empty());
        assert_eq!(fs::read_dir(w.place().notes()).unwrap().count(), 0, "the damaged note is gone");
        w.transaction("1-3", &cancel("spell-9"), &INSTALL, Some(0));
        assert_eq!(w.ends(0, &[]).id, "1-3");
        w.transaction("1-4", &cancel("spell-9"), &INSTALL, Some(0));
        assert_eq!(w.ends(0, &[]).id, "1-4", "the next one of the same asker");
        assert_eq!(fs::read_to_string(w.place().state.join("seen")).unwrap(), "1-3\n1-4");
        fs::remove_file(w.0.join("run/1-3.json")).unwrap();
        w.transaction("1-5", &cancel("spell-9"), &INSTALL, Some(0));
        w.ends(0, &[]);
        assert_eq!(fs::read_to_string(w.place().state.join("seen")).unwrap(), "1-4\n1-5", "what is gone is forgotten");
    }

    /// A full update of which only the first step was done: the card says what of the rest there is to do, and Retry begins there.
    #[test]
    fn what_came_after_the_update_waits_for_a_retry() {
        let os = system_name();
        let update = ("*update*", "All updates", Op::UpdateAll);
        let all = install::update_steps(vec![], vec![]);
        let words = ["pacman", "-Syu", "--noconfirm"];
        let (new, aur) = (format!("the new software for {os} was installed"), "the apps from the AUR were updated");
        for (joined, foreign, note, step) in [
            (1, &["zoom", "own-build"][..], format!("Agora was closed before {new} and {aur}"), 1),
            (1, &["own-build"], format!("Agora was closed before {new}"), 1),
            (0, &["zoom"], format!("Agora was closed before {aur}"), 2),
            (0, &["own-build"], String::new(), 1),
        ] {
            let w = World::new("update");
            w.was_at("_update_-7", update, &all, 0);
            w.transaction("1-1", &cancel("_update_-7"), &words, Some(0));
            assert!(w.found().job.lock().unwrap().full_update(), "no Cancel while it runs");
            let j = w.ends(joined, foreign);
            assert_eq!((&j.status, &j.note, j.step, j.cut), (&Status::Done, &note, step, !note.is_empty()));
            assert!(!j.cut || j.again(&all).0 == all[step..], "Retry does the rest");
        }
        // the update itself did not go through
        let w = World::new("no-update");
        w.was_at("_update_-7", update, &all, 0);
        w.transaction("1-1", &cancel("_update_-7"), &words, Some(1));
        let j = w.ends(1, &["zoom"]);
        assert_eq!((j.status, j.cut), (Status::Failed("it stopped with an error (code 1)".into()), false));
        // cut off in the step after it, whatever that step's install came to; what was said before stays said
        for code in [None, Some(0), Some(1), Some(130)] {
            let w = World::new("joined");
            w.transaction("1-1", &cancel("_update_-7"), &words, Some(0));
            w.was_at("_update_-7", update, &all, 1);
            if let Some(code) = code {
                w.transaction("1-2", &cancel("_update_-7"), &["SNAP_PAC_SKIP=y", "pacman", "-S", "--noconfirm", "notes"], Some(code));
            }
            let j = w.ends(usize::from(code != Some(0)), &[]);
            assert_eq!((&j.status, j.cut), (&Status::Done, code != Some(0)), "{code:?}");
        }
        let w = World::new("aur");
        let said = |g: &mut Job| g.note = "not all of it could be installed".into();
        w.was_at_with("_update_-7", update, &all, 2, said, &Undo::default());
        let j = w.ends(1, &["zoom"]);
        assert_eq!(j.note, format!("not all of it could be installed; Agora was closed before {aur}"));
        // a Retry that is cut off again has no update before it
        let w = World::new("retry");
        w.was_at("_update_-7", update, &all[1..], 0);
        let j = w.ends(0, &["zoom"]);
        assert_eq!((&j.status, j.step, j.cut), (&Status::Done, 1, true));
    }

    /// A step that had nothing to follow, or was more than what was followed, is cut off: the words, and what Retry runs.
    #[test]
    fn a_job_that_was_cut_off_says_so_and_can_be_run_again() {
        let closed = "Agora was closed before it finished";
        let (yay, app) = (("yay".to_string(), vec!["-S".to_string(), "zoom".into()]), step(&INSTALL));
        let component =
            ("/usr/lib/agora/sudo".to_string(), ["--broker", "--", "/usr/bin/os-apps", "install", "razer"].map(String::from).to_vec());
        let whole = ["pacman", "-Syu", "--noconfirm"];
        let (update, updated) = (step(&whole), "the system was updated, but Agora was closed before Krita was installed");
        let setup = ["component", "setup", "razer"];
        for (steps, at, words, why, left) in [
            // the password was not given yet; yay was building; it had built a dependency; a component's packages were in
            (vec![app.clone()], 0, None, Some(closed), 0),
            (vec![yay.clone()], 0, None, Some(closed), 0),
            (vec![yay], 0, Some(&INSTALL[..]), Some(closed), 0),
            (vec![component.clone()], 0, Some(&INSTALL), Some(closed), 0),
            (vec![component], 0, Some(&setup), None, 0),
            // an install that began with the system's update
            (vec![update.clone(), app.clone()], 0, Some(&whole), Some(updated), 1),
            (vec![update.clone(), app.clone()], 1, None, Some(updated), 1),
            (vec![update, app], 1, Some(&INSTALL), None, 0),
        ] {
            let w = World::new("cut");
            if at == 1 {
                w.transaction("1-0", &cancel("krita-7"), &whole, Some(0));
            }
            w.was_at("krita-7", KRITA, &steps, at);
            if let Some(words) = words {
                w.transaction("1-1", &cancel("krita-7"), words, Some(0));
            }
            let more = at + 1 < steps.len();
            assert_eq!(w.found().job.lock().unwrap().cut, more, "that the rest is not begun is known from the start");
            let j = w.ends(0, &[]);
            let status = why.map_or(Status::Done, |why| Status::Failed(why.into()));
            assert_eq!((&j.status, j.cut), (&status, why.is_some()), "{steps:?} {words:?}");
            assert!(!j.cut || j.again(&steps).0 == steps[left..], "{steps:?} {words:?}");
        }
        // of the two requests of a component the second one is followed
        let w = World::new("two");
        w.was_at("razer-7", ("razer", "Razer devices", Op::Install), &[("os-apps".into(), vec![])], 0);
        w.transaction("1-1", &cancel("razer-7"), &INSTALL, Some(0));
        w.transaction("1-2", &cancel("razer-7"), &setup, Some(3));
        fs::write(w.0.join("run/1-2.err"), "no such group\n").unwrap();
        let j = w.ends(0, &[]);
        assert_eq!((j.status, j.cut), (Status::Failed("it stopped with an error (code 3)".into()), false));
        assert_eq!(j.log, ["no such group"], "what it says of an error is shown too");
    }

    /// YGG-583: after yay's last transaction there is nothing to do, though yay did not live to say so: what it was asked for is
    /// installed. As long as one of several is not, the job was cut off.
    #[test]
    fn an_aur_app_whose_last_step_ended_is_installed() {
        let file = |name: &str| format!("/home/x/.cache/yay/{name}/{name}-6.1-1-x86_64.pkg.tar.zst");
        let (zoom, slack) = (file("zoom"), file("slack-desktop"));
        let yay = |apps: &[&str]| -> Step {
            let words = ["-S", "--needed", "--noconfirm", "--sudo", install::SUDO_WRAPPER, "base-devel"];
            ("yay".into(), words.iter().chain(apps).map(|w| w.to_string()).collect())
        };
        fn built<'a>(files: &[&'a str]) -> Vec<&'a str> {
            [&["pacman", "-U", "--noconfirm", "--config", "/etc/pacman.conf", "--"], files].concat()
        }
        let needs = ["pacman", "-S", "--needed", "--noconfirm", "base-devel", "libfoo"].to_vec();
        let both = ["zoom", "slack-desktop"];
        for (apps, asked, code, done) in [
            (&both[..1], vec![needs.clone(), built(&[&zoom])], 0, true),
            (&both[..1], vec![built(&[&zoom])], 0, true),
            (&both, vec![built(&[&zoom, &slack])], 0, true),
            (&both, vec![built(&[&slack]), built(&[&zoom])], 0, true),
            (&both, vec![built(&[&zoom])], 0, false),
            (&both[..1], vec![needs], 0, false),
            (&both[..1], vec![built(&[&zoom])], 1, false),
        ] {
            let w = World::new("aur-app");
            w.was_at("zoom-7", ("zoom", "Zoom", Op::Install), &[yay(apps)], 0);
            for (n, words) in asked.iter().enumerate() {
                let code = if n + 1 == asked.len() { code } else { 0 };
                w.transaction(&format!("1-{n}"), &cancel("zoom-7"), words, Some(code));
            }
            let j = w.ends(0, &["zoom"]);
            assert_eq!((j.status == Status::Done, j.cut), (done, !done && code == 0), "{apps:?} {asked:?} {code}");
        }
        // the last step of a full update, by the updates that were known when it began
        for (known, cut) in [(&["zoom"][..], false), (&both, true), (&[], true)] {
            let w = World::new("aur-last");
            let steps = install::update_steps(vec![], known.iter().map(|p| p.to_string()).collect());
            w.was_at("_update_-7", ("*update*", "All updates", Op::UpdateAll), &steps, 2);
            w.transaction("1-1", &cancel("_update_-7"), &built(&[&zoom]), Some(0));
            let j = w.ends(0, &["zoom"]);
            assert_eq!((&j.status, j.cut, j.note.is_empty()), (&Status::Done, cut, !cut), "{known:?}");
        }
    }

    /// YGG-583: yay builds on for a while when only Agora was killed. It is stopped before the card says that the job was cut off
    /// and offers a Retry, however little it listens; another job's programs and a daemon that it started are left alone.
    #[test]
    fn what_a_killed_agora_left_running_is_stopped_first() {
        use std::os::unix::process::CommandExt;
        let me = std::process::id();
        let (mine, other) = (format!("zoom-{me}"), format!("zoom-{me}0"));
        let start = |name: &str, script: &str| {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", script]).env("AGORA_CANCEL_FILE", cancel(name)).process_group(0).stdout(std::process::Stdio::null());
            c.spawn().unwrap()
        };
        let w = World::new("left");
        let ready = w.0.join("ready");
        let mut yay = start(&mine, &format!("trap '' TERM; sleep 60 & touch '{}'; while :; do sleep 0.1; done", ready.display()));
        let mut others = start(&other, "exec sleep 60");
        let pid = w.0.join("agent");
        let mut agent = start(&mine, &format!("exec setsid -f sh -c 'echo $$ > {0}.new; mv {0}.new {0}; exec sleep 60'", pid.display()));
        let of = |name: &str| left_running(name).len();
        agent.wait().unwrap();
        soon("all of them", || ready.exists() && pid.exists() && of(&mine) >= 2 && of(&other) == 1);
        w.was_at(&mine, ("zoom", "Zoom", Op::Install), &[("yay".into(), vec!["-S".into(), "zoom".into()])], 0);
        let f = w.found();
        let job = f.job.clone();
        // a parent that lives has to take their ends, or they stay in /proc
        let reaped = std::thread::spawn(move || yay.wait().unwrap());
        run_to_its_end(f, 0, &[]);
        assert_eq!((of(&mine), of(&other)), (0, 1));
        assert!(job.lock().unwrap().cut);
        reaped.join().unwrap();
        others.kill().unwrap();
        others.wait().unwrap();
        let daemon = fs::read_to_string(pid).unwrap();
        let ended = std::process::Command::new("kill").arg(daemon.trim()).status().unwrap();
        assert!(ended.success(), "it still ran");
    }

    /// A removal of several things that was cut off between two of them names what is gone and what is not.
    #[test]
    fn a_removal_that_was_cut_off_names_what_is_gone() {
        let steps = [step(&["pacman", "-Rs", "--noconfirm", "tarot"]), step(&["pacman", "-Rs", "--noconfirm", "sarina"])];
        let first = Names { left: vec![vec!["Tarot".into()], vec!["Sarina".into()]], gone: vec![] };
        let second = Names { left: vec![vec!["Sarina".into()]], gone: vec!["Tarot".into()] };
        for begun in [1, 2] {
            let w = World::new("removal");
            for (at, names) in [&first, &second].into_iter().enumerate().take(begun) {
                let named = |g: &mut Job| g.names = names.clone();
                w.was_at_with("s-7", ("sarina", "Sarina and its add-ons", Op::Remove), &steps, at, named, &Undo::default());
                if at == 0 {
                    w.transaction("1-1", &cancel("s-7"), &["pacman", "-Rs", "--noconfirm", "tarot"], Some(0));
                }
            }
            let j = w.ends(0, &[]);
            let why = "Agora was closed before the rest was removed. Tarot was removed; Sarina is still installed.";
            assert_eq!((&j.status, j.cut), (&Status::Failed(why.into()), true), "{begun}");
            let (rest, names) = j.again(&steps);
            assert_eq!((rest.as_slice(), &names.left, &names.gone), (&steps[1..], &second.left, &second.gone));
        }
    }

    /// Cancelled while the first of two things was being removed: that is a cancel, and not a job that was cut off.
    #[test]
    fn a_cancel_is_not_a_job_that_was_cut_off() {
        let w = World::new("cancel-removal");
        let steps = [step(&["pacman", "-Rs", "--noconfirm", "tarot"]), step(&["pacman", "-Rs", "--noconfirm", "sarina"])];
        w.was_at("s-7", ("sarina", "Sarina and its add-ons", Op::Remove), &steps, 0);
        // a removal that was cancelled as it ended has no other code
        w.transaction("1-1", "/nowhere/s-7.cancel", &["pacman", "-Rs", "--noconfirm", "tarot"], Some(0));
        let f = w.found();
        install::request_cancel(&f.job);
        let job = f.job.clone();
        run_to_its_end(f, 0, &[]);
        let g = job.lock().unwrap();
        assert_eq!((&g.status, g.cut, g.step), (&Status::Cancelled, false, 1));
    }

    /// Cancel on a job that was found writes the transaction's own cancel file, and what a cancel takes away is as the note says.
    #[test]
    fn a_found_job_is_cancelled_as_it_would_have_been() {
        let w = World::new("cancel");
        let (file, folder) = (w.0.join("krita-7.cancel"), w.0.join("yay/krita"));
        fs::create_dir_all(&folder).unwrap();
        w.was_at_with("krita-7", KRITA, &[step(&INSTALL)], 0, |_| {}, &Undo { dirs: vec![folder.clone()], flatpak: None });
        w.transaction("1-1", file.to_str().unwrap(), &INSTALL, None);
        let service = w.runs("1-1");
        let f = w.found();
        let job = f.job.clone();
        let ends = std::thread::spawn(move || run_to_its_end(f, 0, &[]));
        install::request_cancel(&job);
        assert!(file.exists(), "the helper finds it there");
        w.transaction("1-1", file.to_str().unwrap(), &INSTALL, Some(130));
        drop(service);
        ends.join().unwrap();
        let g = job.lock().unwrap();
        assert_eq!((&g.status, g.phase.as_str()), (&Status::Cancelled, "Canceled. Anything downloaded or installed was removed."));
        assert!(!folder.exists() && !file.exists());
    }

    /// A job's note says which step it is on, is another Agora's to read only when this one is gone, and goes with the job. The
    /// Agora that is killed here is this test's program, started again.
    #[test]
    fn the_note_of_an_agora_that_was_killed_is_the_next_ones() {
        let steps = |d: &Path| {
            // (without the folder the test is over: the shell outlives its Agora, and would wait for ever)
            let wait = format!("echo waits; touch '{0}/waits'; while [ -d '{0}' ] && [ ! -e '{0}/go' ]; do sleep 0.02; done", d.display());
            [("sh".to_string(), vec!["-c".to_string(), "echo first".into()]), ("sh".to_string(), vec!["-c".to_string(), wait])]
        };
        let begin = |d: &Path| {
            let job = install::queued("krita", "Krita", Op::Install);
            install::run(job.clone(), steps(d).to_vec(), Undo::default(), || {}, |_| {});
            job
        };
        if let Some(d) = std::env::var_os("AGORA_KILLED") {
            begin(Path::new(&d));
            std::thread::sleep(Duration::from_secs(20));
            return;
        }
        let w = World::new("dies");
        // the state of the other program's tests is under its own TMPDIR
        let place = Place { state: w.0.join("agora-test"), ..w.place() };
        let name = "again::tests::the_note_of_an_agora_that_was_killed_is_the_next_ones";
        let mut agora = std::process::Command::new(std::env::current_exe().unwrap());
        agora.args(["--exact", name]).env("AGORA_KILLED", &w.0).env("TMPDIR", &w.0).env("XDG_RUNTIME_DIR", &w.0);
        let mut agora = agora.stdout(std::process::Stdio::null()).spawn().unwrap();
        soon("the second step", || w.0.join("waits").exists());
        assert!(find(&place).is_empty(), "it is that Agora's as long as it lives");
        agora.kill().unwrap();
        agora.wait().unwrap();
        fs::write(w.0.join("go"), "").unwrap();
        let f = found_in(&place);
        let g = f.job.lock().unwrap().clone();
        assert_eq!((g.title.as_str(), g.step, &f.steps[..]), ("Krita", 1, &steps(&w.0)[..]));
        // one that ends leaves none
        let job = begin(&w.0);
        soon("the end", || !job.lock().unwrap().status.active());
        let mine = g.cancel_file.file_stem().unwrap().to_owned();
        soon("no note", || !Place::here().notes().join(&mine).with_extension("json").exists());
    }
}
