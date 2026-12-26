//! Restore points: Snapper's snapshots of the system (btrfs). Read, create and delete them without the command line.
//! Going back to one is not done from here (it changes what the computer boots into): the page says how (`going_back`), from
//! what the operating system's `recovery` integration says it has (Safe Mode's Undo the last update, a program that puts a
//! restore point back, the boot menu's older versions) and the boot loader (the boot menu's are named only on systemd-boot).

use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub struct Snap {
    pub number: u64,
    /// "single", "pre" or "post".
    pub kind: String,
    /// "2026-10-16 08:00:19", local time.
    pub date: String,
    pub description: String,
    /// "timeline", "number", "" ... (how Snapper tidies it up later).
    pub cleanup: String,
    /// Marked important by whoever made it: never tidied away.
    pub important: bool,
    /// For a "post" snapshot, the description of the "pre" one it closes (empty when there is none or it is gone): snap-pac
    /// names the pacman command only in the pre one and lists the packages in the post one.
    pub pre_description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Snapper is not installed or the system is not btrfs.
    Unavailable(String),
    /// Snapper refuses this user (ALLOW_USERS is empty).
    NoPermission,
    Ready(Vec<Snap>),
}

/// The list out of `snapper --jsonout -c root list`: newest first, without the "current" pseudo entry (number 0).
pub fn parse_list(json: &str) -> Vec<Snap> {
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    // each snapshot with the number of the "pre" one it closes, if it is a "post" one
    let read: Vec<(Snap, Option<u64>)> = v
        .get("root")
        .and_then(|r| r.as_array())
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let number = s.get("number")?.as_u64()?;
            if number == 0 {
                return None;
            }
            let snap = Snap {
                number,
                kind: s.get("type").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                date: s.get("date").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                description: s.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                cleanup: s.get("cleanup").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                important: s.get("userdata").and_then(|u| u.get("important")).and_then(|x| x.as_str()) == Some("yes"),
                pre_description: String::new(),
            };
            Some((snap, s.get("pre-number").and_then(|x| x.as_u64())))
        })
        .collect();
    let pre_description = |pre: Option<u64>| {
        read.iter().find(|(s, _)| Some(s.number) == pre && s.kind == "pre").map(|(s, _)| s.description.clone()).unwrap_or_default()
    };
    let mut out: Vec<Snap> = read.iter().map(|(s, pre)| Snap { pre_description: pre_description(*pre), ..s.clone() }).collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.number));
    out
}

/// What to call a snapshot in the list. A pair snap-pac (snapper's pacman hook) took around a pacman command reads in plain
/// words ("Before an update", "After installing foo"); any other description stays as it is.
pub fn title(s: &Snap) -> String {
    match (s.description.as_str(), s.kind.as_str()) {
        ("timeline", _) => "Automatic (hourly)".to_string(),
        ("", "pre") => "Before a change".to_string(),
        ("", "post") => "After a change".to_string(),
        ("", _) => format!("Restore point {}", s.number),
        (d, "pre") => pacman_change(d).map_or_else(|| d.to_string(), |c| format!("Before {c}")),
        (d, "post") => pacman_change(&s.pre_description).map_or_else(|| d.to_string(), |c| format!("After {c}")),
        (d, _) => d.to_string(),
    }
}

/// snap-pac 3 cuts its descriptions to this many characters (its `desc_limit`; Labyrinth keeps the default).
const SNAP_PAC_DESC_LIMIT: usize = 72;

/// How many package names a title lists before it counts them instead.
const NAMES_SHOWN: usize = 3;

/// pacman's options that take a value in the next word (or after "=").
const PACMAN_VALUE_OPTIONS: &[&str] = &[
    "--arch",
    "--assume-installed",
    "--cachedir",
    "--color",
    "--config",
    "--dbpath",
    "--gpgdir",
    "--hookdir",
    "--ignore",
    "--ignoregroup",
    "--logfile",
    "--overwrite",
    "--print-format",
    "--root",
    "--sysroot",
];

