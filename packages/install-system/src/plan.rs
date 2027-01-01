//! The plan, checked before anything is done (check_plan): an error message, or None when it can be installed. The patterns
//! are matched by hand, whole (the script's fullmatch), on ASCII as its character classes were.

use std::collections::HashSet;

use crate::catalog;
use crate::conf::{Loader, Os};
use crate::py;
use crate::pyjson::{Py, NONE};

pub const MIB: i128 = 1024 * 1024;
/// The EFI partition's role in a plan: where it is mounted with GRUB; with systemd-boot at /boot or /efi (install.rs, `Layout`).
pub const ESP_ROLE: &str = "/boot/efi";
/// The boot partition's role (XBOOTLDR, systemd-boot only): /boot, the start-up files, beside an EFI partition at /efi.
pub const BOOT_ROLE: &str = "/boot";
/// manual partitioning: what each mount point may be formatted as
pub const MOUNTS: [(&str, &[&str]); 8] = [
    ("/", &["btrfs", "ext4", "xfs"]),
    ("/home", &["btrfs", "ext4", "xfs"]),
    ("/var", &["btrfs", "ext4", "xfs"]),
    ("/srv", &["btrfs", "ext4", "xfs"]),
    ("/opt", &["btrfs", "ext4", "xfs"]),
    (ESP_ROLE, &["vfat"]),
    (BOOT_ROLE, &["vfat"]),
    ("swap", &["swap"]),
];
/// The live medium's own account (every OS built on Yggdrasil names it so).
pub const LIVE_USER: &str = "live";
/// accounts the live medium or the login screen use, whatever the OS
pub const RESERVED: [&str; 3] = ["root", LIVE_USER, "greeter"];

pub fn formats_of(mount: &str) -> Option<&'static [&'static str]> {
    MOUNTS.iter().find(|(m, _)| *m == mount).map(|(_, f)| *f)
}

fn all(s: &str, ok: impl Fn(u8) -> bool) -> bool {
    s.bytes().all(ok)
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// [a-z_][a-z0-9_-]{0,31}
pub fn login_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && all(&s[1..], |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// [A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?
pub fn hostname_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && all(s, |c| c.is_ascii_alphanumeric() || c == b'-')
}

/// [A-Za-z_]+(\.[A-Za-z0-9-]+)?(@[a-z]+)?
pub fn locale_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let run = |mut i: usize, ok: &dyn Fn(u8) -> bool| {
        while i < b.len() && ok(b[i]) {
            i += 1;
        }
        i
    };
    let mut i = run(0, &|c| c.is_ascii_alphabetic() || c == b'_');
    if i == 0 {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        let j = run(i + 1, &|c| c.is_ascii_alphanumeric() || c == b'-');
        if j == i + 1 {
            return false;
        }
        i = j;
    }
    if i < b.len() && b[i] == b'@' {
        let j = run(i + 1, &|c| c.is_ascii_lowercase());
        if j == i + 1 {
            return false;
        }
        i = j;
    }
    i == b.len()
}

/// [A-Za-z0-9_-]+
pub fn keymap_ok(s: &str) -> bool {
    !s.is_empty() && all(s, word)
}

/// /dev/[A-Za-z0-9/_-]+
pub fn device_ok(s: &str) -> bool {
    s.strip_prefix("/dev/").is_some_and(|rest| !rest.is_empty() && all(rest, |c| word(c) || c == b'/'))
}

/// [A-Za-z0-9_-]{1,16}
pub fn part_id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && all(s, word)
}

/// fits(pattern, v): v is text and all of it fits.
fn fits(v: &Py, ok: fn(&str) -> bool) -> bool {
    v.as_str().is_some_and(ok)
}

/// v.get(key, default) of an object that has been made sure of.
fn get<'a>(p: &'a Py, key: &str, default: &'a Py) -> &'a Py {
    p.get(key).unwrap_or(default)
}

/// What is wrong with the account or the computer's name: the first thing found. One check for both sides: the installer
/// window's Account page (before Next) and the plan here (before anything is done), so a name the page lets through is never
/// refused after the disk work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountProblem {
    /// not [a-z_][a-z0-9_-]{0,31}
    Login,
    /// root, live, greeter, one of the OS's `reserved_logins`, or an account the system already has
    Taken,
    NoPassword,
    PasswordLineBreak,
    /// a ':' or a line break in the full name
    FullName,
    Hostname,
}

