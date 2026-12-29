//! `--updates`: the updates since the medium was made, fetched onto the new disk while the install goes on (Labyrinth LAB-230).
//! An OS asks for it with `updates = yes` in its installer integration. Nothing uses what it fetches yet: the install ends it
//! when the rest of the choices has come and deletes its folder.
//!
//! The install starts it beside itself once the new system's file systems are mounted (`Ctx::start_updates`), in a process
//! namespace of its own: pacman's downloader and gpg-agent outlive a pacman that is ended, and either would keep the new
//! system mounted and its encryption open. In that namespace this program is the first process, so all of them end with it.
//! On its standard input come the choices (one line of JSON, as for `--prefetch`), then one line once the new system's own
//! package database is whole (the end of step 6). When that input closes, it ends at once, whatever it is doing; so it also
//! ends when the install is killed.
//!
//! What is fetched is what `pacman -Su` and the chosen packages would take, with fresh lists, in a private database in the new
//! system's `FOLDER`: against the live system's list of installed packages while the copy runs, and against the new system's
//! afterwards, when what the medium or the hardware made unnecessary is gone from it. Packages come in batches, the smallest
//! first, so drivers and kernels come last and a stop loses little (pacman keeps nothing of a run that was ended). Keyring
//! packages come before all others: pacman checks each package's signature as it comes in, and one signed with a key newer
//! than the medium would fail. They go into a private copy of the live system's keyring.
//!
//! Lines: `UPDATES n total bytes total_bytes` (packages and bytes that are in), then `UPDATES READY` (all are in and checked)
//! or `UPDATES OFF why`.

use std::collections::HashSet;
use std::sync::mpsc::Receiver;

