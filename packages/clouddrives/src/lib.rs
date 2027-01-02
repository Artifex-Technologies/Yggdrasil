//! Cloud drives, shared by Settings > Cloud storage (which adds, mounts and removes them) and Minos (which lists
//! them under Cloud storage in its sidebar).
//!
//! Linux has no single cloud API, so a drive is one of two things:
//!
//! - an **rclone remote** mounted as a folder (`~/Cloud/NAME` unless chosen otherwise) by `rclone mount --vfs-cache-mode full`,
//!   run by a systemd *user* unit, so the drive stays mounted when Minos and Settings are closed. The unit file
//!   (`~/.config/systemd/user/yggdrasil-cloud-NAME.service`) is written only when the person presses Mount or turns on
//!   "Mount at sign-in". Proton Drive's remote `proton` uses the unit that ships with Minos (`proton-drive.service`, mounted at
//!   `~/ProtonDrive`), so Minos's own Proton Drive sign-in and this list agree;
//! - a **folder** a sync app keeps (the Proton Drive or Nextcloud desktop app's folder): listed, never mounted.
//!
//! The sign-in is always the provider's own, through rclone (`rclone config create NAME TYPE`, which opens the browser); no
//! account of ours is involved. Removing a drive removes its rclone remote and its unit, never a file in the cloud.
//!
//! The list is `~/.config/yggdrasil/cloud-drives.conf` (`[remote NAME]` / `[folder NAME]` sections of `key = value` lines),
//! in the folder Minos already watches, so its sidebar follows Settings without a restart. Every command goes through [`Sys`],
//! so the tests run against a stand-in and never start rclone or systemctl.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The list's file name, in Yggdrasil's settings folder.
pub const LIST_FILE: &str = "cloud-drives.conf";
/// Proton Drive's remote: the name Minos's own sign-in and its shipped mount unit use.
pub const PROTON_REMOTE: &str = "proton";
/// rclone's type for Proton Drive.
pub const PROTON_TYPE: &str = "protondrive";
/// The user unit that ships with Minos and mounts the `proton` remote at ~/ProtonDrive.
pub const PROTON_UNIT: &str = "proton-drive.service";
/// The install command shown when rclone is missing (the Arch family's; nothing is installed for the person).
pub const INSTALL_HINT: &str = "sudo pacman -S rclone";

/// How a provider's sign-in works.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SignIn {
    /// `rclone config create NAME TYPE` opens the provider's page in the browser; its output is shown while it waits.
    Browser,
    /// The provider wants a user name, a password or keys: rclone's own questions (`rclone config create NAME TYPE --all`) in a
    /// terminal, where the password is typed into rclone and never passes through a command line.
    Terminal,
}

/// A provider that can be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provider {
    /// rclone's type.
    pub kind: &'static str,
    pub label: &'static str,
    /// The name a new drive of this kind gets (a number is added when it is taken).
    pub default_name: &'static str,
    pub sign_in: SignIn,
    pub about: &'static str,
}

pub const PROVIDERS: [Provider; 7] = [
    Provider {
        kind: PROTON_TYPE,
        label: "Proton Drive",
        default_name: PROTON_REMOTE,
        sign_in: SignIn::Terminal,
        about: "rclone will ask for your Proton user name, password, and two-factor code in a terminal",
    },
    Provider {
        kind: "drive",
        label: "Google Drive",
        default_name: "GoogleDrive",
        sign_in: SignIn::Browser,
        about: "Google's sign-in page opens in your browser",
    },
    Provider {
        kind: "onedrive",
        label: "OneDrive",
        default_name: "OneDrive",
        sign_in: SignIn::Browser,
        about: "Microsoft's sign-in page opens in your browser",
    },
    Provider {
        kind: "dropbox",
        label: "Dropbox",
        default_name: "Dropbox",
        sign_in: SignIn::Browser,
        about: "Dropbox's sign-in page opens in your browser",
    },
    Provider {
        kind: "box",
        label: "Box",
        default_name: "Box",
        sign_in: SignIn::Browser,
        about: "Box's sign-in page opens in your browser",
    },
    Provider {
        kind: "webdav",
        label: "WebDAV / Nextcloud",
        default_name: "WebDAV",
        sign_in: SignIn::Terminal,
        about: "rclone will ask for the server's address, your user name, and an app password in a terminal",
    },
    Provider {
        kind: "s3",
        label: "S3",
        default_name: "S3",
        sign_in: SignIn::Terminal,
        about: "rclone will ask for the provider, region, and access keys in a terminal",
    },
];

/// The provider of an rclone type, when it is one of those that can be added here.
pub fn provider(kind: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.kind == kind)
}

/// What to call an rclone type: the provider's name, or the type itself for one not in the list.
pub fn provider_label(kind: &str) -> &str {
    provider(kind).map(|p| p.label).unwrap_or(kind)
}

// ------------------------------------------------------------------------------------------------ the list

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An rclone remote, mounted at `mount`.
    Remote { provider: String, mount: PathBuf },
    /// A folder a sync app keeps.
    Folder { path: PathBuf },
}

/// One drive. For a remote, `name` is the rclone remote's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    pub name: String,
    pub kind: Kind,
}

impl Drive {
    /// Where its files are: the mount point or the folder.
    pub fn path(&self) -> &Path {
        match &self.kind {
            Kind::Remote { mount, .. } => mount,
            Kind::Folder { path } => path,
        }
    }

    /// rclone's type, for a remote.
    pub fn provider(&self) -> Option<&str> {
        match &self.kind {
            Kind::Remote { provider, .. } => Some(provider),
            Kind::Folder { .. } => None,
        }
    }

    /// Proton Drive's remote, mounted by the unit that ships with Minos.
    pub fn is_proton(&self) -> bool {
        self.name == PROTON_REMOTE && self.provider() == Some(PROTON_TYPE)
    }

    /// The systemd user unit that mounts it (None for a folder).
    pub fn unit(&self) -> Option<String> {
        match self.kind {
            Kind::Folder { .. } => None,
            _ if self.is_proton() => Some(PROTON_UNIT.into()),
            _ => Some(unit_name(&self.name)),
        }
    }

    /// The name shown: Proton Drive and Google Drive by their own names, the rest as they were named. (A remote's name has no spaces.)
    pub fn label(&self) -> &str {
        match (self.provider(), self.name.as_str()) {
            (Some(PROTON_TYPE), PROTON_REMOTE) => "Proton Drive",
            (Some("drive"), "GoogleDrive") => "Google Drive",
            (Some("drive"), "GoogleDrive2") => "Google Drive 2",
            (Some("drive"), "GoogleDrive3") => "Google Drive 3",
            (_, name) => name,
        }
    }
}

/// Proton Drive's remote as a drive (where the shipped unit mounts it).
pub fn proton_drive(home: &Path) -> Drive {
    Drive { name: PROTON_REMOTE.into(), kind: Kind::Remote { provider: PROTON_TYPE.into(), mount: home.join("ProtonDrive") } }
}

/// The unit for a remote: `yggdrasil-cloud-NAME.service`.
pub fn unit_name(name: &str) -> String {
    format!("yggdrasil-cloud-{name}.service")
}

/// A name a new remote may have here: 1 to 32 letters, digits, `-` and `_`, starting with a letter or digit. (rclone allows more,
/// but this one also becomes a unit name and a folder name, so it is kept plain.)
pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
}

/// The same for a new one. A dash at the end makes a name that rclone refuses to mount.
pub fn valid_new_name(name: &str) -> bool {
    valid_name(name) && !name.ends_with('-')
}

/// A folder a drive may be mounted at or listed from: absolute, not `/`, no `..`, and none of the characters a unit file or the
/// list would have to escape (`"`, `\`, control characters).
pub fn valid_path(p: &Path) -> bool {
    let s = p.to_string_lossy();
    p.is_absolute()
        && p != Path::new("/")
        && !p.components().any(|c| c == std::path::Component::ParentDir)
        && !s.chars().any(|c| c.is_control() || c == '"' || c == '\\')
}

/// Where a new drive is mounted unless another folder is chosen: ~/Cloud/NAME.
pub fn default_mount(home: &Path, name: &str) -> PathBuf {
    home.join("Cloud").join(name)
}

/// The name a new drive of `p` gets: its default, or with 2, 3, ... after it when `taken` has that already.
pub fn default_name(p: &Provider, taken: &[String]) -> String {
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if free(p.default_name) {
        return p.default_name.to_string();
    }
    (2..).map(|i| format!("{}{i}", p.default_name)).find(|n| free(n)).unwrap_or_default()
}