impl AccountProblem {
    /// What the install program says (after `ERROR`); the window shows it too.
    pub fn message(self) -> &'static str {
        match self {
            AccountProblem::Login => {
                "the account name must start with a lowercase letter and can only use lowercase letters, numbers, \
                                      - and _"
            }
            AccountProblem::Taken => "that account name is taken by the system",
            AccountProblem::NoPassword => "the account needs a password",
            // chpasswd reads "login:password" lines: after a line break the rest would be another account's line (root's, say)
            AccountProblem::PasswordLineBreak => "the account's password can't contain a line break",
            AccountProblem::FullName => "the full name can't contain : or a line break",
            AccountProblem::Hostname => "the computer name can only use letters, numbers, and - (not at the start or end)",
        }
    }
}

/// The account and the computer's name as text (None: a plan's value of another kind).
#[derive(Clone, Copy, Debug, Default)]
pub struct Account<'a> {
    pub login: Option<&'a str>,
    pub password: Option<&'a str>,
    pub name: Option<&'a str>,
    pub hostname: Option<&'a str>,
}

/// The account checked: the name's pattern, then whether it belongs to the system (root, live and greeter, the OS's own
/// `reserved_logins`, and every account the live medium has, which are the new system's too: `exists` asks the account
/// database, as pwd.getpwnam did), the password, the full name and the computer's name.
pub fn account_problem(a: &Account, reserved: &HashSet<String>, exists: &mut dyn FnMut(&str) -> bool) -> Option<AccountProblem> {
    let Some(login) = a.login.filter(|l| login_ok(l)) else {
        return Some(AccountProblem::Login);
    };
    if RESERVED.contains(&login) || reserved.contains(login) || exists(login) {
        return Some(AccountProblem::Taken);
    }
    let Some(password) = a.password.filter(|pw| !pw.is_empty()) else {
        return Some(AccountProblem::NoPassword);
    };
    if password.contains(['\r', '\n', '\0']) {
        return Some(AccountProblem::PasswordLineBreak);
    }
    if a.name.is_none_or(|n| n.contains([':', '\n', '\0'])) {
        return Some(AccountProblem::FullName);
    }
    if !a.hostname.is_some_and(hostname_ok) {
        return Some(AccountProblem::Hostname);
    }
    None
}

/// What check_plan needs from the computer: the zoneinfo folder and the account database.
pub struct Ask<'a> {
    pub zoneinfo: &'a str,
    pub account_exists: &'a mut dyn FnMut(&str) -> bool,
}

/// The account and the computer's name, from the plan (account_problem).
fn check_account(p: &Py, os: &Os, ask: &mut Ask) -> Option<String> {
    let empty = Py::Str(String::new());
    let empty_user = Py::Dict(Default::default());
    let u = if p.at("user").as_dict().is_some() { p.at("user") } else { &empty_user };
    let account = Account {
        login: get(u, "login", &empty).as_str(),
        password: get(u, "password", &empty).as_str(),
        name: get(u, "name", &empty).as_str(),
        hostname: get(p, "hostname", &empty).as_str(),
    };
    account_problem(&account, &os.reserved_extra, ask.account_exists).map(|problem| problem.message().to_string())
}

