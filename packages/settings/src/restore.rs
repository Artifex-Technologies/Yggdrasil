//! Restore points: Snapper's snapshots of the system (btrfs). Read, create and delete them without the command line.
//! Going back to one is not done from here (it changes what the computer boots into): the page says how, and the boot menu lists them (grub-btrfs).

use serde_json::Value;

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