/// Reads the list. Tolerant: unknown keys and sections are skipped, a drive missing a field or with a name or path that is not
/// allowed is left out, and a second drive with a name already listed is ignored.
pub fn parse_list(text: &str) -> Vec<Drive> {
    let mut out: Vec<Drive> = Vec::new();
    let mut cur: Option<(bool, String, BTreeMap<String, String>)> = None;
    let finish = |cur: Option<(bool, String, BTreeMap<String, String>)>, out: &mut Vec<Drive>| {
        let Some((remote, name, keys)) = cur else { return };
        let path = |k: &str| keys.get(k).map(PathBuf::from).filter(|p| valid_path(p));
        let kind = if remote {
            if !valid_name(&name) {
                return;
            }
            match (keys.get("type").filter(|t| valid_name(t)), path("mount")) {
                (Some(t), Some(mount)) => Kind::Remote { provider: t.clone(), mount },
                _ => return,
            }
        } else {
            match path("path") {
                Some(path) if !name.is_empty() && !name.chars().any(char::is_control) => Kind::Folder { path },
                _ => return,
            }
        };
        if !out.iter().any(|d| d.name == name) {
            out.push(Drive { name, kind });
        }
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(head) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            finish(cur.take(), &mut out);
            cur = match head.split_once(' ') {
                Some(("remote", n)) => Some((true, n.trim().to_string(), BTreeMap::new())),
                Some(("folder", n)) => Some((false, n.trim().to_string(), BTreeMap::new())),
                _ => None,
            };
            continue;
        }
        if let (Some((_, _, keys)), Some((k, v))) = (cur.as_mut(), line.split_once('=')) {
            keys.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    finish(cur, &mut out);
    out
}

/// The list as its file holds it.
pub fn write_list(drives: &[Drive]) -> String {
    let mut s = String::from(
        "# Cloud drives: written by Settings > Cloud storage; Minos lists them under Cloud storage.\n\
         # [remote NAME] is an rclone remote mounted at `mount`; [folder NAME] is a folder a sync app keeps.\n",
    );
    for d in drives {
        s.push('\n');
        match &d.kind {
            Kind::Remote { provider, mount } => {
                s.push_str(&format!("[remote {}]\ntype = {provider}\nmount = {}\n", d.name, mount.display()))
            }
            Kind::Folder { path } => s.push_str(&format!("[folder {}]\npath = {}\n", d.name, path.display())),
        }
    }
    s
}

/// Where the list and the units live, and the home folder new mounts go under.
#[derive(Clone, Debug)]
pub struct Paths {
    pub list: PathBuf,
    /// systemd's folder for the user's own units.
    pub units: PathBuf,
    pub home: PathBuf,
    /// This session's folder for sockets and the like.
    pub run: PathBuf,
}

impl Paths {
    /// This account's: ~/.config/yggdrasil/cloud-drives.conf and ~/.config/systemd/user (XDG_CONFIG_HOME respected).
    pub fn user() -> Paths {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let config =
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
        let run = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(|| PathBuf::from("/nonexistent"), PathBuf::from);
        Paths { list: yggdrasil_conf::dirs::config().join(LIST_FILE), units: config.join("systemd/user"), home, run }
    }
}

/// Held while the list, the folders in it or rclone's settings are looked at and then changed: of two changes at once one could undo the
/// other.
static TURN: Mutex<()> = Mutex::new(());

/// The list as saved (empty when there is none).
pub fn load(paths: &Paths) -> Vec<Drive> {
    std::fs::read_to_string(&paths.list).map(|t| parse_list(&t)).unwrap_or_default()
}

/// Saves the list (whole, through a temporary file, so a reader never sees half of it).
pub fn save(paths: &Paths, drives: &[Drive]) -> std::io::Result<()> {
    write_file(&paths.list, &write_list(drives))
}

fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

// ------------------------------------------------------------------------------------------------ rclone's remotes

/// A remote in rclone's config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    /// rclone's type (`drive`, `onedrive`, ...).
    pub provider: String,
    /// False for a provider that signs in through the browser and has no token yet (a sign-in that was stopped).
    pub signed_in: bool,
}

/// rclone types that sign in through the browser and keep a token.
fn needs_token(kind: &str) -> bool {
    matches!(kind, "drive" | "onedrive" | "dropbox" | "box" | "pcloud" | "gphotos" | "yandex" | "hidrive" | "zoho" | "jottacloud")
}

/// `rclone config dump`: a JSON object of remotes, each with its `type` and settings. Only the names, types and whether a token
/// is there are kept; the settings (tokens, keys) are dropped as soon as they are read.
pub fn parse_config_dump(json: &str) -> Result<Vec<Remote>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Couldn't read rclone's config: {e}"))?;
    let obj = v.as_object().ok_or("rclone's config isn't a list of remotes")?;
    let mut out: Vec<Remote> = obj
        .iter()
        .filter_map(|(name, r)| {
            let provider = r.get("type")?.as_str()?.to_string();
            let token = r.get("token").and_then(|t| t.as_str()).is_some_and(|t| !t.trim().is_empty());
            Some(Remote { signed_in: token || !needs_token(&provider), name: name.clone(), provider })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// `rclone listremotes` (`name:` lines) or `rclone listremotes --long` (`name:   type`). Whether a remote is signed in is not
/// known from it, so each is taken as signed in.
pub fn parse_listremotes(text: &str) -> Vec<Remote> {
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.trim().split_once(':')?;
            (!name.is_empty()).then(|| Remote { name: name.to_string(), provider: rest.trim().to_string(), signed_in: true })
        })
        .collect()
}

/// The remotes rclone has: from `rclone config dump`, or `rclone listremotes --long` when that cannot be read. rclone never asks
/// for a config password here (`--ask-password=false`): an encrypted config is reported, not unlocked.
pub fn remotes(sys: &dyn Sys) -> Result<Vec<Remote>, String> {
    if let Some(r) = sys.run("rclone", &["config", "dump", "--ask-password=false"]).and_then(|j| parse_config_dump(&j).ok()) {
        return Ok(r);
    }
    sys.run("rclone", &["listremotes", "--long", "--ask-password=false"])
        .map(|t| parse_listremotes(&t))
        .ok_or_else(|| "rclone couldn't list its remotes. Is its config locked with a password?".to_string())
}

/// The drives Settings shows: Proton Drive first when rclone has its remote, then the list.
pub fn with_proton(list: &[Drive], remotes: &[Remote], home: &Path) -> Vec<Drive> {
    let mut out = Vec::new();
    if remotes.iter().any(|r| r.name == PROTON_REMOTE && r.provider == PROTON_TYPE) && !list.iter().any(Drive::is_proton) {
        out.push(proton_drive(home));
    }
    out.extend(list.iter().cloned());
    out
}

// ------------------------------------------------------------------------------------------------ the mount unit

/// A path or word as one argument in a unit file's command line: in double quotes, with systemd's specifiers (`%`) and variables
/// (`$`) doubled so they are taken as they are. (Paths with `"` or `\` are refused by `valid_path` before this.)
fn sd_arg(s: &str) -> String {
    format!("\"{}\"", s.replace('%', "%%").replace('$', "$$"))
}

/// What rclone is told to do in the unit.
fn mount_args(name: &str, mount: &Path) -> String {
    format!(" mount {name}: {} --vfs-cache-mode full --dir-cache-time 5m", sd_arg(&mount.to_string_lossy()))
}

/// The unit that mounts remote `name` at `mount`, with rclone and fusermount3 at the paths given. None for a name or path that is
/// not allowed.
pub fn unit_text(name: &str, mount: &Path, rclone: &Path, fusermount: &Path) -> Option<String> {
    if !valid_name(name) || !valid_path(mount) || !valid_path(rclone) || !valid_path(fusermount) {
        return None;
    }
    let m = sd_arg(&mount.to_string_lossy());
    let (rc, fm) = (sd_arg(&rclone.to_string_lossy()), sd_arg(&fusermount.to_string_lossy()));
    // (every letter stays: a unit that is written again is younger than its drive's folder, which Minos then takes for somebody else's)
    Some(format!(
        "# Written by Settings > Cloud Storage: mounts the rclone remote \"{name}\" at {mount}. Removing the drive there\n\
         # removes this file and the remote; the files in the cloud are never touched.\n\
         [Unit]\n\
         Description=Cloud drive {name} (rclone mount)\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         # a sign-in that fails (a lapsed token, no network yet) is not retried every few seconds\n\
         StartLimitIntervalSec=600\n\
         StartLimitBurst=3\n\
         \n\
         [Service]\n\
         Type=notify\n\
         ExecStartPre=/usr/bin/mkdir -p {m}\n\
         ExecStart={rc}{mounts}\n\
         ExecStop={fm} -u {m}\n\
         Restart=on-failure\n\
         RestartSec=30\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        mount = mount.display(),
        mounts = mount_args(name, mount),
    ))
}

/// Writes the drive's unit file into `paths.units` when it is missing or different; whether it was written (systemd then has to
/// read it again). Proton Drive's unit ships with Minos and a folder has none: nothing is written for them.
pub fn write_unit(paths: &Paths, d: &Drive, rclone: &Path, fusermount: &Path) -> Result<bool, String> {
    let Kind::Remote { mount, .. } = &d.kind else { return Ok(false) };
    if d.is_proton() {
        return Ok(false);
    }
    let text = unit_text(&d.name, mount, rclone, fusermount).ok_or("The drive's name or folder can't be used")?;
    let file = paths.units.join(unit_name(&d.name));
    if std::fs::read_to_string(&file).ok().as_deref() == Some(text.as_str()) {
        return Ok(false);
    }
    write_file(&file, &text).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    Ok(true)
}