/// The plan, checked: an error message, or None when it can be installed. A value of the wrong kind (a number where text
/// belongs, say) gets the message of that value.
pub fn check_plan(p: &Py, os: &Os, ask: &mut Ask) -> Option<String> {
    let empty = Py::Str(String::new());
    if p.as_dict().is_none() {
        return Some("the plan is not a JSON object".into());
    }
    let mode = p.at("mode").as_str();
    if mode != Some("erase") && mode != Some("manual") {
        return Some("unknown way to install (erase or manual)".into());
    }
    if !fits(get(p, "disk", &empty), device_ok) {
        return Some("no disk chosen".into());
    }
    if on_disks(p).any(|d| !matches!(d.at("seen"), Py::None | Py::Str(_))) {
        return Some("the disk as it was seen is not described properly".into());
    }
    if mode == Some("manual") {
        if let Some(problem) = check_manual(p, os.boot_loader) {
            return Some(problem);
        }
        let uses = p.at("use").as_list().unwrap_or(&[]).iter();
        if let Some(mount) = uses.filter_map(|u| u.at("mount").as_str()).find(|m| os.on_root.iter().any(|r| r == m)) {
            return Some(format!(
                "{mount} can't have its own partition, because {}'s snapshots and package database need it to be part of /",
                os.name
            ));
        }
    } else if *p.at("more_disks") != Py::None {
        return Some("only one disk can be erased completely. To use more than one, choose partitions yourself".into());
    }
    // a two-part plan's first part (`"stage": "disk"`) comes before the account's page: its account and name come later
    if p.at("stage").as_str() != Some("disk") {
        if let Some(problem) = check_account(p, os, ask) {
            return Some(problem);
        }
    }
    if p.at("encrypt").truthy() {
        match get(p, "encrypt_password", &empty).as_str() {
            Some(secret) if secret.chars().count() >= 8 => {
                // typed at start-up (in GRUB, or at the start-up image's prompt on systemd-boot), where Enter ends it: one with a
                // line break could never be typed
                if secret.contains(['\r', '\n', '\0']) {
                    return Some("the encryption password can't contain a line break".into());
                }
            }
            _ => return Some("the encryption password needs at least 8 characters".into()),
        }
    }
    let tz_ok = get(p, "timezone", &empty).as_str().is_some_and(|tz| {
        // (os.path.join drops the folder before an absolute name)
        !tz.is_empty() && !tz.starts_with('/') && !tz.contains("..") && py::isfile(&py::join(ask.zoneinfo, tz))
    });
    if !tz_ok {
        return Some("unknown time zone".into());
    }
    if !fits(get(p, "locale", &empty), locale_ok) {
        return Some("unknown language setting".into());
    }
    if !fits(get(p, "keymap", &empty), keymap_ok) {
        return Some("unknown keyboard layout".into());
    }
    if p.at("keymap_variant").truthy() && !fits(p.at("keymap_variant"), keymap_ok) {
        return Some("unknown keyboard variant".into());
    }
    // the system font: one of the choices by id (fontconfig's file is written from the list, never from the plan's text)
    for (key, list) in [("font", yggdrasil_conf::fonts::SANS), ("font_mono", yggdrasil_conf::fonts::MONO)] {
        if let Some(v) = p.get(key) {
            if !v.as_str().is_some_and(|id| list.iter().any(|c| c.id == id)) {
                return Some("unknown font chosen".into());
            }
        }
    }
    // an unattended install's word on the updates since the medium was made (updates.rs); the window asks at the Install click
    if !matches!(p.at("updates"), Py::None | Py::Bool(_)) {
        return Some("the updates are neither chosen nor left out (true or false)".into());
    }
    // the desktop's layout (the Appearance page): macos or windows
    if let Some(v) = p.get("layout") {
        if !v.as_str().is_some_and(|l| yggdrasil_conf::DesktopLayout::parse(l).is_some()) {
            return Some("unknown desktop layout chosen".into());
        }
    }
    if let Some(chosen) = p.get("browsers") {
        let known: Vec<String> = catalog::entries(os.browsers_file.as_deref(), "browsers").into_iter().map(|b| catalog::id(&b)).collect();
        let fine = chosen.as_list().is_some_and(|l| l.iter().all(|b| b.as_str().is_some_and(|b| known.iter().any(|k| k == b))));
        if !fine {
            return Some("unknown browser chosen".into());
        }
        let default = p.at("default_browser");
        if default.truthy() && !chosen.as_list().unwrap_or(&[]).iter().any(|c| c == default) {
            return Some("the default browser must be one of those chosen".into());
        }
    }
    if let Some(chosen) = p.get("extras") {
        let known: Vec<String> = catalog::entries(os.extras_file.as_deref(), "extras").into_iter().map(|e| catalog::id(&e)).collect();
        if !chosen.as_list().is_some_and(|l| l.iter().all(|e| e.as_str().is_some_and(|e| known.iter().any(|k| k == e)))) {
            return Some("unknown optional part chosen".into());
        }
    }
    None
}

/// A list in the plan read as the script reads it: `p.get(key) or []`, Err(()) when it is something else that is true.
fn list_or_empty<'a>(p: &'a Py, key: &str) -> Result<&'a [Py], ()> {
    let v = p.at(key);
    if !v.truthy() {
        return Ok(&[]);
    }
    v.as_list().ok_or(())
}

