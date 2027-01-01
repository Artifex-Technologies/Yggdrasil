//! How far step 8 is (YGG-280). Its downloads take minutes (`pacman -S`, the `pacman -Syu` fallback, Flathub), so the install
//! follows the programs it runs there and says `PROGRESS n P text`: P percent of step n is done, and what is being done. A
//! line comes with each package, and at least every `QUIET_MS` or so while a program prints nothing.
//!
//! What the programs print with their output in a pipe, as pacman 7.1.0 and flatpak 1.18.6 did (they draw their bars, sizes
//! and speeds only on a terminal): pacman says how many packages there are, `NAME downloading...` when a download starts (never
//! when it ends) and `installing NAME...` before each package; `flatpak install --noninteractive` says `Installing REF` before
//! each part and never how many there are. Both translate these lines, so a followed program runs in English (sys.rs, `stream`).
//!
//! P counts what those lines say is done. In a silence it goes on, slower and slower, towards what the next lines can say but
//! never as far, and the text says for how long nothing was heard. It never goes back and never reaches its stretch's end.

/// How long a followed program may print nothing before a line is said for it.
pub const QUIET_MS: u64 = 4_000;
/// After this long in silence, half of the way to the next thing the program can say is shown.
const HALF_WAY_MS: f64 = 60_000.0;

/// The parts of one pacman run, as shares of it: until the packages are known, the downloads, the checks and the hooks before
/// the changes, the changes themselves, the hooks after them. A removal has nothing to download: its changes begin early.
const KNOWN: f64 = 0.05;
const DOWNLOADED: f64 = 0.60;
const CHECKED: f64 = 0.67;
const REMOVAL_CHECKED: f64 = 0.10;
const CHANGED: f64 = 0.95;
/// So many downloads run side by side (pacman.conf's ParallelDownloads: 5 as Arch ships it, 8 on Labyrinth): the last ones
/// started may all still be under way, and are not counted as done.
const SIDE_BY_SIDE: usize = 8;

/// News from a program: the share of its work done, the share the next news can bring, and what it is doing.
type News = (f64, f64, String);

fn packages(n: usize) -> String {
    if n == 1 {
        "1 package".into()
    } else {
        format!("{n} packages")
    }
}

/// What a pacman run has said so far.
#[derive(Default)]
struct Pacman {
    removal: bool,
    packages: usize,
    downloads: usize,
    changes: usize,
    hooks_after: bool,
}

impl Pacman {
    fn heard(&mut self, line: &str) -> Option<News> {
        let checked = if self.removal { REMOVAL_CHECKED } else { CHECKED };
        // "Packages (12) a-1-1  b-1-1", or with VerbosePkgLists "Package (12)  New Version  ..."
        if let Some(n) = ["Packages (", "Package ("].iter().find_map(|p| line.strip_prefix(p)?.split_once(')')?.0.parse().ok()) {
            self.packages = n;
            let next = if self.removal { checked } else { DOWNLOADED };
            return Some((KNOWN, next, packages(n)));
        }
        if let Some(name) = line.strip_suffix(" downloading...") {
            if self.packages == 0 {
                return Some((0.0, KNOWN, format!("downloading the package list {name}")));
            }
            self.downloads += 1;
            let done = self.downloads.saturating_sub(SIDE_BY_SIDE) as f64 / self.packages.max(self.downloads) as f64;
            let text = format!("downloading {name} (download {}, {} in all)", self.downloads, packages(self.packages));
            return Some((KNOWN + (DOWNLOADED - KNOWN) * done, DOWNLOADED, text));
        }
        if self.packages == 0 {
            return None;
        }
        if line == "checking package integrity..." {
            return Some((DOWNLOADED, checked, "checking the packages".into()));
        }
        if line == ":: Running post-transaction hooks..." {
            self.hooks_after = true;
            return Some((CHANGED, 1.0, "finishing up the packages".into()));
        }
        // a hook, "( 3/12) Updating the desktop file MIME type cache..."
        if let Some((count, what)) = line.strip_prefix('(').and_then(|l| l.split_once(") ")).filter(|_| self.hooks_after) {
            let (i, n) = count.split_once('/')?;
            let (i, n): (usize, usize) = (i.trim().parse().ok()?, n.parse().ok()?);
            if i == 0 || i > n {
                return None;
            }
            let at = |k: usize| CHANGED + (1.0 - CHANGED) * k as f64 / n as f64;
            return Some((at(i - 1), at(i), format!("{} ({i} of {n})", what.trim_end_matches('.'))));
        }
        let (doing, name) = line.strip_suffix("...")?.split_once(' ')?;
        // a package's own script may say something alike ("installing the fonts..."): a package's name is one word
        if !["installing", "upgrading", "reinstalling", "downgrading", "removing"].contains(&doing) || name.contains(' ') {
            return None;
        }
        self.changes = (self.changes + 1).min(self.packages);
        let at = |k: usize| checked + (CHANGED - checked) * k as f64 / self.packages as f64;
        let text = format!("{doing} {name} ({} of {})", self.changes, self.packages);
        Some((at(self.changes - 1), at(self.changes), text))
    }
}

