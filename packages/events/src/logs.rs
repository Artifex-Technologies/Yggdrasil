//! The logs, laid out as Windows' Event Viewer has them, and what each one reads:
//!
//! | Windows | here |
//! |---|---|
//! | System | the system journal (`journalctl --system`) |
//! | Application | this account's journal: its programs and user services (`journalctl --user`) |
//! | Security | sign-ins, sudo, polkit, PAM, faillock, sshd: the auth and authpriv facilities and those programs, and what a security monitor's integration names (`events`) |
//! | Setup | pacman's log (/var/log/pacman.log), and what a `packages` integration names (`events`) |
//! | (none) | Kernel: the kernel's messages (`_TRANSPORT=kernel`) |
//! | (none) | Problems: the errors and crashes of the last 30 days, each once (problems.rs), and the entries of one of them |
//! | Applications and Services Logs | one per desktop program (its SYSLOG_IDENTIFIER) and one per systemd unit |
//!
//! A log's matches are groups of journal fields: an entry belongs to the log when every field of any one group is as given.
//! The same table is turned into journalctl's matches (groups joined by `+`) and checked here (the made-up data of `--demo`,
//! and the tests), so the two never differ.

use crate::entry::{priority_range, Entry};
use crate::problems::{self, Of};

/// Where in the journal a log looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every journal this account may read.
    All,
    /// The system's (`--system`).
    System,
    /// This account's own (`--user`).
    User,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Log {
    System,
    Application,
    Security,
    Setup,
    Kernel,
    /// A desktop program by its title and the identifiers it writes under.
    Program {
        title: &'static str,
        idents: &'static [&'static str],
    },
    /// A systemd unit; `user` for one of this account's own.
    Unit {
        name: String,
        user: bool,
    },
    /// Every problem of the last days, once.
    Problems,
    /// The entries of one problem; `first_us`: when it first came.
    Problem {
        of: Box<Of>,
        first_us: i64,
    },
}

/// The programs that write to the security log under their own name.
pub const SECURITY_IDENTS: [&str; 20] = [
    "sudo",
    "su",
    "run0",
    "doas",
    "pkexec",
    "polkitd",
    "polkit-agent-helper-1",
    "sshd",
    "sshd-session",
    "systemd-logind",
    "login",
    "greetd",
    "faillock",
    "unix_chkpwd",
    "passwd",
    "chpasswd",
    "useradd",
    "usermod",
    "groupadd",
    "gpasswd",
];

/// syslog's auth (4) and authpriv (10) facilities: what PAM and the sign-in programs write.
const SECURITY_FACILITIES: [&str; 2] = ["4", "10"];

/// The desktop's own programs, each a log under Applications and Services (by the name each writes under).
pub const PROGRAMS: [(&str, &[&str]); 7] = [
    ("Session", &["yggdrasil-compositor-session", "yggdrasil-safe"]),
    ("Compositor", &["yggdrasil-compositor"]),
    ("Panel", &["yggdrasil-panel"]),
    ("Minos", &["minos"]),
    ("Settings", &["yggdrasil-settings"]),
    ("Agora", &["agora"]),
    ("Lock and idle", &["yggdrasil-lock", "yggdrasil-idle", "yggdrasil-greeter"]),
];

/// The five logs at the top of the sidebar.
pub const MAIN: [Log; 5] = [Log::System, Log::Application, Log::Security, Log::Setup, Log::Kernel];

pub type Group = Vec<(String, String)>;

impl Log {
    pub fn title(&self) -> String {
        match self {
            Log::System => "System".into(),
            Log::Application => "Application".into(),
            Log::Security => "Security".into(),
            Log::Setup => "Setup".into(),
            Log::Kernel => "Kernel".into(),
            Log::Program { title, .. } => (*title).into(),
            Log::Unit { name, .. } => name.clone(),
            Log::Problems => "Problems".into(),
            Log::Problem { of, .. } => of.source.clone(),
        }
    }