/// The shape of what a manual plan changes on one disk (`p`), an error or None; the ids of its new partitions go to `ids`, those of kind
/// xbootldr to `boot_ids` too.
fn check_changes<'a>(p: &'a Py, loader: Loader, ids: &mut Vec<&'a str>, boot_ids: &mut Vec<&'a str>) -> Option<String> {
    // only true or false: "false" (text) was true, and a new table erases every partition on the disk
    if !matches!(p.at("new_table"), Py::None | Py::Bool(_)) {
        return Some("a new partition table is chosen with true or false".into());
    }
    let Ok(creates) = list_or_empty(p, "create") else {
        return Some("a new partition is not described properly".into());
    };
    for c in creates {
        let c = if c.as_dict().is_some() { c } else { &NONE };
        let id = c.at("id").as_str().filter(|i| part_id_ok(i));
        let Some(id) = id.filter(|i| !ids.contains(i)) else {
            return Some("a new partition has no proper id".into());
        };
        ids.push(id);
        let kind = c.at("kind").as_str();
        let kind_ok = matches!(kind, Some("linux" | "efi" | "swap")) || kind == Some("xbootldr") && loader == Loader::SystemdBoot;
        if !kind_ok || c.at("start").whole().is_none() || c.at("size").whole().is_none_or(|s| s < MIB) {
            return Some("a new partition is not described properly".into());
        }
        if kind == Some("xbootldr") {
            boot_ids.push(id);
        }
    }
    match list_or_empty(p, "delete") {
        Ok(deletes) if deletes.iter().all(|n| n.whole().is_some_and(|n| n > 0)) => {}
        _ => return Some("a partition to delete is not a number".into()),
    }
    // Windows' NTFS partition shrunk first (YGG-309): which one, and its new size in bytes
    match p.at("shrink") {
        Py::None => {}
        sh if sh.as_dict().is_some() => {
            let part_ok = sh.at("part").as_str().is_some_and(device_ok);
            if !part_ok || sh.at("size").whole().is_none_or(|s| s < MIB) {
                return Some("the partition to shrink is not described properly".into());
            }
            if p.at("new_table").truthy() {
                return Some("a partition can't be shrunk on a new partition table".into());
            }
        }
        _ => return Some("the partition to shrink is not described properly".into()),
    }
    None
}

/// The disks of a manual plan, each with what changes on it (`disk`, `seen`, `new_table`, `delete`, `create`, `shrink`): the plan itself, whose
/// disk is the one of /, then the further ones (`more_disks`, YGG-310).
pub fn on_disks(p: &Py) -> impl Iterator<Item = &Py> {
    std::iter::once(p).chain(p.at("more_disks").as_list().unwrap_or(&[]))
}

/// Their paths.
pub fn disk_paths(p: &Py) -> Vec<&str> {
    on_disks(p).map(|d| d.at("disk").as_str().unwrap_or("")).collect()
}

/// What an encrypted partition can be kept as, when its password is typed.
pub const KEPT_ENCRYPTED: [&str; 4] = ["/home", "/var", "/srv", "/opt"];

/// The password typed for a partition of the plan that is encrypted and kept as it is.
pub fn kept_password(u: &Py) -> Option<&str> {
    u.at("password").as_str()
}