/// What the program under way is followed by.
enum Program {
    /// It says nothing about how far it is.
    Other,
    Pacman(Pacman),
    /// The parts of an app begun so far (its runtime's parts first, then the app).
    Flatpak(usize),
    /// The second copy of the system, when its updates broke off.
    Unsquashfs,
}

impl Program {
    fn of(argv: &[String]) -> Program {
        match (argv.first().map(String::as_str), argv.get(1).map(String::as_str)) {
            (Some("pacman"), Some(op)) if op.starts_with("-S") => Program::Pacman(Pacman::default()),
            (Some("pacman"), Some(op)) if op.starts_with("-R") => Program::Pacman(Pacman { removal: true, ..Default::default() }),
            (Some("flatpak"), Some("install")) => Program::Flatpak(0),
            (Some("unsquashfs"), _) => Program::Unsquashfs,
            _ => Program::Other,
        }
    }

    fn heard(&mut self, line: &str) -> Option<News> {
        match self {
            Program::Other => None,
            // with -percentage, a number a line
            Program::Unsquashfs => {
                let n: u32 = line.parse().ok().filter(|n| *n <= 100 && *n % 5 == 0)?;
                let at = |n: u32| f64::from(n.min(100)) / 100.0;
                Some((at(n), at(n + 5), format!("setting up the system without the updates ({n} % copied)")))
            }
            Program::Pacman(p) => p.heard(line),
            Program::Flatpak(begun) => {
                // "Installing runtime/org.example.Platform/x86_64/1", or Updating
                let (doing, part) = line.split_once(' ')?;
                let name = part.split('/').nth(1).filter(|_| ["Installing", "Updating"].contains(&doing))?;
                *begun += 1;
                // how many there are is not said: each one begun leaves less to come
                let at = |k: usize| k as f64 / (k + 4) as f64;
                Some((at(*begun - 1), at(*begun), format!("{} {name} from Flathub (part {begun})", doing.to_lowercase())))
            }
        }
    }
}

/// How far a step is, as a share of it (0 to 1).
pub struct Progress {
    step: usize,
    done: f64,
    /// Where the stretch under way ends (the account, the browsers ...).
    until: f64,
    program: Program,
    /// Where the program under way began, and where its part of the stretch ends: the stretch's end, but for one of a run of
    /// programs (`shared`).
    began: f64,
    ends: f64,
    /// So many more programs share what is left of the stretch.
    sharing: usize,
    /// The silence: where it began, the share it goes towards, and since when.
    from: f64,
    towards: f64,
    since: u64,
    /// What is being done, and since when.
    text: String,
    told: u64,
    /// When a line was last said.
    said: u64,
}