    /// One line on what the log holds.
    pub fn about(&self) -> &'static str {
        match self {
            Log::System => "The system journal: services, devices, and the kernel",
            Log::Application => "Your own apps and services",
            Log::Security => "Sign-ins, sudo, polkit, password checks, and remote sign-ins",
            Log::Setup => "Software installed, updated, and removed by the package manager",
            Log::Kernel => "Kernel messages: hardware, drivers, and file systems",
            Log::Program { .. } => "A desktop component",
            Log::Unit { user: false, .. } => "A system service",
            Log::Unit { user: true, .. } => "One of your services",
            Log::Problems => "Errors and crashes from the last 30 days, each listed once",
            Log::Problem { .. } => "The entries for one problem, newest first",
        }
    }

    /// Whether its levels, boot and time can be chosen: a problem's entries are all it has.
    pub fn has_choices(&self) -> bool {
        !matches!(self, Log::Problems | Log::Problem { .. })
    }

    /// Whether it is read from the journal (Setup is a file).
    pub fn journal(&self) -> bool {
        !matches!(self, Log::Setup)
    }

    pub fn scope(&self) -> Scope {
        match self {
            Log::System => Scope::System,
            Log::Application => Scope::User,
            _ => Scope::All,
        }
    }

    /// Whether reading it needs the system journal (and so the systemd-journal or wheel group).
    pub fn needs_system(&self) -> bool {
        matches!(self, Log::System | Log::Security | Log::Kernel | Log::Unit { user: false, .. })
    }

    /// Its groups of matches (any one group, every field in it); empty: every entry of its scope. `extra` are the matches an
    /// integration adds to it (`events`).
    pub fn groups(&self, extra: &[(String, String)]) -> Vec<Group> {
        let one = |f: &str, v: &str| vec![(f.to_string(), v.to_string())];
        let mut g: Vec<Group> = match self {
            Log::System | Log::Application | Log::Setup => vec![],
            Log::Security => SECURITY_FACILITIES
                .iter()
                .map(|f| one("SYSLOG_FACILITY", f))
                .chain(SECURITY_IDENTS.iter().map(|i| one("SYSLOG_IDENTIFIER", i)))
                .collect(),
            Log::Kernel => vec![one("_TRANSPORT", "kernel")],
            Log::Program { idents, .. } => idents.iter().map(|i| one("SYSLOG_IDENTIFIER", i)).collect(),
            Log::Unit { name, user: false } => vec![one("_SYSTEMD_UNIT", name)],
            Log::Unit { name, user: true } => vec![one("_SYSTEMD_USER_UNIT", name)],
            Log::Problems => vec![],
            Log::Problem { of, .. } => of.by.iter().map(|(f, v)| one(f, v)).collect(),
        };
        g.extend(extra.iter().map(|(f, v)| one(f, v)));
        g
    }

    /// Whether an entry belongs to the log (by its groups; the scope by the user-unit fields, as the made-up data has them).
    pub fn matches(&self, e: &Entry, extra: &[(String, String)]) -> bool {
        if let Log::Problem { of, .. } = self {
            return problems::counts(e) && Of::entry(e).id == of.id;
        }
        let users = e.field("_SYSTEMD_USER_UNIT").is_some() || e.field("_SYSTEMD_USER_SLICE").is_some();
        match self.scope() {
            Scope::System if users => return false,
            Scope::User if !users => return false,
            _ => {}
        }
        let groups = self.groups(extra);
        groups.is_empty() || groups.iter().any(|g| g.iter().all(|(f, v)| e.field(f) == Some(v.as_str())))
    }
}

/// journalctl's arguments for the matches: each group's fields, groups joined by "+".
pub fn match_args(groups: &[Group]) -> Vec<String> {
    let mut out = vec![];
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            out.push("+".to_string());
        }
        out.extend(g.iter().map(|(f, v)| format!("{f}={v}")));
    }
    out
}