/// The shape of a manual plan for an OS on `loader` (the disks themselves are checked in preflight): an error, or None. Something that
/// is not an object where an object belongs reads as an empty one. A boot partition (/boot, XBOOTLDR) only with systemd-boot,
/// always made new (an earlier system's start-up files never stay there), and needed beside an EFI partition kept as it is; a
/// new one is of kind xbootldr, the type systemd-boot finds it by, and that kind is for nothing else.
pub fn check_manual(p: &Py, loader: Loader) -> Option<String> {
    let more = match p.at("more_disks") {
        Py::None => &[][..],
        Py::List(more) => more,
        _ => return Some("the other disks are not described properly".into()),
    };
    if more.iter().any(|d| !fits(d.at("disk"), device_ok)) {
        return Some("the other disks are not described properly".into());
    }
    let mut paths = disk_paths(p);
    paths.sort();
    paths.dedup();
    if paths.len() != 1 + more.len() {
        return Some("a disk is chosen twice".into());
    }
    let mut ids: Vec<&str> = vec![];
    // the new partitions of kind xbootldr (systemd-boot only; with GRUB the kind is refused, as before)
    let mut boot_ids: Vec<&str> = vec![];
    for d in on_disks(p) {
        if let Some(problem) = check_changes(d, loader, &mut ids, &mut boot_ids) {
            return Some(problem);
        }
    }
    let boot_kind = "a new partition for /boot has to be of kind xbootldr, and one of that kind is only for /boot";
    let uses: Vec<&Py> = match p.at("use") {
        v if !v.truthy() => vec![],
        Py::List(l) => l.iter().map(|u| if u.as_dict().is_some() { u } else { &NONE }).collect(),
        _ => vec![],
    };
    let empty = Py::Str(String::new());
    for u in &uses {
        let (m, fmt) = (u.at("mount"), u.at("format"));
        let part = get(u, "part", &empty).py_str();
        let Some(formats) = m.as_str().and_then(formats_of) else {
            return Some(format!("{} can't be used as a mount point", m.py_str()));
        };
        if m.as_str() == Some(BOOT_ROLE) && loader == Loader::Grub {
            return Some("/boot can't have its own partition, because this system starts from /boot inside /".into());
        }
        if *fmt != Py::None && !fmt.as_str().is_some_and(|f| formats.contains(&f)) {
            return Some(format!("{} can't be formatted as {}", m.py_str(), fmt.py_str()));
        }
        if *u.at("password") != Py::None {
            if *fmt != Py::None || part.starts_with("new:") {
                return Some(format!("a password was entered for {part}, which isn't being kept as it is"));
            }
            if !m.as_str().is_some_and(|m| KEPT_ENCRYPTED.contains(&m)) {
                return Some(format!("an encrypted partition can't be kept as {}", m.py_str()));
            }
            if !kept_password(u).is_some_and(|typed| !typed.is_empty() && !typed.contains(['\r', '\n', '\0'])) {
                return Some(format!("the password of the encrypted partition {part} is missing, or it has a line break"));
            }
        }
        if let Some(id) = part.strip_prefix("new:") {
            if !ids.contains(&id) {
                return Some(format!("{part} isn't one of the new partitions"));
            }
            if *fmt == Py::None {
                return Some("a new partition must be formatted".into());
            }
            if boot_ids.contains(&id) != (m.as_str() == Some(BOOT_ROLE)) {
                return Some(boot_kind.into());
            }
        } else if !device_ok(&part) {
            return Some("a partition is not named properly".into());
        }
    }
    let mounts: Vec<&str> = uses.iter().map(|u| u.at("mount").as_str().unwrap_or("")).collect();
    if mounts.iter().filter(|m| **m == "/").count() != 1 {
        return Some("choose exactly one partition for / (the system)".into());
    }
    if mounts.iter().filter(|m| **m == ESP_ROLE).count() != 1 {
        return Some("choose an EFI system partition for /boot/efi".into());
    }
    let mut not_swap: Vec<&str> = mounts.iter().copied().filter(|m| *m != "swap").collect();
    let n = not_swap.len();
    not_swap.sort();
    not_swap.dedup();
    if not_swap.len() != n {
        return Some("a mount point is chosen twice".into());
    }
    if uses.iter().find(|u| u.at("mount").as_str() == Some("/")).is_some_and(|u| *u.at("format") == Py::None) {
        return Some("the partition for / must be formatted (the system is copied to an empty one)".into());
    }
    let boot = uses.iter().find(|u| u.at("mount").as_str() == Some(BOOT_ROLE));
    // one made and not used would be a second partition of XBOOTLDR's type, which systemd-boot could take for the boot partition
    let boot_new = boot.and_then(|u| u.at("part").as_str()?.strip_prefix("new:"));
    if boot_ids.iter().any(|id| boot_new != Some(*id)) {
        return Some(boot_kind.into());
    }
    if boot.is_some_and(|u| *u.at("format") == Py::None) {
        return Some("the boot partition (/boot) must be formatted (it only contains the startup files, which are created new)".into());
    }
    let esp_kept = uses.iter().any(|u| u.at("mount").as_str() == Some(ESP_ROLE) && *u.at("format") == Py::None);
    if loader == Loader::SystemdBoot && esp_kept && boot.is_none() {
        return Some("if you keep the EFI partition as it is, you also need a boot partition (/boot) for the startup files".into());
    }
    let mut parts: Vec<&str> = uses.iter().map(|u| u.at("part").as_str().unwrap_or("")).collect();
    parts.sort();
    parts.dedup();
    if parts.len() != uses.len() {
        return Some("a partition is used twice".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_patterns() {
        for (s, want) in [
            ("a", true),
            ("_x-1", true),
            ("A", false),
            ("1a", false),
            (&"a".repeat(32) as &str, true),
            (&"a".repeat(33), false),
            ("ada\n", false),
            ("", false),
        ] {
            assert_eq!(login_ok(s), want, "{s:?}");
        }
        for (s, want) in [
            ("x", true),
            ("my-pc", true),
            ("-x", false),
            ("x-", false),
            (&"a".repeat(63) as &str, true),
            (&"a".repeat(64), false),
            ("x\n", false),
            ("x.y", false),
        ] {
            assert_eq!(hostname_ok(s), want, "{s:?}");
        }
        for (s, want) in [
            ("en_US.UTF-8", true),
            ("de_DE@euro", true),
            ("C", true),
            ("en_US.UTF-8@euro", true),
            ("en_US.", false),
            ("en_US@", false),
            ("en_US@Euro", false),
            (".x", false),
            ("en_US.UTF-8\n", false),
            ("é", false),
        ] {
            assert_eq!(locale_ok(s), want, "{s:?}");
        }
        for (s, want) in
            [("/dev/vda", true), ("/dev/", false), ("/dev//x", true), ("/dev/a.b", false), ("dev/a", false), ("/dev/a\n", false)]
        {
            assert_eq!(device_ok(s), want, "{s:?}");
        }
        assert!(part_id_ok("a-_9") && !part_id_ok("") && !part_id_ok(&"a".repeat(17)) && !part_id_ok("a b"));
        assert!(keymap_ok("us") && !keymap_ok("dvorak; rm") && !keymap_ok(""));
    }

    /// A manual plan's uses (part, mount, format as JSON) and new partitions (id, kind), checked for `loader`.
    fn manual(uses: &[(&str, &str, &str)], creates: &[(&str, &str)], loader: Loader) -> Option<String> {
        let creates: Vec<String> = creates
            .iter()
            .map(|(id, kind)| format!(r#"{{"id": "{id}", "start": 1048576, "size": 1073741824, "kind": "{kind}"}}"#))
            .collect();
        let uses: Vec<String> =
            uses.iter().map(|(part, mount, format)| format!(r#"{{"part": "{part}", "mount": "{mount}", "format": {format}}}"#)).collect();
        let text = format!(r#"{{"new_table": false, "create": [{}], "use": [{}]}}"#, creates.join(", "), uses.join(", "));
        check_manual(&crate::pyjson::loads(&text, 20).unwrap(), loader)
    }

    /// The boot partition (YGG-443): a role only with systemd-boot, once, as FAT, always formatted, needed beside an EFI
    /// partition kept as it is, and a new one of kind xbootldr (that kind for nothing else); with GRUB /boot is a folder in /
    /// and the EFI partition may be kept alone, as before.
    #[test]
    fn a_boot_partition_only_with_systemd_boot_and_always_made_new() {
        let (sd, grub) = (Loader::SystemdBoot, Loader::Grub);
        let root = ("new:r", "/", r#""btrfs""#);
        let kept_esp = ("/dev/vda1", "/boot/efi", "null");
        let boot = ("new:b", "/boot", r#""vfat""#);
        let new = [("r", "linux"), ("b", "xbootldr")];
        assert_eq!(manual(&[kept_esp, root, boot], &new, sd), None);
        assert_eq!(manual(&[("/dev/vda1", "/boot/efi", r#""vfat""#), root], &new[..1], sd), None, "the EFI partition holds /boot");
        assert_eq!(
            manual(&[kept_esp, root], &new[..1], sd).as_deref(),
            Some("if you keep the EFI partition as it is, you also need a boot partition (/boot) for the startup files")
        );
        assert_eq!(manual(&[kept_esp, root], &new[..1], grub), None, "GRUB beside a kept EFI partition, as before");
        assert_eq!(
            manual(&[kept_esp, root, ("/dev/vda4", "/boot", r#""vfat""#)], &new[..1], grub).as_deref(),
            Some("/boot can't have its own partition, because this system starts from /boot inside /")
        );
        assert_eq!(
            manual(&[kept_esp, root, boot, ("/dev/vda4", "/boot", r#""vfat""#)], &new, sd).as_deref(),
            Some("a mount point is chosen twice")
        );
        assert_eq!(
            manual(&[kept_esp, root, ("new:b", "/boot", r#""ext4""#)], &new, sd).as_deref(),
            Some("/boot can't be formatted as ext4")
        );
        assert_eq!(
            manual(&[kept_esp, root, ("/dev/vda4", "/boot", "null")], &new[..1], sd).as_deref(),
            Some("the boot partition (/boot) must be formatted (it only contains the startup files, which are created new)")
        );
        assert_eq!(manual(&[kept_esp, root, ("/dev/vda4", "/boot", r#""vfat""#)], &new[..1], sd), None, "an existing one, formatted");
        assert_eq!(
            manual(&[kept_esp, root, boot], &[("r", "linux"), ("b", "bios")], sd).as_deref(),
            Some("a new partition is not described properly")
        );
        // a new partition's kind is its role: systemd-boot finds the boot partition by XBOOTLDR's type, which only that kind gets
        let kind = Some("a new partition for /boot has to be of kind xbootldr, and one of that kind is only for /boot");
        assert_eq!(manual(&[kept_esp, root, boot], &[("r", "linux"), ("b", "linux")], sd).as_deref(), kind, "/boot of kind linux");
        assert_eq!(manual(&[kept_esp, root, boot], &[("r", "xbootldr"), ("b", "xbootldr")], sd).as_deref(), kind, "/ of kind xbootldr");
        let esp = ("/dev/vda1", "/boot/efi", r#""vfat""#);
        assert_eq!(manual(&[esp, root], &new, sd).as_deref(), kind, "one made and not used");
        assert_eq!(manual(&[kept_esp, root, ("/dev/vda4", "/boot", r#""vfat""#)], &new, sd).as_deref(), kind, "beside an existing /boot");
        assert_eq!(
            manual(&[kept_esp, root], &new, grub).as_deref(),
            Some("a new partition is not described properly"),
            "with GRUB the kind is refused, as before"
        );
    }

    /// The one account check, as the installer window's Account page and the plan use it (YGG-265): each rule, the first
    /// problem only, and the account database asked only for a name that passed the others.
    #[test]
    fn the_account_check_the_window_shares() {
        let reserved: HashSet<String> = ["sarina", "heimdall"].iter().map(|s| s.to_string()).collect();
        let asked = std::cell::RefCell::new(vec![]);
        let check = |a: Account| {
            account_problem(&a, &reserved, &mut |l: &str| {
                asked.borrow_mut().push(l.to_string());
                ["nobody", "taken"].contains(&l)
            })
        };
        let ok = Account { login: Some("ada"), password: Some("pw"), name: Some("Ada Example"), hostname: Some("ada-pc") };
        assert_eq!(check(ok), None);
        for login in ["root", "live", "greeter", "sarina", "heimdall", "nobody", "taken"] {
            assert_eq!(check(Account { login: Some(login), ..ok }), Some(AccountProblem::Taken), "{login}");
        }
        let long = "a".repeat(33);
        for login in [Some("Ada"), Some("1ada"), Some(""), Some("a b"), Some(long.as_str()), None] {
            assert_eq!(check(Account { login, ..ok }), Some(AccountProblem::Login), "{login:?}");
        }
        assert_eq!(*asked.borrow(), ["ada", "nobody", "taken"], "only a name that is neither malformed nor reserved is looked up");
        assert_eq!(check(Account { password: Some(""), ..ok }), Some(AccountProblem::NoPassword));
        assert_eq!(check(Account { password: None, ..ok }), Some(AccountProblem::NoPassword));
        assert_eq!(check(Account { password: Some("a\nroot:x"), ..ok }), Some(AccountProblem::PasswordLineBreak));
        assert_eq!(check(Account { name: Some("Ada: Example"), ..ok }), Some(AccountProblem::FullName));
        assert_eq!(check(Account { name: None, ..ok }), Some(AccountProblem::FullName));
        assert_eq!(check(Account { name: Some(""), ..ok }), None, "an empty full name is the window's business");
        assert_eq!(check(Account { hostname: Some("-x"), ..ok }), Some(AccountProblem::Hostname));
        assert_eq!(check(Account { hostname: None, ..ok }), Some(AccountProblem::Hostname));
        assert_eq!(check(Account { login: Some("root"), hostname: Some("-x"), ..ok }), Some(AccountProblem::Taken), "the first found");
        assert_eq!(AccountProblem::Taken.message(), "that account name is taken by the system");
    }
}