/// What a pre snapshot's description says pacman did, as snap-pac writes it (pacman's command line, `pacman -Syu`), in plain
/// words: "an update", "installing foo", "removing foo and bar", "installing 12 packages". None for anything else.
fn pacman_change(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.first()?.rsplit('/').next() != Some("pacman") {
        return None;
    }
    // A line as long as snap-pac's limit may end in the middle of a word: a target there is counted, not named.
    let cut = line.chars().count() >= SNAP_PAC_DESC_LIMIT;
    let (mut op, mut update, mut targets, mut more) = (None, false, Vec::new(), false);
    let (mut rest, mut only_targets) = (words.iter().enumerate().skip(1), false);
    while let Some((i, &w)) = rest.next() {
        if only_targets || !w.starts_with('-') || w == "-" {
            if cut && i == words.len() - 1 {
                more = true;
            } else {
                targets.push(w);
            }
        } else if w == "--" {
            only_targets = true;
        } else if let Some(long) = w.strip_prefix("--") {
            match long {
                "sync" => op = Some('S'),
                "remove" => op = Some('R'),
                "upgrade" => op = Some('U'),
                "database" | "query" | "files" | "deptest" | "version" | "help" => op = Some('-'),
                "sysupgrade" => update = true,
                _ if PACMAN_VALUE_OPTIONS.contains(&w) => {
                    rest.next();
                }
                _ => {}
            }
        } else {
            for (at, c) in w.char_indices().skip(1) {
                match c {
                    'S' | 'R' | 'U' => op = Some(c),
                    'D' | 'Q' | 'F' | 'T' | 'V' | 'h' => op = Some('-'),
                    'u' => update = true,
                    // --dbpath and --root: the value is the rest of the word or the next one
                    'b' | 'r' => {
                        if at + 1 == w.len() {
                            rest.next();
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    let names: Vec<String> = targets.iter().map(|t| package_name(t, op == Some('U'))).collect();
    let packages = |verb: &str| match (names.as_slice(), more) {
        ([], true) => Some(format!("{verb} packages")),
        ([], false) => None,
        (n, true) => Some(format!("{verb} more than {}", count(n.len()))),
        (n, false) if n.len() > NAMES_SHOWN => Some(format!("{verb} {}", count(n.len()))),
        ([one], false) => Some(format!("{verb} {one}")),
        ([first @ .., last], false) => Some(format!("{verb} {} and {last}", first.join(", "))),
    };
    match op? {
        'S' if update => Some(packages("installing").map_or("an update".to_string(), |p| format!("an update and {p}"))),
        'S' | 'U' => packages("installing"),
        'R' => packages("removing"),
        _ => None,
    }
}

/// "1 package", "12 packages".
fn count(n: usize) -> String {
    format!("{n} package{}", if n == 1 { "" } else { "s" })
}

/// The package a target names: "foo" for "extra/foo" and, for a package file (`pacman -U`), for
/// ".../foo-1.2-3-x86_64.pkg.tar.zst".
fn package_name(target: &str, file: bool) -> String {
    let base = target.rsplit('/').next().unwrap_or(target);
    match base.split_once(".pkg.tar") {
        // name-version-release-architecture: the name may have dashes of its own
        Some((stem, _)) if file => match stem.rsplitn(4, '-').collect::<Vec<_>>().as_slice() {
            [_, _, _, name] if !name.is_empty() => name.to_string(),
            _ => stem.to_string(),
        },
        _ => base.to_string(),
    }
}

/// Snapper's configuration for the system disk, which the page uses.
const CONFIG: &str = "/etc/snapper/configs/root";

/// Restore points have a place here: Snapper is installed and set up for the system disk. Without it the page (and General >
/// Storage's row to it) is not there at all. A made-up system answers from its fixture's `tools` and `files`.
pub fn set_up() -> bool {
    crate::tools_ui::installed("snapper")
        && match crate::fixture::get() {
            Some(f) => f.file(CONFIG).is_some(),
            None => std::path::Path::new(CONFIG).is_file(),
        }
}

/// The boot loader the system starts from: how to go back to a restore point depends on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Loader {
    Grub,
    SystemdBoot,
}

/// Only a system installed on systemd-boot has this file (docs/CONTRACTS.md, "systemd-boot installs"); any other is on GRUB.
const CMDLINE: &str = "/etc/kernel/cmdline";

/// The boot loader of the system whose root folder is `root`.
pub fn loader_in(root: &Path) -> Loader {
    if root.join(CMDLINE.trim_start_matches('/')).exists() {
        Loader::SystemdBoot
    } else {
        Loader::Grub
    }
}

/// The boot loader of a made-up system (`fixture`: its `files` has /etc/kernel/cmdline or not) or else of the one whose root
/// folder is `root`.
fn loader_of(fixture: Option<&crate::fixture::Fixture>, root: &Path) -> Loader {
    match fixture {
        Some(f) if f.file(CMDLINE).is_some() => Loader::SystemdBoot,
        Some(_) => Loader::Grub,
        None => loader_in(root),
    }
}

/// This computer's boot loader, read once (it does not change while Settings is open).
pub fn loader() -> Loader {
    static L: OnceLock<Loader> = OnceLock::new();
    *L.get_or_init(|| loader_of(crate::fixture::get(), Path::new("/")))
}

/// What the operating system's `recovery` integration says it has for going back (docs/INTEGRATIONS.md, `recovery`). Each part
/// is named on the page only when the file says it; Settings runs none of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recovery {
    /// Safe Mode's menu has Undo the last update (`undo_update`).
    pub undo_update: bool,
    /// The command of `rollback` as a terminal command names it (`shown`): a program that takes `list`, a restore point's
    /// number and `undo`.
    pub rollback: Option<String>,
    /// Which restore points the boot menu offers as older versions, in the OS's words (`boot_menu`).
    pub boot_menu: Option<String>,
}

/// A command as a person types it after run0: the program by its file name when it is in /usr/bin, on every user's PATH (run0
/// looks a name up on the PATH of whoever runs it), else by its whole path; then its own arguments.
fn shown(command: &[String]) -> Option<String> {
    let (program, args) = command.split_first()?;
    let name = program.strip_prefix("/usr/bin/").filter(|n| !n.is_empty() && !n.contains('/')).unwrap_or(program);
    Some(std::iter::once(name).chain(args.iter().map(String::as_str)).collect::<Vec<_>>().join(" "))
}

/// What a `recovery` integration file says (nothing without one). A command that is not an absolute path names nothing, as
/// for Safe Mode.
fn recovery_of(i: Option<&yggdrasil_conf::integrations::Integration>) -> Recovery {
    let Some(i) = i else { return Recovery::default() };
    Recovery {
        undo_update: i.command("undo_update").is_some(),
        rollback: i.command("rollback").as_deref().and_then(shown),
        boot_menu: i.get("boot_menu").map(str::to_string),
    }
}

/// The operating system's `recovery_of`, read once.
pub fn recovery() -> &'static Recovery {
    static R: OnceLock<Recovery> = OnceLock::new();
    R.get_or_init(|| recovery_of(yggdrasil_conf::integrations::first("recovery").as_ref()))
}

/// Where Snapper keeps a restore point's files, for when nothing puts a whole one back.
const SNAPPER_FILES: &str = "Snapper keeps its files in /.snapshots/NUMBER/snapshot (snapper list shows the numbers), to copy back \
                             what you need";

/// How to go back to a restore point, as the page says it: the row's title and its text, naming only what the system has
/// (`Recovery`). The boot menu's older versions are named only on systemd-boot: on GRUB a snapshot started from its snapshot
/// entries (grub-btrfs) does not reach a working desktop. Without a program that puts a whole restore point back the page says
/// where Snapper keeps the files. The program runs as root through run0 (systemd 256 and later; a system may have no sudo).
pub fn going_back(loader: Loader, r: &Recovery) -> (&'static str, String) {
    let menu = r.boot_menu.as_deref().filter(|_| loader == Loader::SystemdBoot);
    let mut said = Vec::new();
    if let Some(m) = menu {
        said.push(format!("Hold the space bar while the computer starts to try an older version from the boot menu, which offers {m}"));
    }
    if r.undo_update {
        said.push("Undo the last update in Safe Mode puts the system back to before the last update".to_string());
    }
    said.push(match &r.rollback {
        Some(p) => format!(
            "For any restore point, run0 {p} list shows the numbers, and run0 {p} with its number makes that one the system from \
             the next restart on; run0 {p} undo reverses it"
        ),
        None if r.undo_update => format!("For any other restore point, {SNAPPER_FILES}"),
        None => format!("Settings knows no way on this system to put a whole restore point back. For each one, {SNAPPER_FILES}"),
    });
    let title = match (menu.is_some(), r.undo_update, r.rollback.is_some()) {
        (true, ..) => "From the boot menu",
        (false, true, true) => "From Safe Mode or a terminal",
        (false, true, false) => "From Safe Mode",
        (false, false, true) => "From a terminal",
        (false, false, false) => "Copying files back",
    };
    (title, said.join(". "))
}

/// Reads the state of the restore points.
pub fn load() -> State {
    let out = std::process::Command::new("snapper").args(["--jsonout", "-c", "root", "list"]).output();
    match out {
        Err(e) => State::Unavailable(format!("Snapper did not start: {e}")),
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout).to_string();
            let err = String::from_utf8_lossy(&o.stderr).to_string();
            if o.status.success() {
                State::Ready(parse_list(&text))
            } else if err.contains("No permissions") || text.contains("No permissions") {
                State::NoPermission
            } else if err.contains("config") || err.contains("Unknown config") {
                State::Unavailable("There is no restore-point setup for this system (it needs a btrfs system disk)".into())
            } else {
                State::Unavailable(err.lines().next().unwrap_or("Snapper did not answer").to_string())
            }
        }
    }
}

/// Lets the signed-in user list, create and delete restore points (one administrator question).
pub fn allow_me() -> Result<(), String> {
    let user = crate::sys::run("id", &["-un"]).map(|s| s.trim().to_string()).unwrap_or_default();
    if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
        return Err("cannot tell who you are".into());
    }
    crate::sys::act("pkexec", &["snapper", "-c", "root", "set-config", &format!("ALLOW_USERS={user}"), "SYNC_ACL=yes"])
}