use crate::install::{copy_keyring, Ctx};
use crate::prefetch::wanted;
use crate::py::{self, Fail, R};
use crate::pyjson::{dict, Py};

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
fn unfinished(pkg: &str) -> Vec<String> {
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

const NO_PACKAGE: &str = "a package could not be downloaded or checked";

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

    /// NetworkManager's word on the connection: 1 metered, 3 probably (2 and 4: not; without an answer: not).
    fn metered(&mut self) -> R<bool> {
        let nm = "org.freedesktop.NetworkManager";
        let argv = ["busctl", "get-property", nm, "/org/freedesktop/NetworkManager", nm, "Metered"].map(String::from);
        Ok(matches!(self.sys.run(&argv, None)?.stdout.trim(), "u 1" | "u 3"))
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

    /// Room for what is missing; `copying`: the new system is not whole yet, and what its copy still takes counts as taken.
    fn updates_room(&mut self, dir: &str, items: &[Item], copying: bool) -> R<bool> {
        let r = self.sys.run(&["df", "--output=avail,used", "-B1", dir].map(String::from), None)?;
        let numbers: Vec<i128> = r.stdout.lines().nth(1).unwrap_or("").split_whitespace().filter_map(|w| w.parse().ok()).collect();
        let [avail, used] = numbers[..] else { return Ok(false) };
        let copy = if copying { (installed_size(&py::join(&self.host.pacman_db, "local")) - used).max(0) } else { 0 };
        Ok(items.iter().filter(|i| !i.have).map(|i| i.size).sum::<i128>() + copy + MARGIN <= avail)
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

    /// Everything on the list; `Ok(None)`: the new system became whole meanwhile (`system`), and the list has to be made anew.
    fn updates_fetch(&mut self, dir: &str, mut items: Vec<Item>, new_keys: &mut bool, system: Option<&Receiver<()>>) -> R<Option<bool>> {
        self.say("UPDATES", &count(&items, 0))?;
        let (first, rest): (Vec<Item>, Vec<Item>) = items.iter().cloned().partition(is_keyring);
        let first = batches(&first);
        let keyrings = first.len();
        for (n, batch) in first.into_iter().chain(batches(&rest)).enumerate() {
            if n == keyrings && std::mem::take(new_keys) {
                self.new_keys(dir, &items)?;
            }
            if system.is_some_and(|s| s.try_recv().is_ok()) {
                return Ok(None);
            }
            if !self.tries(&mut |me| me.updates_batch(dir, &items, &batch))? {
                return Ok(Some(false));
            }
            for item in items.iter_mut().filter(|i| batch.iter().any(|b| b.name == i.name)) {
                item.have = true;
            }
            self.say("UPDATES", &count(&items, 0))?;
        }
        Ok(Some(true))
    }

    fn updates_run(&mut self, choices: &Py, dir: &str, system: &Receiver<()>) -> R<Off> {
        if self.sys.euid() != 0 {
            return Ok(Some("it needs root"));
        }
        if self.metered()? {
            return Ok(Some("the connection is metered"));
        }
        self.updates_keyring()?;
        self.private_db(dir, &|conf| conf.to_string())?;
        let sync = self.updates_pacman(dir, &["-Sy"]);
        if !self.tries(&mut |me| Ok(me.sys.run(&sync, None)?.code == 0))? {
            return Ok(Some("the package mirrors could not be reached"));
        }
        let mut copying = true;
        let mut new_keys = true;
        loop {
            let mut names = self.updates_chosen(dir, choices)?;
            let r = loop {
                let mut args = vec!["-Sup", "--print-format", FORMAT];
                args.extend(names.iter().map(String::as_str));
                let r = self.sys.run(&self.updates_pacman(dir, &args), None)?;
                // a chosen package the mirrors do not have: the updates alone
                if r.code == 0 || names.is_empty() {
                    break r;
                }
                names.clear();
            };
            if r.code != 0 {
                return Ok(Some("the updates could not be worked out"));
            }
            let pkg = py::join(dir, "pkg");
            let items = listed(&r.stdout, &|file| file_length(&py::join(&pkg, file)));
            if !self.updates_room(dir, &items, copying)? {
                return Ok(Some("there is not enough room on the disk"));
            }
            match self.updates_fetch(dir, items, &mut new_keys, copying.then_some(system))? {
                Some(false) => return Ok(Some(NO_PACKAGE)),
                Some(true) if !copying => {
                    // all of them once more as one update: every signature and checksum
                    let mut args = vec!["-Suw"];
                    args.extend(names.iter().map(String::as_str));
                    if self.sys.run(&self.updates_pacman(dir, &args), None)?.code != 0 {
                        return Ok(Some(NO_PACKAGE));
                    }
                    self.say("UPDATES", "READY")?;
                    return Ok(None);
                }
                // the first list is in; the second needs the new system's own database
                Some(true) if system.recv().is_err() => return Ok(None),
                _ => {}
            }
            copying = false;
            let local = py::join(&py::join(dir, "db"), "local");
            std::fs::remove_file(&local).map_err(|e| py::oserror(&e, &local))?;
            py::symlink(&format!("{}/var/lib/pacman/local", self.os.target), &local)?;
        }
    }

    /// The whole --updates run (see the module's text); `system` gets one message once the new system's database is whole. The
    /// exit code.
    pub fn updates(&mut self, choices: &Py, system: &Receiver<()>) -> R<i32> {
        let dir = format!("{}{FOLDER}", self.os.target);
        let why = match self.updates_run(choices, &dir, system) {
            Ok(None) => return Ok(0),
            Ok(Some(why)) => why.to_string(),
            Err(Fail::Stop(m) | Fail::Crash(m)) => format!("unexpected: {m}"),
        };
        self.say("UPDATES", &format!("OFF {why}"))?;
        Ok(3)
    }

    /// The install's side: `--updates` started beside it, when the OS asks for it. Never a reason to stop.
    pub(crate) fn start_updates(&mut self, plan: &Py) -> R<()> {
        if !self.os.updates {
            return Ok(());
        }
        // asked here: in a process namespace of its own systemctl gets no answer from systemd
        if !self.live_keyring_ready()? {
            return self.say("UPDATES", "OFF the live system's package keyring is not made yet");
        }
        // only what decides the packages: never a password
        let choices = ["browsers", "extras"].into_iter().filter_map(|k| Some((k, plan.get(k)?.clone()))).collect();
        let program = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let argv = ["unshare", "--pid", "--fork", "--mount-proc", &program, "--updates"].map(String::from);
        match self.sys.beside(&argv) {
            Ok(mut running) => {
                running.tell(&dict(choices).dumps());
                self.fetching = Some(running);
                Ok(())
            }
            Err(Fail::Stop(m) | Fail::Crash(m)) => self.say("INFO", &format!("the updates are not fetched: {m}")),
        }
    }

    /// The new system's own package database is whole (the end of step 6).
    pub(crate) fn updates_system_whole(&mut self) {
        if let Some(running) = &mut self.fetching {
            running.tell("whole");
        }
    }

    /// Ends `--updates`, waits until everything it started is gone, and deletes what it fetched.
    pub(crate) fn end_updates(&mut self) {
        if let Some(mut running) = self.fetching.take() {
            running.end();
            let _ = std::fs::remove_dir_all(format!("{}{FOLDER}", self.os.target));
            let _ = std::fs::remove_dir_all(&self.host.updates);
        }
    }
}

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