/// Whether the drive's unit mounts it as the one written here does. Of one that somebody wrote or changed by hand it is not known what
/// it mounts, and how.
pub fn own_unit(paths: &Paths, d: &Drive) -> bool {
    let unit = unit_name(&d.name);
    let text = std::fs::read_to_string(paths.units.join(&unit)).unwrap_or_default();
    // systemd reads the folder of this unit, and one for each part of its name that ends in a dash (`systemctl --user edit`)
    let stem = unit.trim_end_matches(".service");
    let changes = |s: &str| std::fs::read_dir(paths.units.join(format!("{s}.service.d"))).into_iter().flatten().flatten();
    let changed = |s: &str| changes(s).any(|f| f.path().extension().is_some_and(|e| e == "conf"));
    text.lines().any(|l| l.starts_with("ExecStart=") && l.ends_with(&mount_args(&d.name, d.path())))
        && !stem.match_indices('-').map(|(i, _)| &stem[..=i]).chain([stem]).any(changed)
}

// ------------------------------------------------------------------------------------------------ the folder

/// Another drive that has the same folder as `d`, or one in it or around it: of a file that is saved there nobody can say for which of
/// the two it is. What is mounted somewhere else (another cloud drive, a share) is not asked: it may not answer.
pub fn clash<'a>(mountinfo: &str, drives: &'a [Drive], d: &Drive) -> Option<&'a Drive> {
    // what is not there yet will be in a folder that may be reached by a link
    let real = |p: &Path| p.ancestors().find_map(|a| Some(a.canonicalize().ok()?.join(p.strip_prefix(a).ok()?))).unwrap_or(p.into());
    let mine = real(d.path());
    let mut away = mount_points(mountinfo);
    away.retain(|m| !mine.starts_with(m));
    drives.iter().filter(|o| o.name != d.name).find(|o| {
        let there = o.path();
        let other = if away.iter().any(|m| there.starts_with(m)) { there.into() } else { real(there) };
        other.starts_with(&mine) || mine.starts_with(&other)
    })
}

/// Whether a new drive may have its folder; Err says why not. What a person keeps in a folder is never for the cloud.
pub fn check_folder(sys: &dyn Sys, paths: &Paths, d: &Drive) -> Result<(), String> {
    // Proton Drive's is its own before it is added, too
    let drives: Vec<Drive> = load(paths).into_iter().chain([proton_drive(&paths.home)]).collect();
    if let Some(o) = clash(&sys.mountinfo(), &drives, d) {
        return Err(format!("That folder belongs to {}, or one of the two is inside the other. Choose another folder.", o.label()));
    }
    match std::fs::read_dir(d.path()).map(|mut files| files.next().is_none()) {
        Ok(true) => Ok(()),
        Ok(false) => Err("That folder isn't empty. Choose an empty one, or one that doesn't exist yet.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => Err("That's a file. Choose a folder.".into()),
        Err(e) => Err(format!("Couldn't open that folder: {e}")),
    }
}

/// Why a drive stays off although it was to be mounted, where Minos' step before the mount left it in words.
pub fn why(paths: &Paths, d: &Drive) -> Option<String> {
    let file = paths.run.join(d.unit()?).with_extension("why");
    Some(std::fs::read_to_string(file).ok()?.trim().to_string()).filter(|w| !w.is_empty())
}

// ------------------------------------------------------------------------------------------------ state

/// How a drive is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Mounted,
    NotMounted,
    /// Its unit is starting (signing in, mounting).
    Starting,
    /// Its unit failed (a lapsed sign-in, no network, a wrong folder).
    Failed,
    /// Its remote has no token: the browser sign-in was not finished.
    NotSignedIn,
    /// A sync app's folder that is there.
    Ready,
    /// A sync app's folder that is not there.
    Missing,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Mounted => "Connected",
            State::NotMounted => "Not connected",
            State::Starting => "Connecting…",
            State::Failed => "Couldn't connect",
            State::NotSignedIn => "Not signed in",
            State::Ready => "Ready",
            State::Missing => "Folder missing",
        }
    }

    /// Its files can be opened.
    pub fn usable(self) -> bool {
        matches!(self, State::Mounted | State::Ready)
    }

    pub fn is_error(self) -> bool {
        matches!(self, State::Failed | State::NotSignedIn | State::Missing)
    }
}

/// mountinfo writes a space, tab, newline and backslash in a path as \040, \011, \012 and \134.
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mount points in /proc/self/mountinfo's text.
pub fn mount_points(mountinfo: &str) -> Vec<PathBuf> {
    mountinfo.lines().filter_map(|l| l.split(' ').nth(4)).map(|p| PathBuf::from(unescape_mount(p))).collect()
}

/// The folders of those of the drives that are mounted, as the drives name them. A folder may be reached by a link, and the mount table
/// has only where that leads.
pub fn mounted<'a>(mountinfo: &str, drives: impl IntoIterator<Item = &'a Drive>) -> Vec<PathBuf> {
    let points = mount_points(mountinfo);
    let on = |p: &Path| points.iter().any(|m| m == p);
    drives.into_iter().map(Drive::path).filter(|p| on(p) || on(&leads_to(&points, p))).map(Path::to_path_buf).collect()
}

/// Where a path leads. What is mounted somewhere else than above it is not asked for links: it may not answer.
fn leads_to(points: &[PathBuf], p: &Path) -> PathBuf {
    let parts = |p: &Path| p.components().map(|c| c.as_os_str().to_os_string()).collect::<Vec<_>>();
    let (mut at, mut links, mut left) = (PathBuf::new(), 0, parts(p));
    left.reverse();
    while let Some(part) = left.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        let next = at.join(part);
        let away = points.iter().any(|m| next.starts_with(m) && !p.starts_with(m));
        match if away || links == 40 { None } else { std::fs::read_link(&next).ok() } {
            Some(to) => {
                links += 1;
                left.extend(parts(&to).into_iter().rev());
            }
            None => at = next,
        }
    }
    at
}

/// A unit as systemd reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnitInfo {
    /// `active`, `activating`, `inactive`, `failed`, ...
    pub active: String,
    /// Started at sign-in (`UnitFileState=enabled`).
    pub enabled: bool,
}

/// `systemctl --user show -p Id -p ActiveState -p UnitFileState U1 U2 ...`: one block per unit, blank lines between.
pub fn parse_unit_show(text: &str) -> BTreeMap<String, UnitInfo> {
    let mut out = BTreeMap::new();
    for block in text.split("\n\n") {
        let mut id = None;
        let mut info = UnitInfo::default();
        for (k, v) in block.lines().filter_map(|l| l.split_once('=')) {
            match k.trim() {
                "Id" => id = Some(v.trim().to_string()),
                "ActiveState" => info.active = v.trim().to_string(),
                "UnitFileState" => info.enabled = matches!(v.trim(), "enabled" | "enabled-runtime"),
                _ => {}
            }
        }
        if let Some(id) = id.filter(|i| !i.is_empty()) {
            out.insert(id, info);
        }
    }
    out
}

/// A drive's state from the folders that are [`mounted`], its unit (when known) and, for a remote, whether rclone has its token.
pub fn state_of(
    d: &Drive,
    mounts: &[PathBuf],
    unit: Option<&UnitInfo>,
    signed_in: Option<bool>,
    folder_there: &dyn Fn(&Path) -> bool,
) -> State {
    match &d.kind {
        Kind::Folder { path } => {
            if folder_there(path) {
                State::Ready
            } else {
                State::Missing
            }
        }
        Kind::Remote { mount, .. } => {
            if mounts.iter().any(|m| m == mount) {
                State::Mounted
            } else if unit.is_some_and(|u| matches!(u.active.as_str(), "activating" | "reloading")) {
                State::Starting
            } else if unit.is_some_and(|u| u.active == "failed") {
                State::Failed
            } else if signed_in == Some(false) {
                State::NotSignedIn
            } else {
                State::NotMounted
            }
        }
    }
}

/// The drives' units as systemd has them, asked in one `systemctl --user show` (empty when there are none or it cannot say).
pub fn units(sys: &dyn Sys, drives: &[Drive]) -> BTreeMap<String, UnitInfo> {
    let names: Vec<String> = drives.iter().filter_map(Drive::unit).collect();
    if names.is_empty() {
        return BTreeMap::new();
    }
    let mut args = vec!["--user", "show", "-p", "Id", "-p", "ActiveState", "-p", "UnitFileState"];
    args.extend(names.iter().map(String::as_str));
    sys.run("systemctl", &args).map(|t| parse_unit_show(&t)).unwrap_or_default()
}

// ------------------------------------------------------------------------------------------------ doing things

/// The commands the drives need, so the tests can stand in for them.
pub trait Sys {
    /// A program's standard output, when it ran and succeeded.
    fn run(&self, cmd: &str, args: &[&str]) -> Option<String>;
    /// A program run for its effect; Err carries what it said.
    fn act(&self, cmd: &str, args: &[&str]) -> Result<(), String>;
    /// /proc/self/mountinfo's text.
    fn mountinfo(&self) -> String;
    /// Where a program is on PATH.
    fn find(&self, program: &str) -> Option<PathBuf>;
}