pub fn create(description: &str) -> Result<(), String> {
    crate::sys::act("snapper", &["-c", "root", "create", "--description", description, "--userdata", "important=yes"])
}

pub fn delete(number: u64) -> Result<(), String> {
    crate::sys::act("snapper", &["-c", "root", "delete", &number.to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"root":[
      {"subvolume":"/","number":0,"type":"single","date":"","description":"current","cleanup":"","userdata":null},
      {"subvolume":"/","number":1,"type":"single","date":"2026-10-14 05:51:56","description":"Fresh Labyrinth OS install","cleanup":"","userdata":{"important":"yes"}},
      {"subvolume":"/","number":22,"type":"single","date":"2026-10-16 01:00:19","description":"timeline","cleanup":"timeline","userdata":null},
      {"subvolume":"/","number":23,"type":"pre","date":"2026-10-16 02:00:00","description":"","cleanup":"number","userdata":null}
    ]}"#;

    #[test]
    fn the_list_is_read_newest_first_without_the_current_entry() {
        let l = parse_list(SAMPLE);
        assert_eq!(l.iter().map(|s| s.number).collect::<Vec<_>>(), vec![23, 22, 1]);
        assert!(l[2].important && !l[1].important);
        assert_eq!(l[2].date, "2026-10-14 05:51:56");
        assert!(parse_list("nonsense").is_empty());
    }

    #[test]
    fn titles_are_plain() {
        let l = parse_list(SAMPLE);
        assert_eq!(title(&l[0]), "Before a change");
        assert_eq!(title(&l[1]), "Automatic (hourly)");
        assert_eq!(title(&l[2]), "Fresh Labyrinth OS install");
    }

    /// As snap-pac 3 leaves them: the pre snapshot described by pacman's command line, the post one by the packages it
    /// touched, linked by "pre-number"; cleanup "number"; "important" only for the packages its configuration names.
    const SNAP_PAC: &str = r#"{"root":[
      {"subvolume":"/","number":30,"type":"pre","pre-number":null,"date":"2026-12-01 09:00:00","description":"pacman -Syu","cleanup":"number","userdata":null},
      {"subvolume":"/","number":31,"type":"post","pre-number":30,"date":"2026-12-01 09:02:10","description":"linux mesa vulkan-radeon","cleanup":"number","userdata":null},
      {"subvolume":"/","number":32,"type":"pre","pre-number":null,"date":"2026-12-02 10:00:00","description":"pacman -S --config /etc/pacman.conf -- extra/foo","cleanup":"number","userdata":{"important":"yes"}},
      {"subvolume":"/","number":33,"type":"post","pre-number":32,"date":"2026-12-02 10:00:30","description":"foo","cleanup":"number","userdata":{"important":"yes"}},
      {"subvolume":"/","number":34,"type":"pre","pre-number":null,"date":"2026-12-03 11:00:00","description":"pacman -Rns foo","cleanup":"number","userdata":null},
      {"subvolume":"/","number":35,"type":"post","pre-number":34,"date":"2026-12-03 11:00:05","description":"foo","cleanup":"number","userdata":null},
      {"subvolume":"/","number":36,"type":"post","pre-number":12,"date":"2026-12-04 08:00:40","description":"linux linux-headers","cleanup":"number","userdata":null},
      {"subvolume":"/","number":37,"type":"pre","pre-number":null,"date":"2026-12-04 09:00:00","description":"/usr/bin/pamac-daemon","cleanup":"number","userdata":null},
      {"subvolume":"/","number":38,"type":"single","pre-number":null,"date":"2026-12-04 10:00:00","description":"Restore point made in Settings","cleanup":"","userdata":{"important":"yes"}}
    ]}"#;

    #[test]
    fn snap_pac_pairs_read_in_plain_words() {
        let l = parse_list(SNAP_PAC);
        let by_number = |n: u64| l.iter().find(|s| s.number == n).unwrap();
        let titles: Vec<(u64, String)> = l.iter().map(|s| (s.number, title(s))).collect();
        assert_eq!(
            titles,
            [
                (38, "Restore point made in Settings".to_string()),
                (37, "/usr/bin/pamac-daemon".to_string()),
                (36, "linux linux-headers".to_string()),
                (35, "After removing foo".to_string()),
                (34, "Before removing foo".to_string()),
                (33, "After installing foo".to_string()),
                (32, "Before installing foo".to_string()),
                (31, "After an update".to_string()),
                (30, "Before an update".to_string()),
            ]
        );
        assert_eq!(by_number(31).pre_description, "pacman -Syu");
        assert_eq!(by_number(36).pre_description, "", "its pre snapshot was tidied away: its own description stays");
        assert!(by_number(32).important && by_number(33).important && !by_number(30).important);
        assert_eq!(by_number(30).cleanup, "number");
    }

    fn pre(description: &str) -> Snap {
        Snap {
            number: 40,
            kind: "pre".into(),
            date: String::new(),
            description: description.into(),
            cleanup: "number".into(),
            important: false,
            pre_description: String::new(),
        }
    }

    #[test]
    fn pacman_command_lines_read_in_plain_words() {
        for (line, want) in [
            ("pacman -Syu", "Before an update"),
            ("pacman -Su", "Before an update"),
            ("/usr/bin/pacman -Syyu --noconfirm", "Before an update"),
            ("pacman --sync --refresh --sysupgrade", "Before an update"),
            ("pacman -Syu --ignore linux --noconfirm --needed", "Before an update"),
            ("pacman -Syu foo", "Before an update and installing foo"),
            ("pacman -S foo", "Before installing foo"),
            ("pacman -S --needed extra/foo multilib/bar", "Before installing foo and bar"),
            ("pacman -S a b c", "Before installing a, b and c"),
            ("pacman -S a b c d e f g h i j k l", "Before installing 12 packages"),
            ("pacman -r /mnt -S --asdeps foo", "Before installing foo"),
            ("pacman -U /var/cache/pacman/pkg/foo-bar-1.2-3-x86_64.pkg.tar.zst", "Before installing foo-bar"),
            ("pacman -R foo", "Before removing foo"),
            ("pacman -Ru foo", "Before removing foo"),
            ("pacman -Rns foo bar", "Before removing foo and bar"),
            ("pacman --remove a b c d", "Before removing 4 packages"),
            // not a change pacman makes with named packages, or not pacman: the description stays
            ("pacman -Sy", "pacman -Sy"),
            ("pacman -Qdt", "pacman -Qdt"),
            ("pacmanager -S foo", "pacmanager -S foo"),
            ("Before the driver test", "Before the driver test"),
        ] {
            assert_eq!(title(&pre(line)), want, "{line}");
        }
    }

    #[test]
    fn the_boot_loader_is_systemd_boot_only_with_the_installers_command_line() {
        let root = std::env::temp_dir().join(format!("ygg-restore-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("etc/default")).unwrap();
        std::fs::write(root.join("etc/default/grub"), "GRUB_TIMEOUT=5\n").unwrap();
        assert_eq!(loader_in(&root), Loader::Grub);
        std::fs::create_dir_all(root.join("etc/kernel")).unwrap();
        assert_eq!(loader_in(&root), Loader::Grub, "the folder alone is not the file");
        std::fs::write(root.join("etc/kernel/cmdline"), "quiet root=UUID=0 rootflags=subvol=@ rw\n").unwrap();
        assert_eq!(loader_in(&root), Loader::SystemdBoot);
        assert_eq!(loader_in(&root.join("missing")), Loader::Grub);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A made-up system answers from its fixture's `files` alone, whatever the real root holds; without a fixture the root does.
    #[test]
    fn a_made_up_system_names_its_boot_loader_by_its_files() {
        let root = std::env::temp_dir().join(format!("ygg-restore-fixture-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("etc/kernel")).unwrap();
        std::fs::write(root.join("etc/kernel/cmdline"), "quiet rw\n").unwrap();
        let fixture = |json: &str| serde_json::from_str::<crate::fixture::Fixture>(json).unwrap();
        let grub = fixture(r#"{"files":{"/etc/snapper/configs/root":"SUBVOLUME=\"/\""}}"#);
        let systemd_boot = fixture(r#"{"files":{"/etc/kernel/cmdline":"quiet rw"}}"#);
        assert_eq!(loader_of(None, &root), Loader::SystemdBoot);
        assert_eq!(loader_of(Some(&grub), &root), Loader::Grub, "the real file does not count for a made-up system");
        assert_eq!(loader_of(Some(&systemd_boot), &root.join("missing")), Loader::SystemdBoot);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn integration(text: &str) -> Option<yggdrasil_conf::integrations::Integration> {
        yggdrasil_conf::integrations::Integration::parse(Path::new("/x/os-recovery.conf"), text)
    }

    /// A `recovery` file with only Safe Mode's entry, as Labyrinth OS 1.1 ships it.
    const UNDO_ONLY: &str = "kind = recovery\nundo_update = /usr/bin/labyrinth-rollback last-update     # before the last update\n";

    /// What the boot menu offers, in an OS's words (`boot_menu`).
    const MENU: &str = "the two newest restore points from before an update (the fresh install until there are two)";

    fn full() -> Recovery {
        Recovery { undo_update: true, rollback: Some("labyrinth-rollback".into()), boot_menu: Some(MENU.into()) }
    }

    /// Each part comes from its own key of the operating system's `recovery` integration: `undo_update` gives Safe Mode's entry
    /// and no program (how the update is undone is the OS's business), `rollback` the program that takes a restore point's
    /// number, named as run0 finds it. A command that is not an absolute path, or no file, names nothing.
    #[test]
    fn the_recovery_integration_says_what_the_system_has() {
        let of = |text: &str| recovery_of(integration(text).as_ref());
        assert_eq!(of(UNDO_ONLY), Recovery { undo_update: true, rollback: None, boot_menu: None });
        assert_eq!(of("kind = recovery\nrollback = /usr/bin/labyrinth-rollback\n").rollback.as_deref(), Some("labyrinth-rollback"));
        // run0 looks a bare name up on the PATH of whoever runs it, which has /usr/bin and not an OS's own folder
        assert_eq!(of("kind = recovery\nrollback = /opt/os/bin/os-restore\n").rollback.as_deref(), Some("/opt/os/bin/os-restore"));
        assert_eq!(of("kind = recovery\nrollback = /usr/bin/os/restore\n").rollback.as_deref(), Some("/usr/bin/os/restore"));
        assert_eq!(of("kind = recovery\nrollback = /usr/bin/os-tool restore\n").rollback.as_deref(), Some("os-tool restore"));
        assert_eq!(of("kind = recovery\nrollback = labyrinth-rollback\n").rollback, None);
        assert!(!of("kind = recovery\nundo_update = labyrinth-rollback last-update\n").undo_update);
        assert_eq!(of(&format!("kind = recovery\nboot_menu = {MENU}\n")).boot_menu.as_deref(), Some(MENU));
        assert_eq!(of("kind = recovery\n"), Recovery::default());
        assert_eq!(recovery_of(None), Recovery::default());
    }

    /// docs/INTEGRATIONS.md's example of the file has every key Settings reads, and reads as `full`.
    #[test]
    fn the_documented_example_has_every_key() {
        let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/INTEGRATIONS.md")).unwrap();
        let section = doc.split("### `recovery`").nth(1).unwrap();
        let example = section.split("```").nth(1).unwrap();
        assert_eq!(recovery_of(integration(example).as_ref()), full(), "{example}");
    }

    /// systemd-boot, with an OS that says what its boot menu offers: the older versions to try are named in the OS's words
    /// (Labyrinth OS's fresh install fills in, and a restore point made here is never among them), and going back for good is
    /// Safe Mode's entry or the program, each by what it does, never by an entry of the menu (a fresh install has no restore
    /// point from before an update for Undo the last update).
    #[test]
    fn systemd_boot_names_the_older_versions_the_os_says_its_boot_menu_offers() {
        let (title, how) = going_back(Loader::SystemdBoot, &full());
        assert_eq!(title, "From the boot menu");
        assert_eq!(
            how,
            "Hold the space bar while the computer starts to try an older version from the boot menu, which offers the two newest \
             restore points from before an update (the fresh install until there are two). Undo the last update in Safe Mode puts \
             the system back to before the last update. For any restore point, run0 labyrinth-rollback list shows the numbers, and \
             run0 labyrinth-rollback with its number makes that one the system from the next restart on; run0 labyrinth-rollback \
             undo reverses it"
        );
    }

    /// The boot menu has older versions only where the OS says so (`boot_menu`), and only on systemd-boot: /etc/kernel/cmdline
    /// alone (any systemd-boot install with unified kernel images) says nothing about its entries, and GRUB's snapshot entries
    /// (grub-btrfs) do not reach a working desktop.
    #[test]
    fn the_boot_menu_is_named_only_when_the_os_says_it_has_older_versions() {
        let no_menu = Recovery { boot_menu: None, ..full() };
        let (title, how) = going_back(Loader::SystemdBoot, &no_menu);
        assert_eq!((title, how.clone()), going_back(Loader::Grub, &no_menu));
        assert_eq!(title, "From Safe Mode or a terminal");
        let (title, how_without) = going_back(Loader::SystemdBoot, &Recovery::default());
        assert_eq!(title, "Copying files back");
        let (_, on_grub) = going_back(Loader::Grub, &full());
        for text in [how, how_without, on_grub] {
            for gone in ["boot menu", "space bar", "older version"] {
                assert!(!text.contains(gone), "{gone}: {text}");
            }
        }
    }

    /// GRUB installs: grub-btrfs' menu is not offered, nor Snapper's own rollback (it does not fit Labyrinth OS's layout);
    /// Safe Mode and the recovery program, going back from the next restart on, and the way to undo that, are. The program runs
    /// through run0, never sudo: Labyrinth OS 1.1 installs have no sudo.
    #[test]
    fn grub_names_what_goes_back_from_the_running_system() {
        let (title, how) = going_back(Loader::Grub, &full());
        assert_eq!(title, "From Safe Mode or a terminal");
        for gone in ["Arch Linux snapshots", "snapper rollback", "boot menu", "sudo"] {
            assert!(!how.contains(gone), "{gone}: {how}");
        }
        for named in [
            "Undo the last update in Safe Mode",
            "run0 labyrinth-rollback list",
            "run0 labyrinth-rollback with its number",
            "next restart",
            "run0 labyrinth-rollback undo",
        ] {
            assert!(how.contains(named), "{named}: {how}");
        }
    }

    /// Only what the system has is named, on either boot loader. With Safe Mode's entry alone no terminal command is named (the
    /// program of `undo_update` may take nothing but its own arguments), and the other restore points get where Snapper keeps
    /// their files. Without the file Settings claims only what it knows: a system without it may still have a way (Labyrinth OS
    /// 1.0 has labyrinth-rollback and no such file). A program outside /usr/bin is named by its whole path.
    #[test]
    fn only_what_the_system_has_is_named() {
        let undo_only = recovery_of(integration(UNDO_ONLY).as_ref());
        let restore_only = Recovery { rollback: Some("/opt/os/bin/os-restore".into()), ..Recovery::default() };
        for loader in [Loader::Grub, Loader::SystemdBoot] {
            let (title, how) = going_back(loader, &undo_only);
            assert_eq!(title, "From Safe Mode", "{loader:?}");
            assert!(how.starts_with("Undo the last update in Safe Mode puts the system back to before the last update. "), "{how}");
            assert!(how.contains("other restore point") && how.contains("/.snapshots/NUMBER/snapshot"), "{how}");
            for gone in ["run0", "labyrinth", "sudo"] {
                assert!(!how.contains(gone), "{loader:?}, {gone}: {how}");
            }

            let (title, how) = going_back(loader, &Recovery::default());
            assert_eq!(title, "Copying files back", "{loader:?}");
            assert!(how.starts_with("Settings knows no way on this system to put a whole restore point back. "), "{how}");
            assert!(how.contains("/.snapshots/NUMBER/snapshot") && how.contains("snapper list"), "{how}");
            for gone in ["is set up", "Safe Mode", "rollback", "sudo", "run0"] {
                assert!(!how.contains(gone), "{loader:?}, {gone}: {how}");
            }

            let (title, how) = going_back(loader, &restore_only);
            assert_eq!(title, "From a terminal", "{loader:?}");
            assert!(how.contains("run0 /opt/os/bin/os-restore list") && !how.contains("Safe Mode"), "{how}");
        }
    }

    /// Both loaders send people to Safe Mode's menu entry by its name.
    #[test]
    fn safe_modes_entry_is_named_as_its_menu_shows_it() {
        let menu = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../session/src/safe.rs")).unwrap();
        // (what it does stands in brackets after the name)
        assert!(menu.contains("\"  1  Undo the last update ("));
        for loader in [Loader::Grub, Loader::SystemdBoot] {
            assert!(going_back(loader, &full()).1.contains("Undo the last update in Safe Mode"), "{loader:?}");
        }
    }

    #[test]
    fn a_cut_line_counts_what_it_cannot_name() {
        // snap-pac keeps the first 72 characters: "protonup" is what is left of the last name
        let cut = |l: &str| l.chars().take(SNAP_PAC_DESC_LIMIT).collect::<String>();
        let install = cut("pacman -S steam lutris wine-staging gamemode mangohud gamescope protonup-qt heroic-games-launcher");
        assert!(install.ends_with(" protonup"));
        assert_eq!(title(&pre(&install)), "Before installing more than 6 packages");
        let file = cut("pacman -U --config /etc/pacman.conf -- /home/user/.cache/yay/some-tool/some-tool-2.4.1-1-x86_64.pkg.tar.zst");
        assert_eq!(title(&pre(&file)), "Before installing packages");
        let update = cut("pacman -Syu --noconfirm --needed --ignore linux,linux-headers,nvidia-dkms --overwrite /usr/lib");
        assert_eq!(title(&pre(&update)), "Before an update");
    }
}