impl Progress {
    /// Step `step` begins `now` (milliseconds, as every time here).
    pub fn new(step: usize, now: u64) -> Progress {
        Progress {
            step,
            done: 0.0,
            until: 0.0,
            program: Program::Other,
            began: 0.0,
            ends: 0.0,
            sharing: 0,
            from: 0.0,
            towards: 0.0,
            since: now,
            text: String::new(),
            told: now,
            said: now,
        }
    }

    /// The line for how far it is.
    pub fn line(&self) -> String {
        format!("PROGRESS {} {:.4} {}", self.step, self.done * 100.0, self.text).trim_end().to_string()
    }

    /// The stretch under way is done, and the next one, up to `until` of the step, begins: its line.
    pub fn stretch(&mut self, until: f64, text: &str, now: u64) -> String {
        self.done = self.until;
        self.until = until;
        self.ends = until;
        self.sharing = 0;
        self.program = Program::Other;
        self.doing(text, now);
        self.goes_on(now);
        self.said = now;
        self.line()
    }

    /// What is being done now, as an INFO line says it.
    pub fn doing(&mut self, text: &str, now: u64) {
        self.text = text.to_string();
        self.told = now;
    }

    /// A program begins (its own arguments, not the chroot's around it).
    pub fn program(&mut self, argv: &[String], now: u64) {
        self.program = Program::of(argv);
        self.began = self.done;
        // an equal part of what is left for each of them, and one for what comes after them
        self.ends = self.done + (self.until - self.done) / (self.sharing + 1) as f64;
        self.sharing = self.sharing.saturating_sub(1);
        self.goes_on(now);
    }

    /// The next `n` programs are a run of the same kind (packages removed one at a time): each gets a part of what is left of
    /// the stretch, not the first nearly all of it, and a part stays for what comes after them.
    pub fn shared(&mut self, n: usize) {
        self.sharing = n;
    }

    /// Until something is heard: a tenth of what is left of its part, as nothing says how much this program is of it.
    fn goes_on(&mut self, now: u64) {
        self.towards = self.done + (self.ends - self.done) / 10.0;
        self.from = self.done;
        self.since = now;
    }