/// The real system.
pub struct Real;

impl Sys for Real {
    fn run(&self, cmd: &str, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new(cmd).args(args).stdin(std::process::Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn act(&self, cmd: &str, args: &[&str]) -> Result<(), String> {
        match std::process::Command::new(cmd).args(args).stdin(std::process::Stdio::null()).output() {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => Err(format!("{cmd}: {e}")),
        }
    }

    fn mountinfo(&self) -> String {
        std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default()
    }

    fn find(&self, program: &str) -> Option<PathBuf> {
        let paths = std::env::var_os("PATH")?;
        std::env::split_paths(&paths).map(|d| d.join(program)).find(|p| p.is_file())
    }
}

/// The programs a mount unit runs, found on PATH (rclone must be there; fusermount3 is taken from /usr/bin when it is not).
fn programs(sys: &dyn Sys) -> Result<(PathBuf, PathBuf), String> {
    let rclone = sys.find("rclone").ok_or("rclone isn't installed")?;
    let fusermount = sys.find("fusermount3").unwrap_or_else(|| PathBuf::from("/usr/bin/fusermount3"));
    Ok((rclone, fusermount))
}

fn systemctl(sys: &dyn Sys, args: &[&str]) -> Result<(), String> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);
    sys.act("systemctl", &all)
}

/// Stops a unit. rclone may end with an error when it is told to, and a unit that failed is read as a drive that could not be mounted.
fn stop(sys: &dyn Sys, unit: &str) -> Result<(), String> {
    systemctl(sys, &["stop", unit])?;
    let _ = systemctl(sys, &["reset-failed", unit]);
    Ok(())
}

/// Mounts a remote: writes its unit (the first time), and starts it. Returns when systemd has started it (the mount itself
/// may take a few seconds more; the state says when it is there).
pub fn mount(sys: &dyn Sys, paths: &Paths, d: &Drive) -> Result<(), String> {
    let unit = d.unit().ok_or("A sync app's folder can't be connected")?;
    let (rclone, fusermount) = programs(sys)?;
    if write_unit(paths, d, &rclone, &fusermount)? {
        systemctl(sys, &["daemon-reload"])?;
    }
    // a mount that kept failing may have hit its retry limit: cleared, so this start is a fresh one
    let _ = systemctl(sys, &["reset-failed", &unit]);
    systemctl(sys, &["start", &unit]).map_err(|e| format!("Couldn't connect {}: {}", d.label(), why(paths, d).unwrap_or(e)))
}

/// Unmounts a remote (its unit stops; the files stay in the cloud and in rclone's cache).
pub fn unmount(sys: &dyn Sys, d: &Drive) -> Result<(), String> {
    let unit = d.unit().ok_or("A sync app's folder can't be connected")?;
    stop(sys, &unit).map_err(|e| format!("Couldn't disconnect {}: {e}", d.label()))
}

/// "Connect at sign-in": the unit is enabled (written first when needed) or disabled. It is not started or stopped by this.
pub fn set_at_login(sys: &dyn Sys, paths: &Paths, d: &Drive, on: bool) -> Result<(), String> {
    let unit = d.unit().ok_or("A sync app's folder can't be connected")?;
    if on {
        let (rclone, fusermount) = programs(sys)?;
        if write_unit(paths, d, &rclone, &fusermount)? {
            systemctl(sys, &["daemon-reload"])?;
        }
    }
    systemctl(sys, &[if on { "enable" } else { "disable" }, &unit])
}

/// Where files wait for a cloud, in the folder for programs' data: Minos sets them aside there, in a folder with the drive's name, and
/// Proton Drive's by themselves. (Those on another disk wait on that disk.)
pub const WAITING: &str = "minos/cloud-waiting";
pub const PROTON_WAITING: &str = "minos/proton-waiting";

/// Whether there are any, `data` being that folder: Minos makes a folder for each time that it sets files aside.
pub fn files_wait(data: &Path) -> bool {
    let folders = |p: PathBuf| {
        let all = std::fs::read_dir(p).into_iter().flatten().flatten();
        all.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path())
    };
    folders(data.join(WAITING)).flat_map(folders).chain(folders(data.join(PROTON_WAITING))).next().is_some()
}

/// What waits for a drive and is not in the cloud yet: how many files, and the folders they are moved to before the drive is removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub files: usize,
    pub to: Vec<PathBuf>,
}

/// Asks Minos, which looks after such files. None without it, and when it is too old to know: they stay where they are then.
pub fn not_in(sys: &dyn Sys, d: &Drive) -> Option<Left> {
    let said: serde_json::Value = serde_json::from_str(&sys.run("minos-cloud", &of_drive("not-in", d)?)?).ok()?;
    let to = said["to"].as_array()?.iter().filter_map(|to| Some(to.as_str()?.into())).collect();
    Some(Left { files: said["files"].as_u64()? as usize, to })
}

/// A command of minos-cloud for a remote.
fn of_drive<'a>(what: &'a str, d: &'a Drive) -> Option<[&'a str; 4]> {
    Some([what, &d.name, d.provider()?, d.path().to_str()?])
}

/// Has them moved there: rclone and Minos would send them into the next drive that gets this name.
fn move_out(sys: &dyn Sys, d: &Drive) -> Result<(), String> {
    let args = of_drive("move-out", d).ok_or("nothing waits for a folder")?;
    sys.act("minos-cloud", &args).map_err(|e| format!("Couldn't move the files that aren't in {} yet: {e}", d.label()))
}

/// Removes a drive from this computer: for a remote its unit is stopped, what is not in the cloud yet is moved out (and returned), its
/// unit is disabled and (when it is ours) deleted, its rclone remote is deleted and its empty mount folder removed; then it leaves the
/// list. Files in the cloud, and files in a folder, are never touched (an empty folder is removed with rmdir, which cannot remove
/// anything in it).
pub fn remove(sys: &dyn Sys, paths: &Paths, d: &Drive) -> Result<Option<Left>, String> {
    let mut left = None;
    if let Kind::Remote { mount, .. } = &d.kind {
        let unit = d.unit().unwrap_or_default();
        let _ = stop(sys, &unit);
        if !mounted(&sys.mountinfo(), [d]).is_empty() {
            return Err(format!("{} is still connected. An app may have a file open in it. Close it and try again", d.label()));
        }
        left = not_in(sys, d);
        if left.is_some() {
            move_out(sys, d)?;
        }
        let _ = systemctl(sys, &["disable", &unit]);
        if !d.is_proton() {
            let file = paths.units.join(&unit);
            if file.exists() {
                std::fs::remove_file(&file).map_err(|e| format!("Couldn't remove {}: {e}", file.display()))?;
                let _ = systemctl(sys, &["daemon-reload"]);
            }
        }
        let _turn = TURN.lock();
        sys.act("rclone", &["config", "delete", &d.name, "--ask-password=false"])
            .map_err(|e| format!("rclone couldn't remove {}: {e}", d.label()))?;
        let _ = std::fs::remove_dir(mount);
    }
    let _turn = TURN.lock();
    let mut list = load(paths);
    list.retain(|x| x.name != d.name);
    save(paths, &list).map_err(|e| format!("Couldn't save the list: {e}"))?;
    Ok(left.filter(|l| l.files > 0))
}

/// Adds a drive to the list (one with the same name is replaced). A remote gets a folder of its own, and nothing of an earlier one of its
/// name: what still waits for that is moved out first, and returned.
pub fn add(sys: &dyn Sys, paths: &Paths, d: Drive) -> Result<Option<Left>, String> {
    let _turn = TURN.lock();
    let mut left = None;
    if matches!(d.kind, Kind::Remote { .. }) {
        check_folder(sys, paths, &d)?;
        left = not_in(sys, &d).filter(|l| l.files > 0);
        if left.is_some() {
            move_out(sys, &d)?;
        }
    }
    let mut list = load(paths);
    list.retain(|x| x.name != d.name);
    list.push(d);
    save(paths, &list).map_err(|e| format!("Couldn't save the list: {e}"))?;
    Ok(left)
}

/// rclone's own sign-in for a new remote: `rclone config create NAME TYPE`, with `--all` (every question asked) for a provider
/// signed in to in a terminal.
pub fn sign_in_args(name: &str, p: &Provider) -> Vec<String> {
    let mut v: Vec<String> = ["config", "create", name, p.kind].map(String::from).to_vec();
    if p.sign_in == SignIn::Terminal {
        v.push("--all".into());
    }
    v
}

/// What a remote holds and, where its service says, can hold (`rclone about`, YGG-182).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub used: u64,
    pub total: Option<u64>,
}

/// `rclone about REMOTE: --json`: `used` (else total minus free), `total` where the service gives one. None when it says
/// nothing usable (a backend without quotas answers `{}`).
pub fn parse_about(json: &str) -> Option<Usage> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let n = |k: &str| v.get(k).and_then(|x| x.as_u64());
    let total = n("total").filter(|t| *t > 0);
    let used = n("used").or_else(|| Some(total? - n("free")?.min(total?)))?;
    Some(Usage { used, total })
}