/// An integration's `events` value as matches: `FIELD=value` words; anything else (an option, a field name journald would
/// refuse) is dropped, so a file can never pass journalctl an option.
pub fn parse_extra(value: &str) -> Vec<(String, String)> {
    value
        .split_whitespace()
        .filter_map(|w| w.split_once('='))
        .filter(|(f, v)| {
            !f.is_empty()
                && !v.is_empty()
                && f.len() <= 64
                && f.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                && !f.starts_with(|c: char| c.is_ascii_digit())
        })
        .map(|(f, v)| (f.to_string(), v.to_string()))
        .collect()
}

/// When, besides the boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since {
    Any,
    Hour,
    Day,
    Week,
}

impl Since {
    pub const ALL: [Since; 4] = [Since::Any, Since::Hour, Since::Day, Since::Week];

    pub fn name(self) -> &'static str {
        match self {
            Since::Any => "Any time",
            Since::Hour => "Last hour",
            Since::Day => "Last 24 hours",
            Since::Week => "Last 7 days",
        }
    }

    /// journalctl's `--since` value.
    pub fn arg(self) -> Option<&'static str> {
        match self {
            Since::Any => None,
            Since::Hour => Some("-1h"),
            Since::Day => Some("-1d"),
            Since::Week => Some("-7d"),
        }
    }

    pub fn seconds(self) -> Option<i64> {
        match self {
            Since::Any => None,
            Since::Hour => Some(3600),
            Since::Day => Some(86_400),
            Since::Week => Some(7 * 86_400),
        }
    }
}

/// Which boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Boot {
    /// This boot (`-b 0`).
    Current,
    /// A boot by its ID (journalctl --list-boots).
    Id(String),
    /// Every boot the journal keeps.
    All,
}

/// What is asked of the journal: a page of up to `limit` entries, newest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub log: Log,
    pub extra: Vec<(String, String)>,
    pub boot: Boot,
    pub since: Since,
    pub levels: [bool; 5],
    /// Searched by journalctl itself (`--grep`, any case) once Enter is pressed in the search box.
    pub grep: String,
    /// The page before this entry (Load older): its cursor.
    pub older_than: Option<String>,
    pub limit: usize,
}

/// Entries per page.
pub const PAGE: usize = 500;

impl Query {
    fn common(&self, out: &mut Vec<String>) {
        match self.log.scope() {
            Scope::System => out.push("--system".into()),
            Scope::User => out.push("--user".into()),
            Scope::All => {}
        }
        if let Some(p) = priority_range(&self.levels) {
            out.extend(["--priority".into(), p]);
        }
        if !self.grep.trim().is_empty() {
            out.extend(["--grep".into(), self.grep.trim().to_string(), "--case-sensitive=false".into()]);
        }
    }

    /// journalctl's arguments for the page (without the program).
    pub fn args(&self) -> Vec<String> {
        let mut out: Vec<String> = ["--output=json", "--all", "--no-pager", "--reverse", "--lines"].iter().map(|s| s.to_string()).collect();
        // (a problem's are picked from what its program wrote: reading ends when there are enough)
        out.push(if self.log.has_choices() { self.limit.to_string() } else { "all".into() });
        self.common(&mut out);
        match &self.boot {
            Boot::Current => out.extend(["--boot".into(), "0".into()]),
            Boot::Id(id) => out.extend(["--boot".into(), id.clone()]),
            Boot::All => {}
        }
        // journalctl takes one of the two: an older page is cut where the time begins as it is read (`too_old`)
        match (&self.older_than, &self.log, self.since.arg()) {
            (Some(c), ..) => out.push(format!("--after-cursor={c}")),
            (None, Log::Problem { first_us, .. }, _) => out.push(format!("--since=@{}", first_us.div_euclid(1_000_000))),
            (None, _, Some(s)) => out.push(format!("--since={s}")),
            _ => {}
        }
        out.extend(match_args(&self.log.groups(&self.extra)));
        out
    }