    /// A line of the program under way, or None when it printed nothing for a while: the line to say for it, if any.
    pub fn heard(&mut self, line: Option<&str>, now: u64) -> Option<String> {
        if let Some((done, next, text)) = line.and_then(|l| self.program.heard(l.trim())) {
            let at = |share: f64| self.began + (self.ends - self.began) * share;
            let (done, next) = (at(done), at(next));
            self.done = self.done.max(done);
            self.goes_on(now);
            self.towards = self.towards.max(next);
            self.doing(&text, now);
            self.said = now;
            return Some(self.line());
        }
        // also when it does print, but nothing that says how far it is
        if now.saturating_sub(self.said) < QUIET_MS {
            return None;
        }
        self.said = now;
        let quiet = now.saturating_sub(self.since) as f64;
        self.done = self.from + (self.towards - self.from) * quiet / (quiet + HALF_WAY_MS);
        let s = now.saturating_sub(self.told) / 1000;
        let time = if s < 60 { format!("{s} s") } else { format!("{} min {} s", s / 60, s % 60) };
        Some(format!("{}, still working ({time})", self.line()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &str) -> Vec<String> {
        a.split(' ').map(str::to_string).collect()
    }

    /// The lines a program's output brings, each heard a millisecond after the one before: (percent, text).
    fn lines(program: &str, output: &str) -> Vec<(f64, String)> {
        let mut p = Progress::new(8, 0);
        p.stretch(1.0, "beginning", 0);
        p.program(&argv(program), 0);
        let said: Vec<String> = output.lines().zip(1..).filter_map(|(l, now)| p.heard(Some(l), now)).collect();
        let said = said.iter().map(|l| {
            let (at, text) = l.strip_prefix("PROGRESS 8 ").unwrap().split_once(' ').unwrap();
            (at.parse().unwrap(), text.to_string())
        });
        said.collect()
    }

    fn texts(said: &[(f64, String)]) -> Vec<&str> {
        said.iter().map(|(_, t)| t.as_str()).collect()
    }

    /// `pacman -Syu --needed --noconfirm NAME` with its output in a pipe, as pacman 7.1.0 printed it (made-up packages).
    const SYU: &str = ":: Synchronizing package databases...
 core downloading...
 extra downloading...
:: Starting full system upgrade...
resolving dependencies...
looking for conflicting packages...

Packages (3) nss-2-1  lib1-2-1  firefox-1-1

Total Download Size:   4.01 MiB
Total Installed Size:  0.01 MiB

:: Proceed with installation? [Y/n]\x20
:: Retrieving packages...
 firefox-1-1-any downloading...
 nss-2-1-any downloading...
checking keyring...
checking package integrity...
loading package files...
checking for file conflicts...
checking available disk space...
:: Running pre-transaction hooks...
(1/1) Looking first...
:: Processing package changes...
upgrading nss...
reinstalling lib1...
(1/9) a package's own script
installing the fonts...
installing firefox...
:: Running post-transaction hooks...
(1/2) Arming ConditionNeedsUpdate...
(2/2) Updating the desktop file MIME type cache...
";

    #[test]
    fn what_pacman_prints_into_a_pipe() {
        let said = lines("pacman -Syu --needed --noconfirm firefox", SYU);
        assert_eq!(
            texts(&said),
            [
                "downloading the package list core",
                "downloading the package list extra",
                "3 packages",
                "downloading firefox-1-1-any (download 1, 3 packages in all)",
                "downloading nss-2-1-any (download 2, 3 packages in all)",
                "checking the packages",
                "upgrading nss (1 of 3)",
                "reinstalling lib1 (2 of 3)",
                "installing firefox (3 of 3)",
                "finishing up the packages",
                "Arming ConditionNeedsUpdate (1 of 2)",
                "Updating the desktop file MIME type cache (2 of 2)",
            ]
        );
        let at: Vec<f64> = said.iter().map(|(p, _)| *p).collect();
        assert!(at.windows(2).all(|w| w[0] <= w[1]), "{at:?}");
        assert_eq!((at[4], at[5]), (5.0, 60.0), "downloads under way are not counted as done");
        assert!(at[6] < at[7] && at[7] < at[8] && at[11] < 100.0, "{at:?}");
        // with pacman.conf's VerbosePkgLists the packages are a table
        let table = SYU.replace("Packages (3) nss-2-1  lib1-2-1  firefox-1-1", "Package (3)  New Version  Net Change  Download Size");
        assert_eq!(lines("pacman -S --needed --noconfirm firefox", &table), said);
    }

    /// Many downloads: only those that can no longer be under way count.
    #[test]
    fn downloads_that_must_have_ended_count() {
        let begun: String = (1..=100).map(|i| format!(" lib{i}-1-1-any downloading...\n")).collect();
        let said = lines("pacman -S x", &format!("Packages (100) lib1-1-1\n{begun}"));
        assert_eq!(said[8].0, 5.0);
        assert!((said[58].0 - (5.0 + 55.0 * 0.5)).abs() < 0.001, "50 of 100 have ended: {:?}", said[58]);
        assert!(said[100].0 < 60.0);
    }

    #[test]
    fn a_removal_and_flathub() {
        let removal = "checking dependencies...\n\nPackages (2) lib1-1-1  app-1-1\n\nTotal Removed Size:  0.01 MiB\n\n:: Processing package changes...\nremoving app...\nremoving lib1...\n";
        let said = lines("pacman -Rns --noconfirm app", removal);
        assert_eq!(texts(&said), ["2 packages", "removing app (1 of 2)", "removing lib1 (2 of 2)"]);
        assert!(said[1].0 < said[2].0);
        // flatpak 1.18.6 install -y --noninteractive
        let flathub = "Installing runtime/org.example.Platform/x86_64/1\nInstalling app/org.example.App/x86_64/stable\n";
        let said = lines("flatpak install --system -y --noninteractive flathub org.example.App", flathub);
        assert_eq!(
            texts(&said),
            ["installing org.example.Platform from Flathub (part 1)", "installing org.example.App from Flathub (part 2)"]
        );
        assert!(said[0].0 < said[1].0 && said[1].0 < 100.0);
        // a program that says nothing about how far it is, whatever it prints
        assert_eq!(lines("pacman -Q app", "installing app...\n"), []);
    }

    #[test]
    fn a_second_copy_of_the_system() {
        let said = lines("unsquashfs -f -percentage -d /mnt /airootfs.sfs", "0\n3\n50\nParallel unsquashfs: 8 processors\n100\n");
        assert_eq!(said.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0.0, 50.0, 100.0]);
        assert_eq!(said[1].1, "setting up the system without the updates (50 % copied)");
    }

    /// Eight packages removed one at a time, one of them kept (its program fails at once): each moves the bar by about as much,
    /// and what comes after them still can.
    #[test]
    fn a_run_of_removals_shares_the_stretch() {
        let mut p = Progress::new(8, 0);
        p.stretch(1.0, "removing what you didn't choose", 0);
        p.shared(8);
        let mut at = vec![p.done];
        for i in 0..8 {
            p.program(&argv("pacman -Rns --noconfirm x"), i);
            if i != 3 {
                for line in
                    ["Packages (1) x-1-1", "removing x...", ":: Running post-transaction hooks...", "(1/1) Arming ConditionNeedsUpdate..."]
                {
                    p.heard(Some(line), i).unwrap();
                }
            }
            at.push(p.done);
        }
        for (i, w) in at.windows(2).enumerate() {
            assert!(if i == 3 { w[0] == w[1] } else { (0.08..0.16).contains(&(w[1] - w[0])) }, "{i}: {at:?}");
        }
        p.program(&argv("pacman -Rns --noconfirm y"), 9);
        p.heard(Some("Packages (1) y-1-1"), 9).unwrap();
        assert!(at[8] < p.done && p.done < 1.0, "{} after {at:?}", p.done);
    }

    /// Two hours without a word: a line every four seconds, always further on for the first of them, never at the end; and
    /// what then comes does not take it back.
    #[test]
    fn a_long_silence_never_reaches_the_end() {
        let mut p = Progress::new(8, 0);
        p.stretch(0.5, "beginning", 0);
        p.program(&argv("pacman -S firefox"), 0);
        p.heard(Some("Packages (1) firefox-1-1"), 1000);
        p.heard(Some(" firefox-1-1-any downloading..."), 1000);
        assert_eq!(p.heard(None, 1000 + QUIET_MS - 1), None);
        let at = |line: &str| line.split(' ').nth(2).unwrap().parse::<f64>().unwrap();
        let mut last = 2.5;
        for i in 1..=1800 {
            let line = p.heard(None, 1000 + i * QUIET_MS).unwrap();
            assert!(at(&line) > last || i > 900 && at(&line) >= last, "{i}: {line} after {last}");
            last = at(&line);
            if i == 20 {
                assert!(
                    line.ends_with(" downloading firefox-1-1-any (download 1, 1 package in all), still working (1 min 20 s)"),
                    "{line}"
                );
            }
        }
        assert!(last < 30.0, "the downloads end at 60 % of the stretch: {last}");
        let next = p.heard(Some("checking package integrity..."), 7_300_000).unwrap();
        assert_eq!(next, "PROGRESS 8 30.0000 checking the packages");
        assert_eq!(p.stretch(0.75, "the next", 7_300_001), "PROGRESS 8 50.0000 the next");
        // a long silence before the first word went further than that word can say: the bar stays, and goes on from there
        p.program(&argv("pacman -Syu firefox"), 7_300_001);
        let quiet = at(&p.heard(None, 10_900_001).unwrap());
        let core = at(&p.heard(Some(" core downloading..."), 10_900_002).unwrap());
        assert!(quiet > 51.25 && core >= quiet, "{quiet} {core}");
        assert!(at(&p.heard(None, 10_960_002).unwrap()) > core);
    }
}