/// Asks rclone what a remote holds: it goes to the service, so it is for a thread of its own, never a frame. A name that
/// could be read as an option is not asked.
pub fn about(sys: &dyn Sys, name: &str) -> Option<Usage> {
    if name.is_empty() || name.starts_with('-') {
        return None;
    }
    sys.run("rclone", &["about", &format!("{name}:"), "--json", "--ask-password=false"]).and_then(|t| parse_about(&t))
}

/// Terminals a terminal sign-in can run in: (program, the arguments before the command). `$TERMINAL` first when it is one.
const TERMINALS: [(&str, &[&str]); 7] = [
    ("ghostty", &["-e"]),
    ("foot", &[]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("konsole", &["-e"]),
    ("gnome-terminal", &["--"]),
    ("xterm", &["-e"]),
];

/// The command line that runs `argv` in a terminal window, which stays open afterwards so its last words can be read. Every word
/// of `argv` is an argument to sh, never script text.
pub fn in_terminal(argv: &[String], terminal_env: Option<&str>, installed: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    let preferred = terminal_env.and_then(|t| TERMINALS.iter().find(|(n, _)| *n == t)).filter(|(n, _)| installed(n));
    let (term, before) = preferred.or_else(|| TERMINALS.iter().find(|(n, _)| installed(n)))?;
    let mut cmd: Vec<String> = std::iter::once(term.to_string()).chain(before.iter().map(|s| s.to_string())).collect();
    cmd.extend(
        ["sh", "-c", "\"$@\"; code=$?; echo; echo \"Finished (exit code $code). Press Enter to close.\"; read -r _", "sh"]
            .map(String::from),
    );
    cmd.extend(argv.iter().cloned());
    Some(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A stand-in system: answers from a table, records every command, starts nothing.
    #[derive(Default)]
    struct Fake {
        answers: BTreeMap<String, String>,
        fail: Vec<String>,
        mountinfo: String,
        log: RefCell<Vec<String>>,
        no_rclone: bool,
    }

    impl Sys for Fake {
        fn run(&self, cmd: &str, args: &[&str]) -> Option<String> {
            let line = format!("{cmd} {}", args.join(" "));
            self.log.borrow_mut().push(line.clone());
            self.answers.get(&line).cloned()
        }
        fn act(&self, cmd: &str, args: &[&str]) -> Result<(), String> {
            let line = format!("{cmd} {}", args.join(" "));
            self.log.borrow_mut().push(line.clone());
            if self.fail.contains(&line) {
                Err("refused".into())
            } else {
                Ok(())
            }
        }
        fn mountinfo(&self) -> String {
            self.mountinfo.clone()
        }
        fn find(&self, program: &str) -> Option<PathBuf> {
            (program != "rclone" || !self.no_rclone).then(|| PathBuf::from(format!("/usr/bin/{program}")))
        }
    }

    /// A temporary home with its own config folders (never the real ones).
    fn temp_paths(tag: &str) -> Paths {
        let root = std::env::temp_dir().join(format!("ygg-clouddrives-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Paths {
            list: root.join("config/yggdrasil").join(LIST_FILE),
            units: root.join("config/systemd/user"),
            home: root.join("home"),
            run: root.join("run"),
        }
    }

    fn gdrive(home: &Path) -> Drive {
        Drive { name: "GoogleDrive".into(), kind: Kind::Remote { provider: "drive".into(), mount: default_mount(home, "GoogleDrive") } }
    }

    #[test]
    fn the_list_is_read_back_as_written_and_bad_entries_are_left_out() {
        let home = Path::new("/home/me");
        let drives = vec![
            gdrive(home),
            Drive { name: "Nextcloud".into(), kind: Kind::Folder { path: home.join("Nextcloud") } },
            Drive { name: "My Box".into(), kind: Kind::Folder { path: home.join("Box Sync") } },
        ];
        assert_eq!(parse_list(&write_list(&drives)), drives);
        let messy = "[remote ok]\ntype = dropbox\nmount = /home/me/Cloud/ok\nextra = 1\n\
                     [remote bad name]\ntype = drive\nmount = /home/me/x\n\
                     [remote rel]\ntype = drive\nmount = Cloud/rel\n\
                     [remote up]\ntype = drive\nmount = /home/me/../etc\n\
                     [remote notype]\nmount = /home/me/Cloud/n\n\
                     [remote ok]\ntype = box\nmount = /home/me/Cloud/again\n\
                     [something else]\nkey = value\n\
                     [folder q]\npath = /home/me/\"quoted\"\n";
        let got = parse_list(messy);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].provider(), Some("dropbox"));
        assert!(parse_list("").is_empty());
    }

    #[test]
    fn names_and_paths_that_may_be_used() {
        assert!(valid_name("GoogleDrive") && valid_name("work-2") && valid_name("a_b"));
        for bad in ["", "-x", "_x", "has space", "dot.name", "slash/x", "ünï", &"x".repeat(33)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        // rclone takes no name with a dash at its end. One that is in the list already stays there
        assert!(["work-2", "a--b", "a_"].iter().all(|n| valid_new_name(n)) && !valid_new_name("work-") && valid_name("work-"));
        assert!(valid_path(Path::new("/home/me/Cloud/My Drive")));
        for bad in ["relative", "/", "/home/me/../x", "/home/\"q\"", "/home/back\\slash", "/home/new\nline"] {
            assert!(!valid_path(Path::new(bad)), "{bad:?}");
        }
        let p = provider("drive").unwrap();
        assert_eq!(default_name(p, &[]), "GoogleDrive");
        assert_eq!(default_name(p, &["googledrive".into(), "GoogleDrive2".into()]), "GoogleDrive3");
        // a person reads the names it makes of Google Drive's with spaces, and no other one
        let shown = |name: &str, provider: &str| {
            let kind = Kind::Remote { provider: provider.into(), mount: "/home/me/x".into() };
            Drive { name: name.into(), kind }.label().to_string()
        };
        assert_eq!(["GoogleDrive", "GoogleDrive2", "Work"].map(|n| shown(n, "drive")), ["Google Drive", "Google Drive 2", "Work"]);
        assert_eq!(shown("GoogleDrive", "dropbox"), "GoogleDrive");
        assert_eq!(provider_label("onedrive"), "OneDrive");
        assert_eq!(provider_label("sftp"), "sftp");
    }

    #[test]
    fn rclone_config_dump_gives_names_types_and_whether_signed_in() {
        let json = r#"{
            "work": {"type": "onedrive", "token": "{\"access_token\":\"made-up\"}", "drive_type": "business"},
            "half": {"type": "drive", "scope": "drive"},
            "proton": {"type": "protondrive", "username": "someone"},
            "nas": {"type": "webdav", "url": "https://example.org/dav", "vendor": "nextcloud"},
            "broken": {"no_type": true}
        }"#;
        let r = parse_config_dump(json).unwrap();
        let names: Vec<&str> = r.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["half", "nas", "proton", "work"], "sorted, the one without a type left out");
        assert!(!r[0].signed_in, "a browser sign-in with no token was not finished");
        assert!(r[1].signed_in && r[2].signed_in && r[3].signed_in);
        assert_eq!(r[3].provider, "onedrive");
        assert!(parse_config_dump("[]").is_err());
        assert!(parse_config_dump("not json").is_err());
        assert_eq!(parse_config_dump("{}").unwrap(), vec![]);
    }

    #[test]
    fn rclone_listremotes_short_and_long() {
        let short = parse_listremotes("proton:\nwork:\n\n");
        assert_eq!(short.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["proton", "work"]);
        assert_eq!(short[0].provider, "");
        let long = parse_listremotes("GoogleDrive: drive\nnas:         webdav\nnonsense line\n");
        assert_eq!(long.len(), 2);
        assert_eq!((long[1].name.as_str(), long[1].provider.as_str()), ("nas", "webdav"));
    }

    #[test]
    fn remotes_fall_back_to_listremotes_when_the_dump_cannot_be_read() {
        let mut f = Fake::default();
        f.answers.insert("rclone config dump --ask-password=false".into(), r#"{"a":{"type":"box","token":"t"}}"#.into());
        assert_eq!(remotes(&f).unwrap(), vec![Remote { name: "a".into(), provider: "box".into(), signed_in: true }]);
        let mut f = Fake::default();
        f.answers.insert("rclone listremotes --long --ask-password=false".into(), "b: s3\n".into());
        assert_eq!(remotes(&f).unwrap()[0].provider, "s3");
        assert!(remotes(&Fake::default()).is_err());
    }

    #[test]
    fn proton_drive_is_shown_first_when_rclone_has_its_remote() {
        let home = Path::new("/home/me");
        let list = vec![gdrive(home)];
        let proton = Remote { name: PROTON_REMOTE.into(), provider: PROTON_TYPE.into(), signed_in: true };
        let all = with_proton(&list, &[proton], home);
        assert_eq!(all.len(), 2);
        assert!(all[0].is_proton());
        assert_eq!(all[0].unit().as_deref(), Some(PROTON_UNIT));
        assert_eq!(all[0].path(), home.join("ProtonDrive"));
        assert_eq!(all[0].label(), "Proton Drive");
        assert_eq!(all[1].label(), "Google Drive");
        assert_eq!(with_proton(&list, &[], home), list);
        let other_proton = Remote { name: PROTON_REMOTE.into(), provider: "drive".into(), signed_in: true };
        assert_eq!(with_proton(&list, &[other_proton], home).len(), 1, "a remote called proton of another type is not Proton Drive");
    }

    #[test]
    fn the_mount_unit_runs_rclone_mount_with_the_full_cache() {
        let t = unit_text(
            "GoogleDrive",
            Path::new("/home/me/Cloud/Google Drive"),
            Path::new("/usr/bin/rclone"),
            Path::new("/usr/bin/fusermount3"),
        )
        .unwrap();
        assert!(t.contains(
            "ExecStart=\"/usr/bin/rclone\" mount GoogleDrive: \"/home/me/Cloud/Google Drive\" --vfs-cache-mode full --dir-cache-time 5m\n"
        ));
        assert!(t.contains("ExecStartPre=/usr/bin/mkdir -p \"/home/me/Cloud/Google Drive\"\n"));
        assert!(t.contains("ExecStop=\"/usr/bin/fusermount3\" -u \"/home/me/Cloud/Google Drive\"\n"));
        assert!(t.contains("Type=notify\n") && t.contains("Restart=on-failure\n") && t.contains("WantedBy=default.target\n"));
        // systemd's specifiers and variables in a folder's name stay as they are
        let odd = unit_text("x", Path::new("/home/me/100%$HOME"), Path::new("/usr/bin/rclone"), Path::new("/usr/bin/fusermount3")).unwrap();
        assert!(odd.contains("\"/home/me/100%%$$HOME\""));
        assert!(unit_text("bad name", Path::new("/home/me/x"), Path::new("/usr/bin/rclone"), Path::new("/f")).is_none());
        assert!(unit_text("x", Path::new("rel"), Path::new("/usr/bin/rclone"), Path::new("/f")).is_none());
    }

    /// One that somebody wrote or changed by hand may mount something else, or be there to read only.
    #[test]
    fn the_unit_is_known_as_the_one_written_here() {
        let paths = temp_paths("own");
        let d = gdrive(&paths.home);
        assert!(!own_unit(&paths, &d), "there is none");
        write_unit(&paths, &d, Path::new("/opt/rclone"), Path::new("/usr/bin/fusermount3")).unwrap();
        assert!(own_unit(&paths, &d));
        let file = paths.units.join(unit_name(&d.name));
        let text = std::fs::read_to_string(&file).unwrap();
        for (from, to) in
            [("mount GoogleDrive:", "mount other:"), ("Cloud/GoogleDrive\" --vfs", "Cloud/Other\" --vfs"), (" 5m\n", " 5m --read-only\n")]
        {
            std::fs::write(&file, text.replace(from, to)).unwrap();
            assert!(text.contains(from) && !own_unit(&paths, &d), "{to}");
        }
        std::fs::write(&file, &text).unwrap();
        let elsewhere = Drive { kind: Kind::Remote { provider: "drive".into(), mount: paths.home.join("elsewhere") }, ..d.clone() };
        assert!(!own_unit(&paths, &elsewhere), "the list has another folder");
        // what `systemctl --user edit` leaves beside it, for this one or for all whose names begin like it
        let dashes = Drive { name: "a-b".into(), ..d.clone() };
        write_unit(&paths, &dashes, Path::new("/usr/bin/rclone"), Path::new("/usr/bin/fusermount3")).unwrap();
        for (d, stem) in
            [(&d, "yggdrasil-cloud-GoogleDrive"), (&dashes, "yggdrasil-cloud-a-"), (&dashes, "yggdrasil-cloud-"), (&d, "yggdrasil-")]
        {
            let beside = paths.units.join(format!("{stem}.service.d"));
            std::fs::create_dir_all(&beside).unwrap();
            std::fs::write(beside.join("override.conf~"), "").unwrap();
            assert!(own_unit(&paths, d), "nothing is changed by that: {stem}");
            std::fs::write(beside.join("override.conf"), "[Service]\nEnvironment=RCLONE_READ_ONLY=true\n").unwrap();
            assert!(!own_unit(&paths, d), "{stem}");
            std::fs::remove_dir_all(beside).unwrap();
        }
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    /// Settings does several things at once, each in a thread of its own.
    #[test]
    fn of_several_changes_at_once_none_undoes_another() {
        let paths = temp_paths("at-once");
        let drive =
            |name: String, folder: &str| Drive { name, kind: Kind::Remote { provider: "drive".into(), mount: paths.home.join(folder) } };
        let old: Vec<Drive> = (0..12).map(|i| drive(format!("old{i}"), &format!("old{i}"))).collect();
        save(&paths, &old).unwrap();
        let new = |i: usize, folder: &str| add(&Fake::default(), &paths, drive(format!("{folder}-{i}"), folder));
        std::thread::scope(|s| {
            for (i, old) in old.iter().enumerate() {
                s.spawn(|| remove(&Fake::default(), &paths, old).unwrap());
                s.spawn(move || new(i, &format!("new{i}")).unwrap());
            }
        });
        let mut now: Vec<String> = load(&paths).into_iter().map(|d| d.name).collect();
        now.sort_by_key(|n| n.split_once('-').and_then(|(_, i)| i.parse::<usize>().ok()));
        assert_eq!(now, (0..12).map(|i| format!("new{i}-{i}")).collect::<Vec<_>>());
        // and of several that want one folder one gets it
        let got = std::thread::scope(|s| {
            let all: Vec<_> = (0..12).map(|i| s.spawn(move || new(i, "same").is_ok())).collect();
            all.into_iter().filter_map(|t| t.join().ok()).filter(|ok| *ok).count()
        });
        assert_eq!(got, 1);
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    #[test]
    fn a_new_drive_gets_a_folder_that_is_empty_and_only_its_own() {
        let (paths, f) = (temp_paths("free"), Fake::default());
        let at = |name: &str, folder: &str| Drive {
            name: name.into(),
            kind: Kind::Remote { provider: "drive".into(), mount: paths.home.join(folder) },
        };
        let sync = Drive { name: "Nextcloud".into(), kind: Kind::Folder { path: paths.home.join("Nextcloud") } };
        let drives = [at("work", "Cloud/work"), sync];
        save(&paths, &drives).unwrap();
        std::fs::create_dir_all(paths.home.join("Cloud/work")).unwrap();
        std::fs::create_dir_all(paths.home.join("Empty")).unwrap();
        std::fs::create_dir_all(paths.home.join("Stuff/of mine")).unwrap();
        std::fs::write(paths.home.join("file"), "").unwrap();
        std::os::unix::fs::symlink(paths.home.join("Cloud"), paths.home.join("link")).unwrap();
        for free in ["Cloud/new", "Empty", "not there/yet", "Cloud/work2"] {
            assert_eq!(check_folder(&f, &paths, &at("new", free)), Ok(()), "{free}");
        }
        for (folder, why) in [
            ("Stuff", "isn't empty"),
            ("file", "That's a file"),
            ("Cloud/work", "work"),
            ("Cloud/work/in it", "work"),
            ("Cloud", "work"),
            ("link/work", "work"),
            ("link/work/new", "work"),
            ("Nextcloud/new", "Nextcloud"),
            // also before it is added
            ("ProtonDrive/new", "Proton Drive"),
        ] {
            let said = check_folder(&f, &paths, &at("new", folder)).unwrap_err();
            assert!(said.contains(why), "{folder}: {said}");
        }
        // the same drive once more is no other one
        assert_eq!(clash("", &drives, &at("work", "Cloud/work")), None);
        assert_eq!(clash("", &drives, &at("other", "Cloud/work")).map(|d| &*d.name), Some("work"));
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    /// A share that is away, or a drive whose rclone hangs, would hold up all the other drives.
    #[test]
    fn what_is_mounted_elsewhere_is_not_asked_whether_it_clashes() {
        let paths = temp_paths("away");
        let mine = gdrive(&paths.home);
        let other = Drive { name: "Nextcloud".into(), kind: Kind::Folder { path: paths.home.join("share/files") } };
        // when it is asked, it leads into my folder
        std::fs::create_dir_all(mine.path()).unwrap();
        std::fs::create_dir(paths.home.join("share")).unwrap();
        std::os::unix::fs::symlink(mine.path(), other.path()).unwrap();
        let table = |p: &Path| format!("60 29 0:55 / {} rw - nfs4 nas:/files rw\n", p.display());
        let drives = [other.clone()];
        assert_eq!(clash("", &drives, &mine), Some(&other));
        assert_eq!(clash(&table(&paths.home.join("share")), &drives, &mine), None);
        // my own folder is on it: then it has to answer anyway
        assert_eq!(clash(&table(&paths.home), &drives, &mine), Some(&other));
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    #[test]
    fn why_a_drive_stays_off_is_read_where_the_step_before_the_mount_left_it() {
        let paths = temp_paths("why");
        let d = gdrive(&paths.home);
        assert_eq!(why(&paths, &d), None);
        std::fs::create_dir_all(&paths.run).unwrap();
        std::fs::write(paths.run.join("yggdrasil-cloud-GoogleDrive.why"), "The folder is not empty.\n").unwrap();
        assert_eq!(why(&paths, &d).as_deref(), Some("The folder is not empty."));
        // who presses Connect reads that, and not what systemd says
        let f = Fake { fail: vec!["systemctl --user start yggdrasil-cloud-GoogleDrive.service".into()], ..Default::default() };
        assert_eq!(mount(&f, &paths, &d), Err("Couldn't connect Google Drive: The folder is not empty.".into()));
        std::fs::remove_file(paths.run.join("yggdrasil-cloud-GoogleDrive.why")).unwrap();
        assert_eq!(mount(&f, &paths, &d), Err("Couldn't connect Google Drive: refused".into()));
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    #[test]
    fn state_comes_from_the_mounts_the_unit_and_the_token() {
        let home = Path::new("/home/me");
        let d = gdrive(home);
        let mi = "36 35 98:0 / /mnt1 rw - ext4 /dev/x rw\n\
                  99 30 0:77 / /home/me/Cloud/GoogleDrive rw,nosuid - fuse.rclone GoogleDrive: rw\n\
                  100 30 0:78 / /home/me/My\\040Files rw - fuse.rclone x: rw\n";
        let mounts = mount_points(mi);
        assert!(mounts.contains(&PathBuf::from("/home/me/My Files")), "escaped spaces read back");
        let no = |_: &Path| false;
        assert_eq!(state_of(&d, &mounts, None, Some(true), &no), State::Mounted);
        let failed = UnitInfo { active: "failed".into(), enabled: false };
        let starting = UnitInfo { active: "activating".into(), enabled: true };
        assert_eq!(state_of(&d, &[], Some(&failed), Some(true), &no), State::Failed);
        assert_eq!(state_of(&d, &[], Some(&starting), Some(true), &no), State::Starting);
        assert_eq!(State::Starting.label(), "Connecting…");
        assert_eq!(state_of(&d, &[], None, Some(false), &no), State::NotSignedIn);
        assert_eq!(state_of(&d, &[], None, None, &no), State::NotMounted);
        let f = Drive { name: "Nextcloud".into(), kind: Kind::Folder { path: home.join("Nextcloud") } };
        assert_eq!(state_of(&f, &[], None, None, &|_| true), State::Ready);
        assert_eq!(state_of(&f, &[], None, None, &no), State::Missing);
        assert!(State::Mounted.usable() && State::Ready.usable() && !State::NotMounted.usable());
    }

    /// The mount table has the folder behind the link.
    #[test]
    fn a_drive_whose_folder_is_reached_by_a_link_is_mounted_too() {
        let paths = temp_paths("link");
        let disk = paths.home.join("disk");
        std::fs::create_dir_all(disk.join("clouds")).unwrap();
        std::os::unix::fs::symlink("disk/clouds", paths.home.join("Cloud")).unwrap();
        let other = Drive { name: "work".into(), kind: Kind::Remote { provider: "drive".into(), mount: paths.home.join("work") } };
        std::os::unix::fs::symlink(disk.join("clouds/../GoogleDrive"), other.path()).unwrap();
        let drives = [gdrive(&paths.home), other];
        let line = |p: &Path| format!("60 29 0:55 / {} rw - fuse.rclone x: rw\n", p.display());
        assert_eq!(mounted(&line(&disk.join("clouds")), &drives), Vec::<PathBuf>::new(), "another drive is above it");
        assert_eq!(mounted(&line(&disk.join("clouds/GoogleDrive")), &drives), [drives[0].path()]);
        assert_eq!(mounted(&(line(&disk) + &line(&disk.join("GoogleDrive"))), &drives), [drives[1].path()]);
        // a link in a circle leads nowhere
        std::os::unix::fs::symlink("round", paths.home.join("round")).unwrap();
        let round = Drive { name: "r".into(), kind: Kind::Folder { path: paths.home.join("round") } };
        assert!(mounted(&line(&disk), [&round]).is_empty());

        // one that is still mounted keeps its remote and its unit
        let f = Fake { mountinfo: line(&disk.join("clouds/GoogleDrive")), ..Default::default() };
        assert!(remove(&f, &paths, &drives[0]).unwrap_err().contains("still connected"));
        assert!(f.log.borrow().iter().all(|l| !l.starts_with("rclone")), "{:?}", f.log);
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    #[test]
    fn systemctl_show_is_read_per_unit() {
        let text = "Id=yggdrasil-cloud-GoogleDrive.service\nActiveState=active\nUnitFileState=enabled\n\n\
                    Id=proton-drive.service\nActiveState=failed\nUnitFileState=disabled\n\n\
                    Id=missing.service\nActiveState=inactive\nUnitFileState=\n";
        let u = parse_unit_show(text);
        assert_eq!(u.len(), 3);
        assert!(u["yggdrasil-cloud-GoogleDrive.service"].enabled);
        assert_eq!(u["proton-drive.service"].active, "failed");
        assert!(!u["missing.service"].enabled);
        let mut f = Fake::default();
        let home = Path::new("/home/me");
        let drives = vec![gdrive(home), Drive { name: "n".into(), kind: Kind::Folder { path: home.join("n") } }];
        f.answers
            .insert("systemctl --user show -p Id -p ActiveState -p UnitFileState yggdrasil-cloud-GoogleDrive.service".into(), text.into());
        assert_eq!(units(&f, &drives).len(), 3, "one systemctl for every unit, none for a folder");
        assert!(units(&f, &drives[1..]).is_empty());
    }

    #[test]
    fn mounting_writes_the_unit_once_and_starts_it() {
        let paths = temp_paths("mount");
        let d = gdrive(&paths.home);
        let f = Fake::default();
        mount(&f, &paths, &d).unwrap();
        let file = paths.units.join("yggdrasil-cloud-GoogleDrive.service");
        assert!(std::fs::read_to_string(&file).unwrap().contains("mount GoogleDrive:"));
        assert_eq!(
            *f.log.borrow(),
            [
                "systemctl --user daemon-reload",
                "systemctl --user reset-failed yggdrasil-cloud-GoogleDrive.service",
                "systemctl --user start yggdrasil-cloud-GoogleDrive.service"
            ]
        );
        f.log.borrow_mut().clear();
        mount(&f, &paths, &d).unwrap();
        assert!(!f.log.borrow().iter().any(|l| l.contains("daemon-reload")), "the same unit is not written or reloaded again");
        f.log.borrow_mut().clear();
        unmount(&f, &d).unwrap();
        // rclone that ends with an error when it is told to stop is no drive that could not be mounted
        let stopped = ["stop", "reset-failed"].map(|what| format!("systemctl --user {what} yggdrasil-cloud-GoogleDrive.service"));
        assert_eq!(*f.log.borrow(), stopped);
        // Proton Drive's unit ships with Minos: never written
        let p = proton_drive(&paths.home);
        mount(&f, &paths, &p).unwrap();
        assert!(!paths.units.join(PROTON_UNIT).exists());
        assert_eq!(f.log.borrow().last().unwrap(), "systemctl --user start proton-drive.service");
        // without rclone nothing is written or started
        let none = Fake { no_rclone: true, ..Default::default() };
        let other = Drive { name: "Other".into(), kind: Kind::Remote { provider: "box".into(), mount: paths.home.join("Cloud/Other") } };
        assert!(mount(&none, &paths, &other).is_err());
        assert!(none.log.borrow().is_empty() && !paths.units.join(unit_name("Other")).exists());
        let _ = std::fs::remove_dir_all(paths.list.ancestors().nth(3).unwrap());
    }

    #[test]
    fn mount_at_sign_in_enables_or_disables_without_starting() {
        let paths = temp_paths("login");
        let d = gdrive(&paths.home);
        let f = Fake::default();
        set_at_login(&f, &paths, &d, true).unwrap();
        assert!(paths.units.join(unit_name("GoogleDrive")).exists());
        assert_eq!(f.log.borrow().last().unwrap(), "systemctl --user enable yggdrasil-cloud-GoogleDrive.service");
        set_at_login(&f, &paths, &d, false).unwrap();
        assert_eq!(f.log.borrow().last().unwrap(), "systemctl --user disable yggdrasil-cloud-GoogleDrive.service");
        assert!(!f.log.borrow().iter().any(|l| l.contains(" start ")));
        let _ = std::fs::remove_dir_all(paths.list.ancestors().nth(3).unwrap());
    }

    #[test]
    fn removing_forgets_the_remote_and_the_unit_but_never_a_file() {
        let paths = temp_paths("remove");
        let d = gdrive(&paths.home);
        let keep = Drive { name: "Nextcloud".into(), kind: Kind::Folder { path: paths.home.join("Nextcloud") } };
        let f = Fake::default();
        add(&f, &paths, d.clone()).unwrap();
        add(&f, &paths, keep.clone()).unwrap();
        mount(&f, &paths, &d).unwrap();
        // a file left in the mount folder (it is not mounted: something written there by hand) stays, and so does the folder
        std::fs::create_dir_all(d.path()).unwrap();
        std::fs::write(d.path().join("mine.txt"), "keep me").unwrap();
        f.log.borrow_mut().clear();
        // (no Minos, or one that is older than its "not-in")
        assert_eq!(remove(&f, &paths, &d), Ok(None));
        assert_eq!(
            *f.log.borrow(),
            [
                "systemctl --user stop yggdrasil-cloud-GoogleDrive.service",
                "systemctl --user reset-failed yggdrasil-cloud-GoogleDrive.service",
                &format!("minos-cloud not-in GoogleDrive drive {}", d.path().display()),
                "systemctl --user disable yggdrasil-cloud-GoogleDrive.service",
                "systemctl --user daemon-reload",
                "rclone config delete GoogleDrive --ask-password=false"
            ]
        );
        assert!(!paths.units.join(unit_name("GoogleDrive")).exists());
        assert_eq!(std::fs::read_to_string(d.path().join("mine.txt")).unwrap(), "keep me");
        assert_eq!(load(&paths), vec![keep.clone()]);
        // a folder drive only leaves the list: its folder and files stay
        std::fs::create_dir_all(keep.path()).unwrap();
        remove(&f, &paths, &keep).unwrap();
        assert!(keep.path().is_dir() && load(&paths).is_empty());
        // still mounted (busy): the remote is kept, and it says why
        std::fs::remove_file(d.path().join("mine.txt")).unwrap();
        add(&f, &paths, d.clone()).unwrap();
        let busy =
            Fake { mountinfo: format!("99 30 0:77 / {} rw - fuse.rclone GoogleDrive: rw\n", d.path().display()), ..Default::default() };
        assert!(remove(&busy, &paths, &d).unwrap_err().contains("still connected"));
        assert!(!busy.log.borrow().iter().any(|l| l.starts_with("rclone")));
        assert_eq!(load(&paths).len(), 1);
        let _ = std::fs::remove_dir_all(paths.list.ancestors().nth(3).unwrap());
    }

    /// A system where this many files wait for the drive.
    fn waiting(d: &Drive, files: usize) -> Fake {
        let mut f = Fake::default();
        let what = format!("minos-cloud not-in {} {} {}", d.name, d.provider().unwrap(), d.path().display());
        f.answers.insert(what, format!(r#"{{"files":{files},"to":["/home/me/Cloud/GoogleDrive (not uploaded)"]}}"#));
        f
    }

    /// rclone, and Minos, would send it into the next drive of that name.
    #[test]
    fn what_is_not_in_the_cloud_is_moved_out_before_a_drive_is_removed() {
        let paths = temp_paths("out");
        let d = gdrive(&paths.home);
        let mut f = waiting(&d, 3);
        let left = Left { files: 3, to: vec!["/home/me/Cloud/GoogleDrive (not uploaded)".into()] };
        assert_eq!(not_in(&f, &d), Some(left.clone()));
        save(&paths, std::slice::from_ref(&d)).unwrap();
        mount(&f, &paths, &d).unwrap();
        let move_out = format!("minos-cloud move-out GoogleDrive drive {}", d.path().display());
        // it does not work: the drive stays as it is, only off
        f.fail.push(move_out.clone());
        f.log.borrow_mut().clear();
        assert_eq!(remove(&f, &paths, &d), Err("Couldn't move the files that aren't in Google Drive yet: refused".into()));
        assert_eq!(f.log.borrow().len(), 4, "{:?}", f.log);
        assert_eq!((load(&paths), own_unit(&paths, &d)), (vec![d.clone()], true));
        f.fail.clear();
        f.log.borrow_mut().clear();
        assert_eq!(remove(&f, &paths, &d), Ok(Some(left)));
        assert_eq!(
            *f.log.borrow(),
            [
                "systemctl --user stop yggdrasil-cloud-GoogleDrive.service",
                "systemctl --user reset-failed yggdrasil-cloud-GoogleDrive.service",
                &format!("minos-cloud not-in GoogleDrive drive {}", d.path().display()),
                &move_out,
                "systemctl --user disable yggdrasil-cloud-GoogleDrive.service",
                "systemctl --user daemon-reload",
                "rclone config delete GoogleDrive --ask-password=false"
            ]
        );
        assert!(load(&paths).is_empty());
        // Proton Drive goes the same way, and its unit stays
        let p = proton_drive(&paths.home);
        let f = waiting(&p, 1);
        assert_eq!(remove(&f, &paths, &p).unwrap().unwrap().files, 1);
        assert_eq!(f.log.borrow()[3], format!("minos-cloud move-out proton protondrive {}/ProtonDrive", paths.home.display()));
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    #[test]
    fn a_new_drive_gets_nothing_that_waits_for_an_earlier_one_of_its_name() {
        let paths = temp_paths("anew");
        let d = gdrive(&paths.home);
        let none = waiting(&d, 0);
        assert_eq!(add(&none, &paths, d.clone()), Ok(None));
        assert_eq!((none.log.borrow().len(), load(&paths)), (1, vec![d.clone()]));
        save(&paths, &[]).unwrap();
        let mut f = waiting(&d, 2);
        f.fail.push(format!("minos-cloud move-out GoogleDrive drive {}", d.path().display()));
        assert_eq!(add(&f, &paths, d.clone()), Err("Couldn't move the files that aren't in Google Drive yet: refused".into()));
        assert!(load(&paths).is_empty());
        f.fail.clear();
        assert_eq!(add(&f, &paths, d.clone()).unwrap().unwrap().files, 2);
        assert_eq!(f.log.borrow().last().unwrap(), &format!("minos-cloud move-out GoogleDrive drive {}", d.path().display()));
        assert_eq!(load(&paths), vec![d.clone()]);
        // what a person has in a folder is for no cloud
        save(&paths, &[]).unwrap();
        std::fs::create_dir_all(d.path()).unwrap();
        std::fs::write(d.path().join("mine.txt"), "mine").unwrap();
        let f = waiting(&d, 2);
        assert!(add(&f, &paths, d.clone()).unwrap_err().contains("isn't empty"));
        assert!(f.log.borrow().is_empty() && load(&paths).is_empty());
        // and a sync app's folder is never empty
        let sync = Drive { name: "Nextcloud".into(), kind: Kind::Folder { path: d.path().into() } };
        assert_eq!(add(&f, &paths, sync), Ok(None));
        assert!(f.log.borrow().is_empty());
        let _ = std::fs::remove_dir_all(paths.home.parent().unwrap());
    }

    #[test]
    fn sign_in_is_rclones_own_and_the_terminal_keeps_words_as_arguments() {
        let drive = provider("drive").unwrap();
        assert_eq!(sign_in_args("GoogleDrive", drive), ["config", "create", "GoogleDrive", "drive"]);
        let s3 = provider("s3").unwrap();
        assert_eq!(sign_in_args("S3", s3), ["config", "create", "S3", "s3", "--all"]);
        let argv: Vec<String> = ["rclone", "config", "create", "x; rm -rf ~", "s3", "--all"].map(String::from).to_vec();
        let only = |names: &'static [&'static str]| move |p: &str| names.contains(&p);
        let c = in_terminal(&argv, None, &only(&["xterm", "foot"])).unwrap();
        assert_eq!(&c[..3], ["foot", "sh", "-c"]);
        assert_eq!(&c[c.len() - 6..], argv.as_slice(), "the words follow the script as its arguments");
        assert!(!c[3].contains("rm -rf"));
        assert_eq!(in_terminal(&argv, Some("xterm"), &only(&["xterm", "foot"])).unwrap()[..2], ["xterm", "-e"]);
        assert!(in_terminal(&argv, None, &only(&[])).is_none());
    }

    /// YGG-182: what rclone about answers, read; a backend without quotas says nothing.
    #[test]
    fn a_remotes_usage_is_read_from_rclone_about() {
        assert_eq!(
            parse_about(r#"{"total":16106127360,"used":5368709120,"trashed":0,"other":0,"free":10737418240}"#),
            Some(Usage { used: 5_368_709_120, total: Some(16_106_127_360) })
        );
        assert_eq!(parse_about(r#"{"total":100,"free":30}"#), Some(Usage { used: 70, total: Some(100) }), "used from total and free");
        assert_eq!(parse_about(r#"{"used":42}"#), Some(Usage { used: 42, total: None }), "no quota");
        assert_eq!(parse_about("{}"), None);
        assert_eq!(parse_about("not json"), None);
        let fake = Fake {
            answers: [("rclone about GoogleDrive: --json --ask-password=false".to_string(), r#"{"used":7,"total":9}"#.to_string())].into(),
            ..Default::default()
        };
        assert_eq!(about(&fake, "GoogleDrive"), Some(Usage { used: 7, total: Some(9) }));
        assert_eq!(about(&fake, "-x"), None, "never an option");
    }
}