    /// journalctl's arguments for following the log (live): what comes after `after` (the newest entry shown), or from now.
    pub fn follow_args(&self, after: Option<&str>) -> Vec<String> {
        let mut out: Vec<String> = ["--output=json", "--all", "--no-pager", "--follow"].iter().map(|s| s.to_string()).collect();
        match after {
            Some(c) => out.push(format!("--after-cursor={c}")),
            None => out.extend(["--lines".into(), "0".into()]),
        }
        self.common(&mut out);
        out.extend(match_args(&self.log.groups(&self.extra)));
        out
    }

    /// Whether an entry is from before the time that is asked for, at `now_us`.
    pub fn too_old(&self, e: &Entry, now_us: i64) -> bool {
        match (&self.log, self.since.seconds()) {
            (Log::Problem { first_us, .. }, _) => e.time_us < *first_us,
            (_, Some(s)) => e.time_us < now_us - s * 1_000_000,
            _ => false,
        }
    }

    /// Whether an entry passes the level ticks (journalctl's `-p` takes a range only: the levels between are dropped here).
    pub fn level_ok(&self, e: &Entry) -> bool {
        self.levels[e.level.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::parse_journal_line;

    fn entry(json: &str) -> Entry {
        parse_journal_line(json).unwrap()
    }

    fn query(log: Log) -> Query {
        Query {
            log,
            extra: vec![],
            boot: Boot::Current,
            since: Since::Any,
            levels: [true; 5],
            grep: String::new(),
            older_than: None,
            limit: 500,
        }
    }

    #[test]
    fn each_log_finds_its_own_entries() {
        let sudo = entry(
            r#"{"__REALTIME_TIMESTAMP":"1","SYSLOG_IDENTIFIER":"sudo","SYSLOG_FACILITY":"10","MESSAGE":"example : TTY=pts/0 ; COMMAND=/usr/bin/true"}"#,
        );
        let pam = entry(r#"{"__REALTIME_TIMESTAMP":"1","SYSLOG_IDENTIFIER":"example-login","SYSLOG_FACILITY":"4"}"#);
        let kernel = entry(r#"{"__REALTIME_TIMESTAMP":"1","_TRANSPORT":"kernel","MESSAGE":"usb 1-2: new device"}"#);
        let unit = entry(r#"{"__REALTIME_TIMESTAMP":"1","_SYSTEMD_UNIT":"example.service","SYSLOG_IDENTIFIER":"exampled"}"#);
        let mine = entry(r#"{"__REALTIME_TIMESTAMP":"1","_SYSTEMD_USER_UNIT":"example-sync.service","SYSLOG_IDENTIFIER":"example-sync"}"#);
        let panel = entry(r#"{"__REALTIME_TIMESTAMP":"1","_SYSTEMD_USER_SLICE":"app.slice","SYSLOG_IDENTIFIER":"yggdrasil-panel"}"#);
        let none: &[(String, String)] = &[];
        assert!(Log::Security.matches(&sudo, none) && Log::Security.matches(&pam, none));
        assert!(!Log::Security.matches(&kernel, none) && !Log::Security.matches(&unit, none));
        assert!(Log::Kernel.matches(&kernel, none) && !Log::Kernel.matches(&sudo, none));
        assert!(Log::System.matches(&unit, none) && !Log::System.matches(&mine, none), "System: not a user's own");
        assert!(Log::Application.matches(&mine, none) && !Log::Application.matches(&unit, none));
        let svc = Log::Unit { name: "example.service".into(), user: false };
        assert!(svc.matches(&unit, none) && !svc.matches(&mine, none));
        let user_svc = Log::Unit { name: "example-sync.service".into(), user: true };
        assert!(user_svc.matches(&mine, none));
        let (title, idents) = PROGRAMS[2];
        assert!(Log::Program { title, idents }.matches(&panel, none));
        // what a security monitor's integration adds
        let monitor = entry(r#"{"__REALTIME_TIMESTAMP":"1","_SYSTEMD_UNIT":"example-monitor.service"}"#);
        let extra = parse_extra("_SYSTEMD_UNIT=example-monitor.service");
        assert!(!Log::Security.matches(&monitor, none) && Log::Security.matches(&monitor, &extra));
    }

    #[test]
    fn the_matches_become_journalctl_arguments() {
        let a = query(Log::Kernel).args();
        assert_eq!(&a[..6], ["--output=json", "--all", "--no-pager", "--reverse", "--lines", "500"]);
        assert!(a.ends_with(&["--boot".into(), "0".into(), "_TRANSPORT=kernel".into()]), "{a:?}");
        let s = query(Log::Security).args();
        let m = match_args(&Log::Security.groups(&[]));
        assert_eq!(m[..3], ["SYSLOG_FACILITY=4", "+", "SYSLOG_FACILITY=10"]);
        assert!(s.ends_with(&m));
        assert_eq!(m.iter().filter(|w| *w == "+").count(), Log::Security.groups(&[]).len() - 1);
        assert!(query(Log::System).args().contains(&"--system".to_string()));
        assert!(query(Log::Application).args().contains(&"--user".to_string()));
        let mut q = query(Log::Unit { name: "example.service".into(), user: false });
        q.boot = Boot::All;
        q.since = Since::Day;
        q.levels = [true, true, false, false, false];
        q.grep = " disk ".into();
        q.older_than = Some("s=1;i=2".into());
        let a = q.args();
        for want in
            ["--priority", "0..3", "--grep", "disk", "--case-sensitive=false", "--after-cursor=s=1;i=2", "_SYSTEMD_UNIT=example.service"]
        {
            assert!(a.contains(&want.to_string()), "{want} in {a:?}");
        }
        assert!(!a.contains(&"--boot".to_string()), "every boot");
        assert!(!a.iter().any(|w| w.starts_with("--since")), "journalctl refuses both: {a:?}");
        let old = |us: i64| entry(&format!(r#"{{"__REALTIME_TIMESTAMP":"{us}"}}"#));
        let now = 200_000 * 1_000_000;
        assert!(q.too_old(&old(now - 86_401 * 1_000_000), now) && !q.too_old(&old(now - 86_399 * 1_000_000), now));
        q.older_than = None;
        assert!(q.args().contains(&"--since=-1d".to_string()));
    }

    #[test]
    fn following_starts_after_the_newest_entry_shown() {
        let q = query(Log::Kernel);
        let a = q.follow_args(Some("s=9"));
        assert!(a.contains(&"--follow".into()) && a.contains(&"--after-cursor=s=9".into()) && !a.contains(&"--reverse".into()));
        let b = q.follow_args(None);
        assert!(b.windows(2).any(|w| w == ["--lines", "0"]), "from now: nothing older");
    }

    #[test]
    fn an_integrations_matches_cannot_be_options() {
        let m = parse_extra("_SYSTEMD_UNIT=example-monitor.service SYSLOG_IDENTIFIER=example-alerts --output=cat lower=x =v X= 9X=y");
        assert_eq!(m, [("_SYSTEMD_UNIT".into(), "example-monitor.service".into()), ("SYSLOG_IDENTIFIER".into(), "example-alerts".into())]);
    }

    #[test]
    fn levels_between_the_range_are_dropped_here() {
        let mut q = query(Log::System);
        q.levels = [false, true, false, true, false];
        let warn = entry(r#"{"__REALTIME_TIMESTAMP":"1","PRIORITY":"4"}"#);
        let info = entry(r#"{"__REALTIME_TIMESTAMP":"1","PRIORITY":"6"}"#);
        assert!(!q.level_ok(&warn) && q.level_ok(&info));
    }
}
