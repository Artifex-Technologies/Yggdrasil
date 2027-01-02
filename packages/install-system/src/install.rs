//! The install, step by step as the script took it: the same programs with the same arguments in the same order, the same
//! STEP/INFO/WARN lines, and the same files written into the new system.

use std::collections::HashSet;

use crate::catalog::{self, texts};
use crate::conf::{Loader, Os, GIB};
use crate::disks::{arg, disk_of, free_space, get, index, iterate, number_of, part, to_int, Disk};
use crate::failure;
use crate::plan::{on_disks, BOOT_ROLE, ESP_ROLE, MIB};
use crate::progress::{Progress, QUIET_MS};
use crate::py::{self, read_text, tail_chars, write_text, Fail, R};
use crate::pyjson::{dict, loads, s, Int, Py, OTHER_NESTING};
use crate::secure_boot::{self, Decision};
use crate::sys::{Job, Output, System};
use crate::timing::{self, Timing};
use yggdrasil_conf::account_number::{self, Before};
use yggdrasil_conf::account_record::Ever;
use yggdrasil_conf::needs::Need;

/// Steps 1 to 7 need only what the pages up to the Disk page chose, so a two-part plan runs them while the person answers
/// the rest (`READY` between them); the account and the apps come in step 8. Step 7 also puts the boot loader on the EFI
/// partition, while the images build (without its firmware boot entry); step 9 writes GRUB's menu and then that entry (on
/// systemd-boot an encrypted disk's install key slot is removed at its end).
pub const STEPS: [&str; 10] = [
    "Checking your computer",
    "Preparing the disk",
    "Encrypting",
    "Formatting",
    "Copying the system",
    "Setting up the system",
    "Creating the startup image",
    "Setting up your account and apps",
    "Installing the boot menu",
    "Finishing",
];
/// How often the copy looks whether the window was closed, also while it prints nothing.
const CLOSED_LOOK_MS: u64 = 500;
/// The step whose programs are followed, as it can take the longest and depends on the internet (progress.rs, YGG-280), and
/// where its parts end, as shares of it: the browsers' downloads are most of it.
pub(crate) const FOLLOWED_STEP: usize = 8;
const ACCOUNT_DONE: f64 = 0.05;
const OTHERS_REMOVED: f64 = 0.15;
const BROWSERS_DONE: f64 = 0.85;
/// The smallest / (a manual plan's, and the free space installing beside Windows needs at least: beside.rs).
pub const MIN_ROOT: i128 = 20 * GIB;
const SUBVOLUMES: [(&str, &str); 4] = [("@", ""), ("@home", "home"), ("@cache", "var/cache"), ("@log", "var/log")];
const INSIDE_PATH: &str = "PATH=/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin";
/// A folder of pacman hooks inside the new system's own /run (a fresh tmpfs, gone at the unmount) that masks the start-up
/// image's hook while the OS's clean-up runs: a pacman of the OS given `--hookdir /etc/pacman.d/hooks --hookdir HOOKS` (only
/// when this folder exists) then leaves the images alone, since step 7 builds them all anyway (Labyrinth LAB-66).
pub const HOOKS: &str = "/run/yggdrasil-install/hooks";
/// The hook masked there (a link to /dev/null). 60-mkinitcpio-remove.hook stays: no kernel is removed.
pub const IMAGE_HOOK: &str = "90-mkinitcpio-install.hook";

/// Where NetworkManager keeps the networks it joins (with their passwords), on the live system and on the new one.
pub const NM_CONNECTIONS: &str = "/etc/NetworkManager/system-connections";

/// The live system's own places the program looks at (other than through programs): fixed on a live medium, elsewhere in
/// the tests.
#[derive(Clone, Debug)]
pub struct Host {
    pub integration_dirs: Vec<String>,
    pub os_release: String,
    pub zoneinfo: String,
    /// /sys/firmware/efi
    pub efi: String,
    /// the live system's /etc/resolv.conf
    pub resolv_conf: String,
    /// the live system's saved networks (NetworkManager's /etc/NetworkManager/system-connections)
    pub nm_connections: String,
    /// where --prefetch keeps what it fetched (prefetch::DIR)
    pub prefetch: String,
    /// where --updates keeps its keyring (updates::KEYS)
    pub updates: String,
    /// the live system's pacman database (/var/lib/pacman) and pacman.conf, which --prefetch reads
    pub pacman_db: String,
    pub pacman_conf: String,
    /// where archiso keeps the image it copied into memory at boot (/run/archiso/copytoram)
    pub copytoram: String,
    /// the live system's kernel command line (/proc/cmdline), with the stick's archisosearchuuid
    pub cmdline: String,
    /// the live system's package keyring (/etc/pacman.d/gnupg), which archiso's pacman-init.service makes at each start
    pub pacman_gnupg: String,
    /// a root-only folder in memory that holds the key files of an encrypted system's partitions: that of / with GRUB until the new system has
    /// it (step 6), with systemd-boot until its key slot is removed (the end of step 9), the others' until then or the install's end
    pub keys: String,
    /// the live system's /etc/mkinitcpio.conf, the medium's own: whether its start-up images are built with systemd (step 1)
    pub mkinitcpio_conf: String,
    /// the firmware's description of the computer (/sys/class/dmi/id), the block devices (/sys/block) and their nodes (/dev),
    /// for --unattended
    pub dmi: String,
    pub sys_block: String,
    pub dev: String,
    /// /proc/meminfo, and the root-only folder in memory where --check-medium leaves its verdict (medium.rs)
    pub meminfo: String,
    pub medium_check: String,
    /// where archiso mounts the install medium itself (/run/archiso/bootmnt: its own /boot beside the image's folder); not
    /// mounted when archiso copied the image into memory (`copytoram`)
    pub boot_medium: String,
    /// the lock an install holds for its whole run (lock.rs), so a second one refuses
    pub install_lock: String,
    /// the kernel's list of TPMs (/sys/class/tpm): each `tpmN` folder says its `tpm_version_major` (secure_boot.rs)
    pub tpm: String,
}

impl Host {
    pub fn real() -> Host {
        Host {
            integration_dirs: crate::conf::INTEGRATION_DIRS.iter().map(|s| s.to_string()).collect(),
            os_release: "/etc/os-release".into(),
            zoneinfo: "/usr/share/zoneinfo".into(),
            efi: "/sys/firmware/efi".into(),
            resolv_conf: "/etc/resolv.conf".into(),
            nm_connections: NM_CONNECTIONS.into(),
            prefetch: crate::prefetch::DIR.into(),
            updates: crate::updates::KEYS.into(),
            pacman_db: "/var/lib/pacman".into(),
            pacman_conf: "/etc/pacman.conf".into(),
            copytoram: "/run/archiso/copytoram".into(),
            cmdline: "/proc/cmdline".into(),
            pacman_gnupg: "/etc/pacman.d/gnupg".into(),
            keys: "/run/yggdrasil-install-keys".into(),
            mkinitcpio_conf: "/etc/mkinitcpio.conf".into(),
            dmi: "/sys/class/dmi/id".into(),
            sys_block: "/sys/block".into(),
            dev: "/dev".into(),
            meminfo: "/proc/meminfo".into(),
            medium_check: "/run/yggdrasil-install".into(),
            boot_medium: "/run/archiso/bootmnt".into(),
            install_lock: crate::lock::FILE.into(),
            tpm: "/sys/class/tpm".into(),
        }
    }
}

/// Where the EFI partition and the boot partition are mounted in the new system (YGG-443): from the OS's boot loader and the
/// plan's roles (plan.rs, `ESP_ROLE` and `BOOT_ROLE`), worked out once the partitions are known (step 2). With GRUB the EFI
/// partition is at /boot/efi, as always. With systemd-boot /boot is its $BOOT: the EFI partition itself, or the boot partition
/// (XBOOTLDR) with the EFI partition at /efi (systemd's own places, bootctl(1) "--esp-path").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub esp: &'static str,
    pub xbootldr: Option<&'static str>,
}

impl Layout {
    pub fn of(loader: Loader, boot_partition: bool) -> Layout {
        match (loader, boot_partition) {
            (Loader::Grub, _) => Layout { esp: ESP_ROLE, xbootldr: None },
            (Loader::SystemdBoot, false) => Layout { esp: "/boot", xbootldr: None },
            (Loader::SystemdBoot, true) => Layout { esp: "/efi", xbootldr: Some(BOOT_ROLE) },
        }
    }

    /// Whether a file of the new system is on one of them (both FAT, which keeps no mode of a file's own), and not on /.
    fn on_fat(&self, path: &str) -> bool {
        [Some(self.esp), self.xbootldr].into_iter().flatten().any(|at| path.strip_prefix(at).is_some_and(|below| below.starts_with('/')))
    }

    /// Where a partition with this role in the plan is mounted: the EFI partition at `esp`, every other at its role.
    pub fn mount_of<'r>(&self, role: &'r str) -> &'r str {
        if role == ESP_ROLE {
            self.esp
        } else {
            role
        }
    }
}

/// What steps 4 to 7 work on: the partitions with their places and formats, the device of / (the opened encryption's), its
/// partition, and whether it is encrypted.
pub(crate) struct Work {
    pub(crate) uses: Vec<Use>,
    root: Py,
    root_part: Py,
    encrypted: bool,
}

impl Work {
    /// Whether the EFI partition is made for this system (erased or formatted now), or kept as it is.
    pub(crate) fn esp_formatted(&self) -> bool {
        self.uses.iter().find(|u| u.1 == ESP_ROLE).is_some_and(|u| u.2.is_some())
    }
}

pub struct Ctx<'a> {
    pub os: Os,
    pub host: Host,
    pub sys: &'a mut dyn System,
    /// Where the EFI partition and the boot partition go (set in step 2).
    pub layout: Layout,
    /// Whether the live system's /dev or /run/udev has been bound into the new system (unmount_all() then takes care).
    pub bound: bool,
    /// What the install encrypted and opened: the name under /dev/mapper and the partition, that of / among them (unmount_all() closes
    /// them, and says which it could not close).
    pub opened: Vec<(String, String)>,
    /// Where the new system's own file systems were mounted (its /, then each partition of its own under it): what
    /// unmount_all() writes to the disks before it unmounts.
    pub mounted: Vec<String>,
    /// The disks of a plan with more than one (YGG-310), and those of them that were changed: for the words of a failure (`on_disk`).
    disks: Vec<String>,
    changed: Vec<String>,
    /// The plan's disks that have a GPT, as step 1 found them (`types_of_kept`).
    gpt: Vec<String>,
    /// The clock from the program's start, and what each step took (timing.rs).
    pub timing: Timing,
    /// How far the step is, while it is the followed one (progress.rs).
    pub(crate) progress: Option<Progress>,
    /// What the program said (`say`), the last LOG_LINES lines, for the new system's /var/log/installer.log.
    pub said: std::collections::VecDeque<String>,
    /// A two-part plan's standard input closed before the rest of the plan came (the window was closed, YGG-268): set by the
    /// thread that reads the rest, and the install stops before its next step instead of going on unseen until READY.
    pub hung_up: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The rest of a two-part plan has come (the Install click), set by the same thread.
    pub clicked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The updates go in before the Install click (updates.rs): how far they are is said only once the click has come.
    pub(crate) early: bool,
    /// `--updates` was told to hold still for that.
    pub(crate) asked_to_hold: bool,
    /// The updates were to go in and did not.
    pub(crate) updates_failed: bool,
    /// `--updates`, running beside the install (updates.rs).
    pub(crate) fetching: crate::updates::Fetching,
    /// The share of the followed step that the updates took: every later stretch lies behind it.
    pub(crate) updates_share: f64,
    /// Where ready_pacman copied package lists into the new system: forget_copied_lists takes them out again.
    pub(crate) copied_lists: Vec<String>,
    /// The new system's own `pacman -Syu` (set_up_browsers' fallback) worked: its package lists are its own, and its packages
    /// are up to date with them.
    pub(crate) synced: bool,
}

/// Waits for the whole plan. What it is handed is to be called now and then until it gives false.
pub type Rest<'r> = dyn FnMut(&mut Ctx, &mut dyn FnMut(&mut Ctx) -> R<bool>) -> R<Py> + 'r;

/// Why an install stops whose window was closed while it waited for the Install click.
pub(crate) const CLOSED: &str = "stopped before the installer got the rest of your choices (the disk was prepared and the system was \
                                 copied)";

/// The install's log inside the new system: the lines the program said, up to the timing record.
pub const LOG_FILE: &str = "/var/log/installer.log";
/// At most this many lines are kept for it (an install says a few dozen).
const LOG_LINES: usize = 5000;

pub(crate) fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The program's lines for the new system's log, the newest LOG_LINES.
fn keep(said: &mut std::collections::VecDeque<String>, line: &str) {
    if said.len() == LOG_LINES {
        said.pop_front();
    }
    said.push_back(line.to_string());
}

/// Step `n` begins: its line.
fn step_line(timing: &mut Timing, n: usize) -> String {
    let ms = timing.step(n, STEPS[n - 1]);
    format!("STEP {n} {} {ms} {}", STEPS.len(), STEPS[n - 1])
}

/// The Install click came while the updates went in: they are the followed step from here on. The bar's place comes before the
/// step's line, as in `step`, and once more after it for the text.
fn followed_from_here(p: &Progress, timing: &mut Timing, said: &mut std::collections::VecDeque<String>) -> String {
    let step = step_line(timing, FOLLOWED_STEP);
    keep(said, &step);
    format!("{}\n{step}\n{}", p.line(), p.line())
}

/// Whether the installer's window was closed (`Ctx::hung_up`).
pub(crate) fn is_set(hung_up: &Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) -> bool {
    hung_up.as_ref().is_some_and(|h| h.load(std::sync::atomic::Ordering::SeqCst))
}

pub(crate) fn stop<T>(m: impl Into<String>) -> R<T> {
    Err(Fail::Stop(m.into()))
}

fn crash<T>(m: impl Into<String>) -> R<T> {
    Err(Fail::Crash(m.into()))
}

/// a // b as Python divides whole numbers (rounding down).
fn floor_div(a: i128, b: i128) -> R<i128> {
    if b == 0 {
        return crash("integer division or modulo by zero");
    }
    let q = a / b;
    Ok(if a % b != 0 && ((a < 0) != (b < 0)) { q - 1 } else { q })
}

/// text[:-n] by characters
fn drop_last(text: &str, n: usize) -> String {
    let count = text.chars().count();
    text.chars().take(count.saturating_sub(n)).collect()
}

/// Byte positions where a line starts (re.M's ^).
fn line_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(text.match_indices('\n').map(|(i, _)| i + 1).filter(|i| *i <= text.len()));
    v
}

/// The end of a run of whitespace (Python's \s*) from byte i.
fn skip_space(text: &str, i: usize) -> usize {
    i + text[i..].chars().take_while(|c| pycompat::isspace(*c)).map(char::len_utf8).sum::<usize>()
}

/// The whitespace character (\s) at byte i, if there is one: its length.
fn space_at(text: &str, i: usize) -> Option<usize> {
    text[i..].chars().next().filter(|c| pycompat::isspace(*c)).map(char::len_utf8)
}

/// re.search(rf"^{loc}\s", text, re.M)
fn has_locale_line(text: &str, loc: &str) -> bool {
    line_starts(text).into_iter().any(|i| text[i..].starts_with(loc) && space_at(text, i + loc.len()).is_some())
}

/// ^#\s*(LOC\s) at line start i: where the group starts and where the match ends.
fn commented_locale(text: &str, i: usize, loc: &str) -> Option<(usize, usize)> {
    if !text[i..].starts_with('#') {
        return None;
    }
    let j = skip_space(text, i + 1);
    if !text[j..].starts_with(loc) {
        return None;
    }
    space_at(text, j + loc.len()).map(|n| (j, j + loc.len() + n))
}

/// re.sub(rf"^#\s*({loc}\s)", r"\1", text, flags=re.M): every such line uncommented.
fn uncomment_locale(text: &str, loc: &str) -> String {
    let starts: HashSet<usize> = line_starts(text).into_iter().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if starts.contains(&i) {
            if let Some((g, end)) = commented_locale(text, i, loc) {
                out.push_str(&text[g..end]);
                i = end;
                continue;
            }
        }
        let c = text[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// A locale's name as glibc stores it in its archive (`localedef --list-archive`): the character set in lower case with only
/// its letters and digits ("en_US.UTF-8" is "en_US.utf8", "ISO-8859-1" "iso88591", a set of digits alone gets "iso" before it).
fn normal_locale(name: &str) -> String {
    let (base, modifier) = match name.split_once('@') {
        Some((b, m)) => (b, Some(m)),
        None => (name, None),
    };
    let mut out = match base.split_once('.') {
        Some((lang, set)) => {
            let mut n: String = set.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                n = format!("iso{n}");
            }
            format!("{lang}.{n}")
        }
        None => base.to_string(),
    };
    if let Some(m) = modifier {
        out.push('@');
        out.push_str(m);
    }
    out
}

/// The character set locale.gen gives a locale (`LOCALE CHARSET` on a line of its own).
fn locale_charset(text: &str, loc: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        (w.next() == Some(loc)).then(|| w.next().map(str::to_string)).flatten()
    })
}

/// The locale source localedef reads for a locale, as locale-gen works it out: the name before the character set, and the
/// modifier ("de_DE.UTF-8@euro" is "de_DE@euro").
fn locale_input(loc: &str) -> String {
    let mut input = loc.split('.').next().unwrap_or(loc).split('@').next().unwrap_or(loc).to_string();
    if let Some((_, m)) = loc.split_once('@') {
        input.push('@');
        input.push_str(m);
    }
    input
}

/// GRUB's setting `key` in /etc/default/grub set to `line` (re.sub(rf"^#?\s*{k}=.*$", line, text, count=1, flags=re.M), or the
/// line added at the end when there is none).
fn grub_set(text: &str, key: &str, line: &str) -> String {
    let want = format!("{key}=");
    for i in line_starts(text) {
        let from = if text[i..].starts_with('#') { i + 1 } else { i };
        let k = skip_space(text, from);
        if text[k..].starts_with(&want) {
            let after = k + want.len();
            let end = text[after..].find('\n').map_or(text.len(), |n| after + n);
            return format!("{}{}{}", &text[..i], line, &text[end..]);
        }
    }
    format!("{text}{line}\n")
}

/// Whether a file named `name`.map.gz or `name`.map is anywhere under `top` (as os.walk lists files: links to folders are not
/// followed, unreadable folders are passed over).
fn keymap_file_under(top: &str, name: &str) -> bool {
    let wanted = [format!("{name}.map.gz"), format!("{name}.map")];
    let Ok(rd) = std::fs::read_dir(top) else {
        return false;
    };
    let mut dirs = vec![];
    let mut found = false;
    for e in rd.flatten() {
        let path = e.path();
        if path.is_dir() {
            if !e.file_type().is_ok_and(|t| t.is_symlink()) {
                dirs.push(path);
            }
        } else if wanted.iter().any(|w| e.file_name().to_str() == Some(w)) {
            found = true;
        }
    }
    found || dirs.iter().any(|d| keymap_file_under(&d.to_string_lossy(), name))
}

/// A saved network's file for the new system: in its [connection] part, `permissions=user:live:;` (a profile only the live
/// account could use, as NetworkManager writes a private one) names the new account instead. Every other byte stays as it was.
pub fn network_for(data: &[u8], login: &str) -> Vec<u8> {
    let trim_end = |b: &[u8]| -> usize { b.iter().rposition(|c| !b" \t\r".contains(c)).map_or(0, |i| i + 1) };
    let trim = |b: &[u8]| -> Vec<u8> {
        let end = trim_end(b);
        let start = b[..end].iter().position(|c| !b" \t\r".contains(c)).unwrap_or(end);
        b[start..end].to_vec()
    };
    let mut section: Vec<u8> = vec![];
    let mut out: Vec<Vec<u8>> = vec![];
    for line in data.split(|&c| c == b'\n') {
        let s = trim(line);
        if s.starts_with(b"[") && s.ends_with(b"]") {
            section = s;
        } else if section == b"[connection]" {
            if let Some(eq) = line.iter().position(|&c| c == b'=') {
                let (key, value) = (&line[..eq], &line[eq + 1..]);
                if trim(key) == b"permissions" {
                    let items: Vec<Vec<u8>> = value
                        .split(|&c| c == b';')
                        .map(|item| {
                            let mut f: Vec<Vec<u8>> = item.split(|&c| c == b':').map(<[u8]>::to_vec).collect();
                            if f.len() >= 2 && trim(&f[0]) == b"user" && &f[1][..trim_end(&f[1])] == crate::plan::LIVE_USER.as_bytes() {
                                let rest = f[1][trim_end(&f[1])..].to_vec();
                                f[1] = [login.as_bytes(), &rest].concat();
                            }
                            f.join(&b':')
                        })
                        .collect();
                    out.push([key, b"=", &items.join(&b';')].concat());
                    continue;
                }
            }
        }
        out.push(line.to_vec());
    }
    out.join(&b'\n')
}

/// The home of `login` in a passwd file: the sixth field of its line, when that is an absolute path below `/` with no `..`
/// in it (as written again from its parts, so `//` and `/./` go).
pub(crate) fn passwd_home(passwd: &str, login: &str) -> Option<String> {
    use std::path::{Component, Path};
    let home = passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() == 7 && f[0] == login).then_some(f[5])
    })?;
    let path = Path::new(home);
    let mut parts = vec![];
    for c in path.components() {
        match c {
            Component::RootDir => {}
            Component::Normal(n) => parts.push(n.to_str()?),
            _ => return None,
        }
    }
    (path.has_root() && !parts.is_empty()).then(|| format!("/{}", parts.join("/")))
}

/// An error as the script words it (its OSError's strerror): no file name, which here could be a network's.
pub(crate) fn why(e: &std::io::Error) -> String {
    e.raw_os_error().map(py::strerror).unwrap_or_else(|| e.to_string())
}

/// A plain file's bytes, or None for anything else (a link is never followed; a pipe or a device is never opened).
fn read_plain(path: &std::path::Path) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Ok(None);
    }
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if !f.metadata()?.is_file() {
        return Ok(None);
    }
    let mut data = vec![];
    f.read_to_end(&mut data)?;
    Ok(Some(data))
}

/// A folder only root may enter (0700, root's when this runs as root).
pub(crate) fn private_dir(dir: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    if unsafe { libc::geteuid() } == 0 {
        std::os::unix::fs::lchown(dir, Some(0), Some(0))?;
    }
    Ok(())
}

/// A file only root may read (0600, root's when this runs as root), written without following a link.
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        std::fs::remove_file(path)?;
    }
    let mut f =
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    if unsafe { libc::geteuid() } == 0 {
        std::os::unix::fs::fchown(&f, Some(0), Some(0))?;
    }
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(data)
}

/// The text console's keymap for an X11 layout and variant ("gb" -> "uk", "us"+"dvorak" -> "dvorak"): from systemd's own
/// table (the first row that fits, as localectl does), else a console keymap of the same name, else "us".
pub fn console_keymap(layout: &str, variant: &str, root: &str) -> R<String> {
    let rows: Vec<Vec<String>> = match std::fs::read(format!("{root}/usr/share/systemd/kbd-model-map")) {
        Ok(bytes) => {
            let text = py::universal(&py::decode(&bytes)?);
            text.split_inclusive('\n')
                .filter(|l| !pycompat::strip(l).is_empty() && !l.starts_with('#'))
                .map(|l| pycompat::split(l).into_iter().map(str::to_string).collect())
                .collect()
        }
        Err(_) => vec![],
    };
    let row = |v: &str| rows.iter().find(|r| r.len() >= 4 && r[1] == layout && r[3] == v).map(|r| r[0].clone());
    let keymaps = format!("{root}/usr/share/kbd/keymaps");
    let keymap_file = |n: &str| keymap_file_under(&keymaps, n).then(|| n.to_string());
    // the exact pair, then a console keymap named after the variant (colemak), then the layout's own
    let found = [
        if variant.is_empty() { None } else { row(variant) },
        if variant.is_empty() { None } else { keymap_file(variant) },
        row("-"),
        keymap_file(layout),
    ];
    Ok(found.into_iter().flatten().find(|f| !f.is_empty()).unwrap_or_else(|| "us".into()))
}

/// A partition's use in the install: its device (a node sfdisk named, or the plan's own), mount point and file system to make.
type Use = (Py, String, Option<String>);

/// An encrypted partition that is kept: where it is, the password typed for it, and the slot of the key file it was given (empty: none).
struct Kept {
    role: String,
    dev: String,
    name: String,
    password: String,
    slot: String,
}

/// The name that each partition of a plan is opened by (`uses`: its role, and whether it will be encrypted or is and stays so), or
/// None. In an encrypted system every one that is formatted is encrypted, but for the EFI partition and the boot partition, which the firmware or systemd-boot
/// reads (YGG-785). `mapper`: that of /. The first swap partition is <id>-swap, the next <id>-swap2.
fn crypt_names<'a>(id: &str, mapper: &str, uses: impl Iterator<Item = (&'a str, bool)>) -> Vec<Option<String>> {
    let mut swaps = 0;
    uses.map(|(role, encrypted)| match role {
        _ if !encrypted => None,
        ESP_ROLE | BOOT_ROLE => None,
        "/" => Some(mapper.to_string()),
        "swap" => {
            swaps += 1;
            Some(if swaps == 1 { format!("{id}-swap") } else { format!("{id}-swap{swaps}") })
        }
        _ => Some(format!("{id}{}", role.replace('/', "-"))),
    })
    .collect()
}

/// Whether an opened encryption's NAME is one that `crypt_names` gives.
fn is_crypt_name(id: &str, mapper: &str, name: &str) -> bool {
    let role = name.strip_prefix(id).and_then(|role| role.strip_prefix('-')).unwrap_or("");
    let swap = role.strip_prefix("swap").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
    name == mapper || swap || ["home", "var", "srv", "opt"].contains(&role)
}

/// Where an opened encryption is, by its name.
const MAPPER: &str = "/dev/mapper/";
/// Where the new system keeps the key files of its encrypted partitions beside /.
const CRYPT_KEYS: &str = "/etc/cryptsetup-keys.d";

/// How long `timeout` lets the look at a FAT file system take, in seconds, and its exit code when it ended it. A sound EFI partition takes
/// a few milliseconds, a sound one of 32 GB half a second.
const FAT_LOOK: &str = "60";
/// cryptsetup's exit code when no key slot opens with what it was given.
const WRONG_PASSWORD: i32 = 2;
const TIMED_OUT: i32 = 124;

const MKFS: [(&str, &[&str]); 5] = [
    ("btrfs", &["mkfs.btrfs", "-f", "-L"]),
    ("ext4", &["mkfs.ext4", "-F", "-L"]),
    ("xfs", &["mkfs.xfs", "-f", "-L"]),
    ("vfat", &["mkfs.vfat", "-F", "32", "-n"]),
    ("swap", &["mkswap", "-L"]),
];
/// File system labels by role.
const LABELS: [(&str, &str); 7] =
    [("/home", "Home"), (ESP_ROLE, "EFI"), (BOOT_ROLE, "BOOT"), ("swap", "swap"), ("/var", "Var"), ("/srv", "Srv"), ("/opt", "Opt")];

impl<'a> Ctx<'a> {
    /// The program's work on this computer; the clock starts now.
    pub fn new(os: Os, host: Host, sys: &'a mut dyn System) -> Ctx<'a> {
        let timing = Timing::new(sys.clock());
        let layout = Layout::of(os.boot_loader, false);
        Ctx {
            os,
            host,
            sys,
            layout,
            bound: false,
            opened: vec![],
            mounted: vec![],
            disks: vec![],
            changed: vec![],
            gpt: vec![],
            timing,
            progress: None,
            said: Default::default(),
            hung_up: None,
            clicked: Default::default(),
            early: false,
            asked_to_hold: false,
            updates_failed: false,
            fetching: Default::default(),
            updates_share: 0.0,
            copied_lists: vec![],
            synced: false,
        }
    }

    /// print(f"{kind} {text}".rstrip(), flush=True)
    pub fn say(&mut self, kind: &str, text: &str) -> R<()> {
        let line = format!("{kind} {text}");
        let line = pycompat::rstrip(&line);
        keep(&mut self.said, line);
        if let Some(p) = self.progress.as_mut().filter(|_| kind == "INFO") {
            p.doing(text, self.timing.now());
        }
        self.sys.out(line)
    }

    /// In the followed step: its next part begins, up to `until` of the step.
    pub(crate) fn stretch(&mut self, until: f64, text: &str) -> R<()> {
        let now = self.timing.now();
        let until = self.updates_share + (1.0 - self.updates_share) * until;
        let shown = self.shown()?;
        match &mut self.progress {
            Some(p) => {
                let line = p.stretch(until, text, now);
                if shown {
                    self.sys.out(&line)?;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Whether how far the followed step is can be said. Of the updates that go in before the Install click nothing is, until it
    /// comes: from then on they are step 8, as they would have been.
    pub(crate) fn shown(&mut self) -> R<bool> {
        if let Some(p) = self.progress.as_ref().filter(|_| self.early && self.clicked.load(std::sync::atomic::Ordering::SeqCst)) {
            self.early = false;
            self.sys.out(&followed_from_here(p, &mut self.timing, &mut self.said))?;
        }
        Ok(!self.early)
    }

    /// `STEP n N ms text`: step n of N begins, ms milliseconds after the program started. Steps 2 to 7 do not begin once a
    /// two-part plan's standard input closed without the rest: the install stops there (ERROR, and everything unmounted, as
    /// for any other stop), leaving the disk as the steps before made it.
    fn step(&mut self, n: usize) -> R<()> {
        if (2..=7).contains(&n) && is_set(&self.hung_up) {
            return stop(format!(
                "stopped before step {n} ({}) because the installer was closed before it got the rest of your choices",
                STEPS[n - 1].to_lowercase()
            ));
        }
        // before the STEP line, so that the window's bar starts at the step's beginning (it shows a step it knows no more of half
        // done)
        self.progress = (n == FOLLOWED_STEP).then(|| Progress::new(n, self.timing.now()));
        if let Some(p) = &self.progress {
            self.sys.out(&p.line())?;
        }
        let line = step_line(&mut self.timing, n);
        keep(&mut self.said, &line);
        self.sys.out(&line)
    }

    /// The OS's programs' `WARNING:` lines as notes (the install goes on).
    fn say_warnings(&mut self, stdout: &str) -> R<()> {
        for line in pycompat::splitlines(stdout) {
            if line.contains("WARNING") {
                let note = line.split_once("WARNING:").map_or(line, |(_, after)| after);
                self.say("WARN", pycompat::strip(note))?;
            }
        }
        Ok(())
    }

    /// Every installed kernel's copy as its package has it (`/usr/lib/modules/VERSION/vmlinuz`, for kernels with a package
    /// base, to `/boot/vmlinuz-PKGBASE`, or on systemd-boot to where its preset reads it: `kernel_copy`), right before the
    /// images are built: a kernel the OS's clean-up updated while the image hook was masked left its old copy there, which that
    /// hook would have replaced. On systemd-boot's FAT partitions it keeps no mode of its own (fstab's umask decides).
    fn kernel_copies(&mut self) -> R<()> {
        let systemd_boot = self.os.boot_loader == Loader::SystemdBoot;
        let modules = self.t("/usr/lib/modules");
        let mut dirs = py::listdir(&modules).unwrap_or_default();
        dirs.sort();
        for d in dirs {
            let dir = py::join(&modules, &d);
            let (Ok(base), Ok(kernel)) = (std::fs::read(py::join(&dir, "pkgbase")), std::fs::read(py::join(&dir, "vmlinuz"))) else {
                continue;
            };
            let base = String::from_utf8_lossy(&base).trim().to_string();
            let ok = !base.is_empty() && base.bytes().all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c));
            if !ok {
                continue;
            }
            let place = if systemd_boot { self.kernel_copy(&base) } else { format!("/boot/vmlinuz-{base}") };
            let dst = self.t(&place);
            if std::fs::read(&dst).is_ok_and(|have| have == kernel) {
                continue;
            }
            let part = format!("{dst}.part");
            write_bytes(&part, &kernel)
                .and_then(|()| if self.layout.on_fat(&place) { Ok(()) } else { py::chmod(&part, 0o644) })
                .and_then(|()| std::fs::rename(&part, &dst).map_err(|e| py::oserror(&e, &dst)))?;
            self.say("INFO", &format!("the kernel copy {place} follows its package"))?;
        }
        Ok(())
    }

    /// Runs `f` as a part of a step whose time is recorded on its own (timing.rs).
    pub(crate) fn timed<T>(&mut self, name: &'static str, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let from = self.timing.now();
        let r = f(self);
        let ms = self.timing.now().saturating_sub(from);
        self.timing.part(name, ms);
        r
    }

    /// The timing record into the new system (root's, readable by all, like the rest of /var/log's files that hold no
    /// secrets) and as a `TIMING` line. Never a reason to stop the install.
    fn write_timing(&mut self) -> R<()> {
        let record = self.timing.record(self.timing.now()).dumps();
        let path = self.t(timing::FILE);
        let written = py::makedirs(&py::dirname(&path)).and_then(|()| write_text(&path, &format!("{record}\n")));
        if written.is_err() {
            self.say("WARN", &format!("couldn't save the installation times to {}", timing::FILE))?;
        }
        self.say("TIMING", &record)
    }

    /// The lines the program said, into the new system's /var/log/installer.log (root's, readable by all like the timing
    /// record: no password is in it, the plan's passwords only ever go to programs' standard input). The copy's progress
    /// (`INFO copied N%`) and step 8's (`PROGRESS ...`) are printed, not said, so they are not in it. Never a reason to stop
    /// the install.
    fn write_log(&mut self) -> R<()> {
        let path = self.t(LOG_FILE);
        let text: String = self.said.iter().map(|l| format!("{l}\n")).collect();
        let written =
            py::makedirs(&py::dirname(&path)).and_then(|()| write_bytes(&path, text.as_bytes())).and_then(|()| py::chmod(&path, 0o644));
        if written.is_err() {
            self.say("WARN", &format!("couldn't save the installation log to {LOG_FILE}"))?;
        }
        Ok(())
    }

    /// Runs a program; on failure (with `check`) stops the install with its error output.
    pub fn run(&mut self, argv: &[String], stdin: Option<&str>, check: bool) -> R<Output> {
        let r = if stdin.is_none() { self.followed(argv)? } else { self.sys.run(argv, stdin)? };
        if check {
            return checked(argv, r);
        }
        Ok(r)
    }

    /// In the followed step, between pieces of work of the install's own: a line when none was said for a while.
    pub(crate) fn still_working(&mut self) -> R<()> {
        let now = self.timing.now();
        match self.progress.as_mut().and_then(|p| p.heard(None, now)) {
            Some(line) => self.sys.out(&line),
            None => Ok(()),
        }
    }

    /// Runs a program as `System::run` does; in the followed step, saying how far it is meanwhile.
    fn followed(&mut self, argv: &[String]) -> R<Output> {
        let Some(p) = &mut self.progress else { return self.sys.run(argv, None) };
        let (timing, said, early, clicked, hung_up) = (&mut self.timing, &mut self.said, &mut self.early, &self.clicked, &self.hung_up);
        p.program(own_argv(argv), timing.now());
        let mut stdout = String::new();
        let quiet = if *early { CLOSED_LOOK_MS } else { QUIET_MS };
        let (code, stderr) = self.sys.stream(argv, Some(quiet), &mut |line| {
            stdout.push_str(line.unwrap_or(""));
            let news = p.heard(line, timing.now());
            if !*early {
                return Ok(news);
            }
            // the window was closed: the program is ended at once
            if is_set(hung_up) {
                return stop(CLOSED);
            }
            if !clicked.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(None);
            }
            // the Install click came meanwhile
            *early = false;
            Ok(Some(followed_from_here(p, timing, said)))
        })?;
        Ok(Output { code, stdout, stderr })
    }

    pub fn capture(&mut self, argv: &[&str], check: bool) -> R<String> {
        Ok(self.run(&strings(argv), None, check)?.stdout)
    }

    /// Runs a program inside the new system (chroot), with the system's full search path: pkexec gives the installer one
    /// without /usr/local/bin, where an OS keeps its own helpers (a finishing program once found no menu theme there).
    pub fn inside(&mut self, argv: &[String], stdin: Option<&str>, check: bool) -> R<Output> {
        let full = self.inside_argv(argv);
        self.run(&full, stdin, check)
    }

    /// A program's arguments as run inside the new system.
    fn inside_argv(&self, argv: &[String]) -> Vec<String> {
        let mut full = strings(&["chroot", &self.os.target, "/usr/bin/env", INSIDE_PATH]);
        full.extend_from_slice(argv);
        full
    }

    /// Jobs inside the new system at the same time (`System::together`), each a list of programs.
    fn inside_together(&mut self, jobs: &[Vec<Vec<String>>]) -> R<Vec<Job>> {
        let full: Vec<Vec<Vec<String>>> = jobs.iter().map(|job| job.iter().map(|argv| self.inside_argv(argv)).collect()).collect();
        self.sys.together(&full)
    }

    fn inside_code(&mut self, argv: &[&str]) -> R<i32> {
        Ok(self.inside(&strings(argv), None, false)?.code)
    }

    /// Which of `names` are installed, in the new system (`inside`) or the live one: one `pacman -Q a b c ...` for all of
    /// them (Labyrinth LAB-66; one call per name took about 4 s of the install): it prints "name version" for each one that
    /// is installed and an error for each one that is not. With no names nothing is asked (`pacman -Q` alone lists every
    /// package).
    pub(crate) fn installed_of(&mut self, names: &[String], inside: bool) -> R<HashSet<String>> {
        let mut asked: Vec<String> = vec![];
        for n in names {
            if !asked.contains(n) {
                asked.push(n.clone());
            }
        }
        if asked.is_empty() {
            return Ok(HashSet::new());
        }
        let mut argv = strings(&["pacman", "-Q"]);
        argv.extend(asked.iter().cloned());
        let r = if inside { self.inside(&argv, None, false)? } else { self.sys.run(&argv, None)? };
        Ok(r.stdout
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .filter(|n| asked.iter().any(|a| a == n))
            .map(str::to_string)
            .collect())
    }

    /// udev's work on the disk done (`udevadm settle` waits for every event the kernel has sent so far).
    fn settle(&mut self) -> R<()> {
        self.run(&strings(&["udevadm", "settle"]), None, false)?;
        Ok(())
    }

    /// The partitions about to be used, each looked for every 50 ms until its node is ready (System::node_ready), for up to
    /// 10 s in all: instead of a fixed second's wait after every change to the table (Labyrinth LAB-66).
    fn wait_for(&mut self, nodes: &[String]) -> R<()> {
        let until = self.timing.now() + 10_000;
        for n in nodes {
            while !self.sys.node_ready(n) {
                if self.timing.now() >= until {
                    return stop(format!("partition {n} didn't show up (its device wasn't created within 10 seconds)"));
                }
                self.sys.sleep_ms(50);
            }
        }
        Ok(())
    }

    pub(crate) fn t(&self, rest: &str) -> String {
        format!("{}{rest}", self.os.target)
    }

    /// The new system's pacman before its first download (Labyrinth LAB-64). The image has neither package lists (mkarchiso
    /// removes them) nor a keyring (archiso makes one at each start), so `pacman -S` found nothing and its `-Syu` fallback
    /// planned a full upgrade that then failed its signature checks. The lists: the live system's (an OS puts its build's
    /// lists there; Labyrinth copies them in at start), each with its time (yggdrasil_updates::copy_list: a copy dated now
    /// would keep the `pacman -Syu` fallback from fetching any), and only for the install's own downloads: forget_copied_lists
    /// takes them out again at the end of step 8, unless the `pacman -Syu` fallback worked (YGG-494). The keyring: the live
    /// system's once its pacman-init.service has finished (made at this start, on this computer); else one made in the new
    /// system now.
    fn ready_pacman(&mut self) -> R<()> {
        let sync = self.t("/var/lib/pacman/sync");
        let host_sync = py::join(&self.host.pacman_db, "sync");
        let has_lists = |d: &str| py::isdir(d) && py::listdir(d).is_ok_and(|l| l.iter().any(|f| f.ends_with(".db")));
        if !has_lists(&sync) && has_lists(&host_sync) {
            py::makedirs(&sync)?;
            for f in py::listdir(&host_sync)? {
                if f.ends_with(".db") || f.ends_with(".db.sig") {
                    let to = py::join(&sync, &f);
                    yggdrasil_updates::copy_list(py::join(&host_sync, &f), &to).map_err(|e| py::oserror(&e, &f))?;
                    self.copied_lists.push(to);
                }
            }
            self.say("INFO", "package lists: the medium's")?;
        }
        let gnupg = self.t("/etc/pacman.d/gnupg");
        if py::isfile(&py::join(&gnupg, "pubring.gpg")) {
            return Ok(());
        }
        let live = self.host.pacman_gnupg.clone();
        if self.live_keyring_ready()? {
            self.place_keyring(&live)?;
            self.say("INFO", "package keyring: the live system's")?;
        } else {
            self.say("INFO", "making the package keyring")?;
            if self.inside(&strings(&["pacman-key", "--init"]), None, false)?.code == 0 {
                self.inside(&strings(&["pacman-key", "--populate"]), None, false)?;
            }
        }
        Ok(())
    }

    /// A keyring of the live system's as the new system's.
    pub(crate) fn place_keyring(&mut self, from: &str) -> R<()> {
        let gnupg = self.t("/etc/pacman.d/gnupg");
        let part = format!("{gnupg}.part");
        let _ = std::fs::remove_dir_all(&part);
        py::makedirs(&py::dirname(&gnupg))?;
        copy_keyring(std::path::Path::new(from), std::path::Path::new(&part))
            .and_then(|()| std::fs::rename(&part, &gnupg))
            .map_err(|e| py::oserror(&e, &gnupg))
    }

    /// Whether the live system's keyring is made (archiso's pacman-init.service at each start).
    pub(crate) fn live_keyring_ready(&mut self) -> R<bool> {
        Ok(py::isfile(&py::join(&self.host.pacman_gnupg, "trustdb.gpg"))
            && pycompat::strip(&self.capture(&["systemctl", "is-active", "pacman-init.service"], false)?) == "active")
    }

    /// The package lists ready_pacman copied in, out of the new system again once the install's own pacman is done with them
    /// (YGG-494): an OS's programs may read "no lists" as "this system never fetched its lists" and then update the whole
    /// system first (docs/CONTRACTS.md, "The new system's package lists"; Labyrinth's labyrinth-apps), while with the
    /// medium's lists there they would install versions as old as the medium, which fail once the mirrors have moved on. When
    /// the `pacman -Syu` fallback worked, the new system has synced and is up to date with its lists, and they stay. Else
    /// they go, whether pacman replaced some of them or not: a `-Syu` that fetched lists and then failed (a conflict, a
    /// download, a signature from a key newer than the medium's keyring) leaves packages as old as the medium beside them,
    /// and `pacman -S` from such lists is a partial upgrade. Only the files at the paths copied, and nothing else in the
    /// folder. Never a reason to stop.
    fn forget_copied_lists(&mut self) -> R<()> {
        let copied = std::mem::take(&mut self.copied_lists);
        if copied.is_empty() {
            return Ok(());
        }
        if self.synced {
            return self.say("INFO", "package lists: the new system's own, fetched during the install");
        }
        let mut failed = None;
        for path in &copied {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    failed.get_or_insert(e);
                }
                _ => {}
            }
        }
        match failed {
            None => self.say("INFO", "package lists: removed again (the new system fetches its own)"),
            Some(e) => self.say(
                "WARN",
                &format!(
                    "couldn't remove all of the package lists that were copied to the new system ({}). Update it once (sudo pacman \
                     -Syu) before you install anything",
                    why(&e)
                ),
            ),
        }
    }

    // ------------------------------------------------------------ the steps

    /// Why this computer cannot be installed onto at all: it started in legacy (BIOS/CSM) mode. Needs no root.
    pub(crate) fn uefi_problem(&self) -> Option<String> {
        (!py::isdir(&self.host.efi)).then(|| {
            format!(
                "your computer started without UEFI, and {} can only be installed on UEFI computers. Turn off Legacy/CSM \
                              in the firmware settings",
                self.os.name
            )
        })
    }

    /// Step 1's checks, which change nothing on a disk (`close_left_open` closes what an earlier try left open): UEFI, the image, the
    /// medium's check, the disk (it exists, big enough, nothing of it mounted, a manual layout that fits, Windows' partition readable).
    /// `install` runs them as its first step, and `--preflight` before the window asks its question about the disk.
    pub(crate) fn preflight(&mut self, p: &Py) -> R<()> {
        let name = self.os.name.clone();
        if let Some(problem) = self.uefi_problem() {
            return stop(problem);
        }
        // an encrypted / on systemd-boot is opened by the start-up image's sd-encrypt, from /etc/crypttab and with no key file
        // (YGG-454), which needs an image built with systemd: the medium's mkinitcpio.conf is the new system's (step 7 checks
        // what the new system's settings make of it, `images_open_the_disk`)
        if self.os.boot_loader == Loader::SystemdBoot && p.at("encrypt").truthy() && !self.medium_builds_with_systemd()? {
            return stop(
                "encryption with systemd-boot needs startup images built with systemd, but this installer's /etc/mkinitcpio.conf \
                 doesn't have the systemd hook. Install without encrypting the disk",
            );
        }
        if !py::isfile(&self.os.sfs) {
            match ram_copy(&self.os.sfs, &self.host.copytoram).filter(|r| py::isfile(r)) {
                Some(copy) => self.os.sfs = copy,
                None => {
                    return stop(format!(
                        "couldn't find the system to copy ({}). Start the installer from the {name} USB stick",
                        self.os.sfs
                    ))
                }
            }
        }
        // the window's check of the medium (--check-medium): waited for while it runs; a damaged one stops here
        self.medium_checked()?;
        let disk = p.at("disk").as_str().unwrap_or("").to_string();
        let found = self.disks()?;
        // the plan's disks as they are now, the one of / first (one alone, unless partitions were chosen by hand on more)
        let mut chosen: Vec<Disk> = vec![];
        for path in crate::plan::disk_paths(p) {
            let Some(d) = found.iter().find(|d| d.path.as_str() == Some(path)) else {
                return stop(format!(
                    "can't install on {path} (it's missing, isn't a disk, is read-only, or is the {name} USB stick \
                                     itself)"
                ));
            };
            chosen.push(d.clone());
        }
        // the disk that was chosen, not one that has taken its name since (another stick in its place, say)
        for (changes, d) in on_disks(p).zip(&chosen) {
            if changes.at("seen").as_str().is_some_and(|seen| seen != d.seen) {
                return stop(format!(
                    "{} isn't the same as when you chose it. It's a different disk, or what's on it has changed. Nothing was changed. \
                     Check the disks again",
                    d.path.py_str()
                ));
            }
        }
        self.gpt = chosen.iter().filter(|d| d.table.as_str() == Some("gpt")).map(|d| d.path.py_str()).collect();
        self.close_left_open(p)?;
        if !chosen[0].big_enough {
            return stop(format!("{disk} is too small. {name} needs at least {} GB", floor_div(self.os.min_bytes, GIB)?));
        }
        if p.at("mode").as_str() == Some("erase") {
            let mounted = self.capture(&["lsblk", "-nr", "-o", "MOUNTPOINTS", &disk], true)?;
            if !pycompat::split(&mounted).is_empty() {
                return stop(format!("something on {disk} is in use (mounted). Close it first"));
            }
            if self.sys.held(&disk) {
                return stop(in_use(&disk));
            }
        } else {
            // Windows' partition to be shrunk (YGG-309): read again as root now, before anything on the disk changes
            for (changes, d) in on_disks(p).zip(chosen.iter_mut()) {
                let Some(dev) = changes.at("shrink").at("part").as_str() else { continue };
                let q = d.partitions.iter_mut().find(|q| q.path.as_str() == Some(dev) && q.fstype.as_str() == Some("ntfs"));
                if let Some(q) = q.filter(|q| !q.mounted) {
                    self.say("INFO", &format!("checking Windows' partition {dev} before shrinking it (ntfsresize --info)"))?;
                    q.ntfs = Some(self.ntfs_state(dev)?);
                }
            }
            for (changes, d) in on_disks(p).zip(chosen.iter_mut()) {
                if changes.at("new_table").truthy() || !changes.at("create").truthy() {
                    continue;
                }
                match d.table.as_str() {
                    Some("dos") => {
                        let deleted = changes.at("delete").as_list().unwrap_or(&[]);
                        d.mbr = Some(self.mbr(d, |n| deleted.iter().any(|x| x.whole() == Some(n)))?);
                    }
                    // (a table made on a disk with large blocks can begin tens of MB into it)
                    Some("gpt") => {
                        let table = self.sfdisk_table(d.path.as_str().unwrap_or(""))?;
                        d.first_usable = get(&table, "firstlba")?.and_then(Py::whole).map(|first| first * d.sector);
                    }
                    _ => {}
                }
            }
            self.look_into_kept(p, &mut chosen)?;
            if let Some(problem) = manual_fits(p, &chosen, self.os.boot_loader)? {
                return stop(problem);
            }
            // what something holds refuses its change, and by then others could have been changed
            for dev in to_be_free(p, &chosen) {
                if self.sys.held(&dev) {
                    return stop(in_use(&dev));
                }
            }
            self.kept_fat_can_be_checked(p, &chosen)?;
        }
        // Secure Boot's state, for the log (YGG-266): reported only, the install does the same either way
        let secure_boot = yggdrasil_conf::secure_boot::state(std::path::Path::new(&format!("{}/efivars", self.host.efi)));
        self.say("INFO", secure_boot.words())
    }

    /// Closes what an earlier try of this installer left open (one that was killed, say): it holds its disk, which cannot be changed then, or
    /// a name that the new system needs. One that is in use stays open: that stops the install here when the plan P needs its name, and
    /// when it is on a disk that P changes the look at those does (`held`).
    fn close_left_open(&mut self, p: &Py) -> R<()> {
        let mut open = py::listdir(&format!("{}/mapper", self.host.dev)).unwrap_or_default();
        open.retain(|name| is_crypt_name(&self.os.id, &self.os.mapper, name));
        open.sort();
        let uses = p.at("use").as_list().unwrap_or(&[]).iter();
        let encrypt = p.at("encrypt").truthy();
        let opened = |u: &Py| (encrypt && u.at("format").truthy()) || crate::plan::kept_password(u).is_some();
        let uses = uses.map(|u| (u.at("mount").as_str().unwrap_or(""), opened(u)));
        let needed = crypt_names(&self.os.id, &self.os.mapper, uses.chain([("/", encrypt && p.at("mode").as_str() == Some("erase"))]));
        for name in open {
            if self.run(&strings(&["cryptsetup", "close", &name]), None, false)?.code == 0 {
                self.say("INFO", &format!("closed {name}, an encrypted partition that was still open"))?;
            } else if needed.contains(&Some(name.clone())) {
                return stop(format!(
                    "an encrypted partition is open and in use as {name}, a name the new system needs. Nothing was changed. Close \
                     whatever is using it, or restart your computer, then install again"
                ));
            }
        }
        Ok(())
    }

    /// Opens each encrypted partition that the plan keeps with the password typed for it, without writing, and looks what is inside: `disks` has
    /// that afterwards, so that the plan is judged by it. Then it is closed again. A wrong password stops the install here.
    fn look_into_kept(&mut self, p: &Py, disks: &mut [Disk]) -> R<()> {
        for u in p.at("use").as_list().unwrap_or(&[]) {
            let Some(password) = crate::plan::kept_password(u) else { continue };
            let (dev, role) = (u.at("part").as_str().unwrap_or(""), u.at("mount").as_str().unwrap_or(""));
            // (one that is not there, or is mounted: `manual_fits` says so)
            let part = disks.iter_mut().flat_map(|d| d.partitions.iter_mut().rev()).find(|q| q.path.as_str() == Some(dev));
            let Some(part) = part.filter(|q| !q.mounted) else { continue };
            if part.fstype.as_str() != Some("crypto_LUKS") {
                return stop(format!("{dev} isn't encrypted, but a password was entered for it. Check the disks again"));
            }
            if self.sys.held(dev) {
                return stop(in_use(dev));
            }
            let slots = self.key_slots(dev)?;
            if slots.as_ref().is_some_and(crate::key_slots::Header::unfinished) {
                return stop(format!(
                    "the re-encryption of {dev} isn't finished. Nothing has been changed. Finish it first (cryptsetup reencrypt \
                     --resume-only {dev}), and don't remove any of its keys until then. Then install again"
                ));
            }
            if p.at("encrypt").truthy() && !self.has_room(dev, slots)? {
                return stop(format!(
                    "{dev} doesn't have room for another key. To keep it as {role}, remove a key or token you don't need (cryptsetup \
                     luksKillSlot, cryptsetup token remove)"
                ));
            }
            let Some(name) = crypt_names(&self.os.id, &self.os.mapper, [(role, true)].into_iter()).remove(0) else { continue };
            self.open_kept(dev, role, &name, password, &["--readonly"])?;
            let inside = self.capture(&["blkid", "-s", "TYPE", "-o", "value", &format!("{MAPPER}{name}")], false);
            self.run(&strings(&["cryptsetup", "close", &name]), None, true)?;
            let inside = pycompat::strip(&inside?).to_string();
            // (no advice to format it: it opened, so somebody's files are in there)
            if crate::disks::kept_problem(dev, &inside, role).is_some() {
                let what = if inside.is_empty() { "no known file system" } else { &inside };
                return stop(format!("{dev} was unlocked, but what's inside can't be used as {role} ({what}). Choose another partition"));
            }
            part.fstype = s(&inside);
        }
        Ok(())
    }

    /// Opens the encrypted partition `dev`, kept as `role`, with the password typed for it. (`--key-file -`: all of standard input is the
    /// password, as it is. `--disable-external-tokens`: the TPM or a security key could open it whatever was typed.)
    fn open_kept(&mut self, dev: &str, role: &str, name: &str, password: &str, how: &[&str]) -> R<()> {
        let argv = [&["cryptsetup", "open", "--disable-external-tokens"], how, &["--key-file", "-", dev, name]].concat();
        let r = self.run(&strings(&argv), Some(password), false)?;
        match r.code {
            0 => Ok(()),
            WRONG_PASSWORD => stop(format!("the password you entered for {dev} ({role}) doesn't unlock it")),
            _ => stop(format!("couldn't unlock {dev} ({role}). cryptsetup said: {}", tail_chars(pycompat::strip(&r.stderr), 400))),
        }
    }

    /// The key slots and tokens of the encrypted partition `dev`; None for LUKS1, which has no tokens.
    fn key_slots(&mut self, dev: &str) -> R<Option<crate::key_slots::Header>> {
        let r = self.run(&strings(&["cryptsetup", "luksDump", "--dump-json-metadata", dev]), None, false)?;
        Ok(crate::key_slots::Header::read(&r.stdout).filter(|_| r.code == 0))
    }

    /// Marks `slot` of the encrypted partition `dev` as a key file's, with the key that is in it now. Nothing else tells it from others
    /// (systemd-cryptenroll makes a recovery key's with 1000 rounds of PBKDF2 too): a later install that keeps the partition may remove the
    /// slots marked so, whose keys went with the old /, and no other.
    fn mark_slot(&mut self, dev: &str, slot: &str) -> R<()> {
        let slots = self.key_slots(dev)?;
        let Some(salt) = slots.as_ref().and_then(|slots| slots.salt(slot)) else {
            return stop(format!("couldn't find the key created for {dev} in its header"));
        };
        self.run(&strings(&["cryptsetup", "token", "import", dev]), Some(&crate::key_slots::mark(slot, salt)), true)?;
        Ok(())
    }

    /// Whether the encrypted partition `dev` with these `slots` (None: LUKS1) has room for another key.
    fn has_room(&mut self, dev: &str, slots: Option<crate::key_slots::Header>) -> R<bool> {
        if let Some(slots) = slots {
            return Ok(slots.free().is_some());
        }
        // LUKS1: eight slots, each "Key Slot 0: ENABLED" or DISABLED
        let dump = self.capture(&["cryptsetup", "luksDump", dev], false)?;
        Ok(dump.lines().filter(|l| l.starts_with("Key Slot ") && l.ends_with(": ENABLED")).count() < 8)
    }

    /// Opens an encrypted partition that is kept, and when the new system is encrypted (`with_key`) gives it a key file of this system in a
    /// slot of its own. In one that is not encrypted anyone with the disk could read such a file: there each start asks for the password.
    fn keep_encrypted(&mut self, dev: &str, role: &str, name: &str, password: &str, with_key: bool) -> R<Kept> {
        self.open_kept(dev, role, name, password, &[])?;
        self.opened.push((name.to_string(), dev.to_string()));
        let mut slot = String::new();
        if with_key {
            let key = self.new_key_file(name)?;
            let free = self.key_slots(dev)?.and_then(|slots| slots.free());
            let mut add = strings(&["cryptsetup", "luksAddKey", "--batch-mode", "--pbkdf", "pbkdf2", "--pbkdf-force-iterations", "1000"]);
            if let Some(free) = &free {
                add.extend(strings(&["--new-key-slot", free]));
            }
            add.extend(strings(&["--key-file", "-", dev, &key]));
            self.was_changed(dev);
            self.run(&add, Some(password), true)?;
            if let Some(free) = free {
                let marked = self.mark_slot(dev, &free);
                if marked.is_err() {
                    // a slot without its mark would stay for good: no later install could tell whose it is
                    self.run(&strings(&["cryptsetup", "luksRemoveKey", "--batch-mode", "--key-file", &key, dev]), None, false)?;
                    marked?;
                }
                slot = free;
            }
        }
        self.say("INFO", &format!("{role} ({dev}) is kept as it is. It was already encrypted"))?;
        Ok(Kept { role: role.into(), dev: dev.into(), name: name.into(), password: password.into(), slot })
    }

    /// The end of step 10: the keys that earlier systems had for the partitions kept go, as they went with the old /, and no one has them. Only
    /// a slot that an install marked as its key file's, with the same key in it, and only when the typed password does not open it, so that this
    /// is always left. The system is complete by now: what fails here is said, and stops nothing.
    fn old_keys_go(&mut self, kept: &[Kept]) -> R<()> {
        for k in kept {
            // (a label that is not an installer's is somebody's own: another system may find the partition by it)
            let label = self.crypt_label(&k.name);
            let has = self.capture(&["blkid", "-s", "LABEL", "-o", "value", &k.dev], false)?;
            let has = pycompat::strip(&has);
            let slots = self.key_slots(&k.dev)?;
            // (LUKS1 has no label)
            if slots.is_some() && has != label && (has.is_empty() || has.ends_with("-crypt")) {
                self.run(&strings(&["cryptsetup", "config", "--label", &label, &k.dev]), None, false)?;
            }
            let marked = slots.map(|slots| slots.marked(&k.slot)).unwrap_or_default();
            let (mut gone, mut left) = (0, 0);
            for old in &marked {
                if let Some(slot) = &old.slot {
                    let how = ["--test-passphrase", "--disable-external-tokens", "--key-slot", slot, "--key-file", "-", &k.dev];
                    let test = strings(&[&["cryptsetup", "open"], &how[..]].concat());
                    if self.run(&test, Some(&k.password), false)?.code != WRONG_PASSWORD {
                        left += 1;
                        continue;
                    }
                    let kill = strings(&["cryptsetup", "luksKillSlot", "--batch-mode", "--key-file", "-", &k.dev, slot]);
                    if self.run(&kill, Some(&k.password), false)?.code != 0 {
                        self.say("WARN", &format!("couldn't remove an earlier system's key for {} ({})", k.role, k.dev))?;
                        left += 1;
                        continue;
                    }
                    gone += 1;
                }
                self.run(&strings(&["cryptsetup", "token", "remove", "--token-id", &old.token, &k.dev]), None, false)?;
            }
            let said = match (gone, left) {
                (0, 0) => "none of its keys definitely belongs to an earlier system, so none were removed",
                (_, 0) => "an earlier system's key for it was removed",
                _ => "an earlier system's key may still unlock it",
            };
            self.say("INFO", &format!("{} ({}): {said}", k.role, k.dev))?;
        }
        Ok(())
    }

    /// The LUKS label of the partition opened as `name`: the system's name, and what it is for when it is not /.
    fn crypt_label(&self, name: &str) -> String {
        let role = name.strip_prefix(&self.os.id).filter(|_| name != self.os.mapper).unwrap_or("");
        format!("{}{role}-crypt", self.os.name.replace(' ', "_"))
    }

    /// Whether the check that `format_and_mount` gives each FAT file system the plan keeps on its DISKS comes to its end. On one kind of
    /// damage it does not for hours (the name of a folder is there, its content is not, and what stood there before is taken for thousands
    /// of names), and it cannot be ended there, as it may be writing. So the same check is made here without writing, which can be.
    fn kept_fat_can_be_checked(&mut self, p: &Py, disks: &[Disk]) -> R<()> {
        for u in p.at("use").as_list().unwrap_or(&[]).iter().filter(|u| *u.at("format") == Py::None) {
            let dev = u.at("part").as_str().unwrap_or("");
            // (a number given twice keeps the last partition, as in `manual_fits`)
            let kept = disks.iter().flat_map(|d| d.partitions.iter().rev()).find(|q| q.path.as_str() == Some(dev));
            if kept.is_none_or(|q| q.fstype.as_str() != Some("vfat")) {
                continue;
            }
            if self.run(&strings(&["timeout", FAT_LOOK, "fsck.fat", "-n", dev]), None, false)?.code == TIMED_OUT {
                return stop(format!(
                    "checking the file system on {dev} didn't finish within a minute, so it's probably damaged. Nothing has been \
                     changed. Repair it from the system that uses it, choose another partition, or format this one (anything that \
                     starts from it won't start anymore)"
                ));
            }
        }
        Ok(())
    }

    fn partition(&mut self, disk: &str) -> R<(String, String)> {
        self.run(&strings(&["wipefs", "-a", disk]), None, true)?;
        // GPT: the EFI system partition (1 GiB with GRUB; with systemd-boot 2 GiB, as it holds /boot), the rest for the system
        let esp = match self.os.boot_loader {
            Loader::Grub => "1GiB".to_string(),
            Loader::SystemdBoot => format!("{}GiB", crate::esp::ERASE_ESP / GIB),
        };
        let layout = format!("label: gpt\nsize={esp}, type=uefi, name=EFI\ntype=linux, name={}\n", self.os.name.replace(' ', "_"));
        self.run(&strings(&["sfdisk", "--wipe", "always", "--wipe-partitions", "always", disk]), Some(&layout), true)?;
        self.settle()?;
        let (esp, root) = (part(disk, 1), part(disk, 2));
        self.wait_for(&[esp.clone(), root.clone()])?;
        Ok((esp, root))
    }

    /// sfdisk -J's partition table.
    fn sfdisk_table(&mut self, disk: &str) -> R<Py> {
        let text = self.capture(&["sfdisk", "-J", disk], true)?;
        let v = loads(&text, OTHER_NESTING).or_else(|_| {
            crash(if text.is_empty() { "Expecting value: line 1 column 1 (char 0)" } else { "sfdisk's output is not JSON" })
        })?;
        Ok(index(&v, "partitiontable")?.clone())
    }

    /// What only root sees of the MBR table of D: where the extended partition ends, unless it `goes`, and the size of a sector.
    pub(crate) fn mbr(&mut self, d: &Disk, goes: impl Fn(i128) -> bool) -> R<crate::disks::Mbr> {
        let table = self.sfdisk_table(d.path.as_str().unwrap_or(""))?;
        let sector = to_int(get(&table, "sectorsize")?.unwrap_or(&Py::Int(Int::new(512))))?.value;
        let kept = d.partitions.iter().find(|q| crate::disks::is_extended(q.number.value, q.size.value) && !goes(q.number.value));
        let mut extended_end = None;
        for q in iterate(get(&table, "partitions")?.unwrap_or(&Py::List(vec![])))? {
            let start = to_int(index(&q, "start")?)?.value * sector;
            if kept.is_some_and(|k| k.start.value == start) {
                extended_end = Some(start + to_int(index(&q, "size")?)?.value * sector);
                break;
            }
        }
        Ok(crate::disks::Mbr { sector, extended_end })
    }

    /// Which disk of a plan with more than one `dev` is, or is on, also when it is an opened encryption's name. None with one disk.
    fn disk_with(&self, dev: &str) -> Option<String> {
        let dev = self.opened.iter().find(|(name, _)| dev.strip_prefix(MAPPER) == Some(name)).map_or(dev, |(_, part)| part);
        let disks: Vec<&str> = self.disks.iter().map(String::as_str).collect();
        let on = disks.iter().copied().find(|d| *d == dev).or_else(|| disk_of(dev, &disks));
        on.or(disks.first().copied()).map(str::to_string)
    }

    /// `done` with a failure's words made whole in a plan with more than one disk: which one it was (`disk_with`) and whether others had
    /// been changed by then.
    fn on_disk<T>(&self, dev: &str, done: R<T>) -> R<T> {
        let (Err(Fail::Stop(why)), Some(disk)) = (&done, self.disk_with(dev)) else { return done };
        let disks = &self.disks;
        let others: Vec<&str> = self.changed.iter().map(String::as_str).filter(|d| *d != disk).collect();
        let others = match others[..] {
            [] if disks.len() == 2 => "nothing on the other disk was changed".to_string(),
            [] => "nothing on the other disks was changed".to_string(),
            _ => format!("{} had already been changed", others.join(" and ")),
        };
        stop(format!("{why} (on {disk}; {others})"))
    }

    /// The disk that `dev` is, or is on, was changed.
    fn was_changed(&mut self, dev: &str) {
        if let Some(disk) = self.disk_with(dev).filter(|disk| !self.changed.contains(disk)) {
            self.changed.push(disk);
        }
    }

    /// Carries out the partitioning of a manual plan: the partitions made, ("new:id", their device). On several disks (YGG-310) Windows'
    /// partitions are shrunk first, what is likeliest to be refused (each one's dry run before the first is shrunk), then the partition tables change, that of the disk of / first. A
    /// failure then says on which disk it was and which others had been changed.
    fn manual_partition(&mut self, p: &Py) -> R<Vec<(String, Py)>> {
        let paths = crate::plan::disk_paths(p);
        if paths.len() > 1 {
            self.disks = strings(&paths);
        }
        // every check that changes nothing, then every Windows shrunk, then the tables
        let mut shrinks = vec![];
        for (changes, disk) in on_disks(p).zip(paths.iter().copied()) {
            let looked = self.shrink_wanted(changes, disk);
            shrinks.extend(self.on_disk(disk, looked)?.map(|shrink| (disk, shrink)));
        }
        for (disk, (n, dev, size, sector)) in shrinks {
            let done = self.shrink_ntfs(disk, n, dev, size, sector);
            self.on_disk(disk, done)?;
            self.was_changed(disk);
            self.settle()?;
        }
        let mut made = vec![];
        for (changes, disk) in on_disks(p).zip(paths.iter().copied()) {
            let done = self.change_table(changes, disk, p.at("encrypt").truthy(), &mut made);
            if self.on_disk(disk, done)? {
                self.was_changed(disk);
            }
        }
        self.types_of_kept(p, &paths)?;
        self.settle()?;
        // every partition the plan uses, kept or made, before anything is formatted or mounted
        let mut used: Vec<String> = vec![];
        for u in p.at("use").as_list().unwrap_or(&[]) {
            let name = u.at("part").as_str().unwrap_or("");
            let node = match made.iter().find(|(k, _)| k == name) {
                Some((_, dev)) => dev.as_str().unwrap_or(""),
                None => name,
            };
            if node.starts_with("/dev/") && !used.iter().any(|x| x == node) {
                used.push(node.to_string());
            }
        }
        for node in used {
            let done = self.wait_for(std::slice::from_ref(&node));
            self.on_disk(&node, done)?;
        }
        Ok(made)
    }

    /// Windows' partition to be shrunk on DISK (YGG-309), when the plan's `changes` there say so, after ntfsresize's dry run: its number,
    /// its device, its new size and the disk's sector size.
    fn shrink_wanted<'p>(&mut self, changes: &'p Py, disk: &str) -> R<Option<(u32, &'p str, i128, i128)>> {
        let Some(dev) = changes.at("shrink").at("part").as_str() else { return Ok(None) };
        let size = changes.at("shrink").at("size").whole().unwrap_or(0);
        let Ok(n) = number_of(dev).parse::<u32>() else {
            return stop(format!("{dev} doesn't have a partition number"));
        };
        let table = self.sfdisk_table(disk)?;
        let ss = to_int(get(&table, "sectorsize")?.unwrap_or(&Py::Int(Int::new(512))))?.value;
        self.shrink_dry_run(dev, size, ss)?;
        Ok(Some((n, dev, size, ss)))
    }

    /// The partition table of DISK changed as the plan's `changes` there say: made new, or partitions deleted, then the new partitions,
    /// which go to `made`. Whether anything was changed.
    fn change_table(&mut self, changes: &Py, disk: &str, encrypt: bool, made: &mut Vec<(String, Py)>) -> R<bool> {
        // a number given twice is deleted once
        let mut numbers: Vec<Int> = changes
            .at("delete")
            .as_list()
            .unwrap_or(&[])
            .iter()
            .filter_map(|n| if let Py::Int(i) = n { Some(i.clone()) } else { None })
            .collect();
        let creates = changes.at("create").as_list().unwrap_or(&[]);
        let new_table = changes.at("new_table").truthy();
        if !new_table && numbers.is_empty() && creates.is_empty() {
            return Ok(false);
        }
        if new_table {
            self.run(&strings(&["wipefs", "-a", disk]), None, true)?;
            self.run(&strings(&["sfdisk", "--wipe", "always", disk]), Some("label: gpt\n"), true)?;
        } else {
            numbers.sort_by(|a, b| (b.value, b.text.len(), &b.text).cmp(&(a.value, a.text.len(), &a.text)));
            numbers.dedup();
            for n in numbers {
                self.run(&strings(&["sfdisk", "--delete", disk, &n.text]), None, true)?;
            }
        }
        self.settle()?;
        let table = self.sfdisk_table(disk)?;
        let ss = to_int(get(&table, "sectorsize")?.unwrap_or(&Py::Int(Int::new(512))))?.value;
        for c in creates {
            let start = floor_div(c.at("start").whole().unwrap_or(0), ss)?;
            let kind = match c.at("kind").as_str() {
                Some("efi") => "uefi",
                Some("xbootldr") => crate::disks::XBOOTLDR,
                // (an encrypted one has the plain type: `types_of_kept`)
                Some("swap") if !encrypt => "swap",
                _ => "linux",
            };
            let size = floor_div(c.at("size").whole().unwrap_or(0), ss)?;
            self.run(&strings(&["sfdisk", "--append", disk]), Some(&format!("start={start}, size={size}, type={kind}\n")), true)?;
            self.settle()?;
            let table = self.sfdisk_table(disk)?;
            let mut node = None;
            for q in iterate(get(&table, "partitions")?.unwrap_or(&Py::List(vec![])))? {
                if to_int(index(&q, "start")?)?.value == start {
                    node = Some(index(&q, "node")?.clone());
                    break;
                }
            }
            let Some(node) = node.filter(Py::truthy) else {
                return stop("couldn't find the new partition after creating it");
            };
            if let Some(n) = node.as_str() {
                self.wait_for(&[n.to_string()])?;
            }
            made.push((format!("new:{}", c.at("id").as_str().unwrap_or("")), node));
        }
        Ok(true)
    }

    /// Gives existing partitions their type where the plan formats them for a role that needs one, each on its disk.
    fn types_of_kept(&mut self, p: &Py, paths: &[&str]) -> R<()> {
        // an existing partition chosen as the EFI partition and formatted gets the EFI type, so firmware looks there; one chosen
        // as the boot partition gets XBOOTLDR's, which is how systemd-boot and bootctl find it: without it the new system would
        // not start, so a failure stops the install
        for u in p.at("use").as_list().unwrap_or(&[]) {
            let partname = index(u, "part")?.as_str().unwrap_or("").to_string();
            let mount = index(u, "mount")?.as_str();
            let typed = crate::plan::kept_password(u).is_some();
            let kind = match mount {
                Some(ESP_ROLE) => "uefi",
                Some(BOOT_ROLE) => crate::disks::XBOOTLDR,
                // to be encrypted, or encrypted and kept: with the type of a home, server data or swap partition, systemd would open it by itself as well,
                // under a name of its own and with a question for its password (systemd-gpt-auto-generator, which looks at a GPT only)
                Some(_)
                    if (p.at("encrypt").truthy() || typed)
                        && disk_of(&partname, paths).is_some_and(|d| self.gpt.iter().any(|g| g == d)) =>
                {
                    "linux"
                }
                _ => continue,
            };
            if (index(u, "format")?.truthy() || typed) && !partname.starts_with("new:") {
                let Some(disk) = disk_of(&partname, paths) else {
                    return stop(format!("{partname} doesn't have a partition number"));
                };
                let argv = strings(&["sfdisk", "--part-type", disk, number_of(&partname), kind]);
                let done = self.run(&argv, None, kind != "uefi");
                self.on_disk(disk, done)?;
                self.was_changed(disk);
            }
        }
        Ok(())
    }

    /// Encrypts the partition `dev` and opens it as `name`: its key file, and the disk's `password` as a second way in. Returns the
    /// opened device.
    fn encrypt(&mut self, dev: &str, name: &str, password: Option<&str>) -> R<String> {
        // The old contents first: luksFormat writes only its header, and mkfs's TRIM inside the encryption does not reach
        // the drive, so whatever was on the partition before stayed readable on the raw disk. A drive without discard (a
        // hard disk) keeps it; that is said, and the install goes on.
        let r = self.run(&strings(&["blkdiscard", "-f", dev]), None, false)?;
        if r.code == 0 {
            self.say("INFO", &format!("the old contents of {dev} were discarded before encrypting"))?;
        } else {
            self.say("INFO", &format!("the drive doesn't support discarding, so the old contents of {dev} stay under the encryption"))?;
        }
        // LUKS2, two key slots, the key file's first. Slot 0 opens with a random key file: 32768 random bits, so PBKDF2 at its
        // minimum of 1000 rounds (made in 0.05 s, opened at once). No guessing cost helps a key nobody can guess. Slot 1 is the
        // password: Argon2id, so every guess at a stolen disk's password costs memory as well as time, calibrated by cryptsetup
        // to 2 s while the processor is idle (before the copy).
        // GRUB: the start-up image carries the key file, so the password is typed once (in GRUB; with the password slot first
        // that unlock took 4 s). GRUB tries the typed password on slot 0 first, which fails in milliseconds; an Argon2id slot 0
        // would add its whole cost in GRUB and again in the start-up image. The password's slot has one thread and at most
        // 512 MiB (cryptsetup lowers it where too little memory is free). GRUB (2.14 and later) runs Argon2 on one thread:
        // measured in a VM on my PC (GRUB 2.16, KVM), this slot opened in 3.5 s, also with 1 GB of memory; PBKDF2 at 2 s in
        // 3.9 s; cryptsetup's default Argon2id (four threads, 1 GiB) 10.6 s.
        // systemd-boot: only the start-up image asks for the password (sd-encrypt, from /etc/crypttab), so its slot has
        // cryptsetup's own threads and memory (up to four and 1 GiB). The key file is the install's own: it opens the disk
        // until the end of step 9, when its slot is removed (`remove_install_key`), and never goes into the new system.
        // Every other partition is opened by its key file at each start, from the opened / (`encryption_setup`): slot 0 stays. The
        // password's slot there opens it when / is lost or another system is installed, never at a start, so it has cryptsetup's own
        // threads and memory with either boot loader. Swap has none: nothing on it is worth opening elsewhere.
        let system = name == self.os.mapper;
        let key = self.new_key_file(name)?;
        let label = self.crypt_label(name);
        self.run(
            &strings(&[
                "cryptsetup",
                "luksFormat",
                "--batch-mode",
                "--type",
                "luks2",
                "--pbkdf",
                "pbkdf2",
                "--pbkdf-force-iterations",
                "1000",
                "--label",
                &label,
                "--key-file",
                &key,
                dev,
            ]),
            None,
            true,
        )?;
        if !system {
            self.mark_slot(dev, "0")?;
        }
        if let Some(password) = password {
            let mut add = strings(&["cryptsetup", "luksAddKey", "--batch-mode", "--pbkdf", "argon2id"]);
            if system && self.os.boot_loader == Loader::Grub {
                add.extend(strings(&["--pbkdf-parallel", "1", "--pbkdf-memory", "524288"]));
            }
            add.extend(strings(&["--iter-time", "2000", "--key-file", &key, dev, "-"]));
            self.run(&add, Some(password), true)?;
        }
        self.run(&strings(&["cryptsetup", "open", "--key-file", &key, dev, name]), None, true)?;
        self.opened.push((name.to_string(), dev.to_string()));
        Ok(format!("{MAPPER}{name}"))
    }

    pub(crate) fn uuid_of(&mut self, dev: &str) -> R<String> {
        Ok(pycompat::strip(&self.capture(&["blkid", "-s", "UUID", "-o", "value", dev], true)?).to_string())
    }

    /// How /etc/fstab names the file system on DEV. An encrypted partition goes by its name once it is opened, which nothing else has: a
    /// UUID can be given to a USB stick as well, and udev's link of that name then leads to whichever of the two it saw last.
    fn in_fstab(&mut self, dev: &str) -> R<String> {
        if self.opened.iter().any(|(name, _)| dev.strip_prefix(MAPPER) == Some(name)) {
            return Ok(dev.to_string());
        }
        Ok(format!("UUID={}", self.uuid_of(dev)?))
    }

    /// uses: (device, role, file system to make or None to keep); a role is the mount point, but for the EFI partition's (the
    /// layout's `esp`). Formats, mounts / first and the rest under it. A new btrfs / gets the subvolumes (@home only when /home
    /// has no partition of its own). Returns the fstab lines.
    fn format_and_mount(&mut self, uses: &[Use]) -> R<Vec<String>> {
        let default_label: String = self.os.name.replace(' ', "_").chars().take(16).collect();
        for (dev, mount, fmt) in uses {
            if let Some(fmt) = fmt.as_deref().filter(|f| !f.is_empty()) {
                let mut argv = strings(MKFS.iter().find(|(k, _)| *k == fmt).map(|(_, a)| *a).unwrap_or(&[]));
                argv.push(LABELS.iter().find(|(m, _)| m == mount).map_or(default_label.clone(), |(_, l)| l.to_string()));
                argv.push(arg(dev)?);
                let dev = dev.as_str().unwrap_or("");
                self.was_changed(dev);
                let done = self.run(&argv, None, true);
                self.on_disk(dev, done)?;
            }
        }
        let (root_dev, _, root_fs) = uses.iter().find(|u| u.1 == "/").cloned().unwrap();
        let root_dev = arg(&root_dev)?;
        let own_home = uses.iter().any(|u| u.1 == "/home");
        let target = self.os.target.clone();
        py::makedirs(&target)?;
        let mut fstab = vec![];
        if root_fs.as_deref() == Some("btrfs") {
            let subs: Vec<(&str, &str)> = SUBVOLUMES.iter().copied().filter(|(_, w)| !(*w == "home" && own_home)).collect();
            let done = self.run(&strings(&["mount", &root_dev, &target]), None, true);
            self.on_disk(&root_dev, done)?;
            self.mounted.push(target.clone());
            for (sub, _) in &subs {
                let done = self.run(&strings(&["btrfs", "subvolume", "create", &format!("{target}/{sub}")]), None, true);
                self.on_disk(&root_dev, done)?;
            }
            self.run(&strings(&["umount", &target]), None, true)?;
            let opts = "compress=zstd:1,noatime";
            let root = self.in_fstab(&root_dev)?;
            for (sub, place) in &subs {
                let dst = py::join(&target, place);
                py::makedirs(&dst)?;
                let done = self.run(&strings(&["mount", "-o", &format!("{opts},subvol={sub}"), &root_dev, &dst]), None, true);
                self.on_disk(&root_dev, done)?;
                fstab.push(format!("{root} /{place} btrfs {opts},subvol=/{sub} 0 0"));
            }
        } else {
            let done = self.run(&strings(&["mount", &root_dev, &target]), None, true);
            self.on_disk(&root_dev, done)?;
            self.mounted.push(target.clone());
            let root = self.in_fstab(&root_dev)?;
            fstab.push(format!("{root} / {} noatime 0 1", root_fs.unwrap_or_default()));
        }
        let layout = self.layout;
        let mut rest: Vec<&Use> = uses.iter().filter(|u| u.1 != "/" && u.1 != "swap").collect();
        rest.sort_by_key(|u| layout.mount_of(&u.1).matches('/').count());
        for (dev, role, fmt) in rest {
            let mount = layout.mount_of(role);
            let dev = arg(dev)?;
            let dst = format!("{target}{mount}");
            py::makedirs(&dst)?;
            let fs = match fmt.as_deref().filter(|f| !f.is_empty()) {
                Some(f) => f.to_string(),
                None => {
                    let kept = pycompat::strip(&self.capture(&["blkid", "-s", "TYPE", "-o", "value", &dev], true)?).to_string();
                    // The check that each start of the new system gives it (fstab's last field), before anything is written to it. On a
                    // FAT file system that a power cut has damaged, two files can have the same clusters, and the check cuts one of
                    // them short: that must not be one that the install has written. (It ends with 1 for small things too.) Step 1 has
                    // seen that it comes to its end (`kept_fat_can_be_checked`).
                    if kept == "vfat" {
                        self.run(&strings(&["fsck.fat", "-a", &dev]), None, false)?;
                    }
                    kept
                }
            };
            let done = self.run(&strings(&["mount", &dev, &dst]), None, true);
            self.on_disk(&dev, done)?;
            self.mounted.push(dst.clone());
            // FAT keeps no owner or mode of its own: only root reads the EFI partition and the boot partition
            let opts = if role == ESP_ROLE || role == BOOT_ROLE {
                "umask=0077"
            } else if fs == "btrfs" {
                "compress=zstd:1,noatime"
            } else {
                "noatime"
            };
            let named = self.in_fstab(&dev)?;
            fstab.push(format!("{named} {mount} {fs} {opts} 0 {}", if fs == "btrfs" { 0 } else { 2 }));
        }
        for (dev, mount, _) in uses {
            if mount == "swap" {
                let named = self.in_fstab(&arg(dev)?)?;
                fstab.push(format!("{named} none swap defaults 0 0"));
            }
        }
        Ok(fstab)
    }

    /// unsquashfs, with its percentage turned into INFO lines every 10%. It takes minutes, so it does not wait for the step's end
    /// when the window was closed (`hung_up`): the program is ended at once (YGG-301).
    fn copy_system(&mut self) -> R<()> {
        let argv = strings(&["unsquashfs", "-f", "-percentage", "-d", &self.os.target, &self.os.sfs]);
        let mut last: i128 = -10;
        let hung_up = self.hung_up.clone();
        let look = hung_up.as_ref().map(|_| CLOSED_LOOK_MS);
        let (code, err) = if self.progress.is_some() {
            // the second time, in the followed step (updates that broke off, `new_system`): its lines say how far it is, and the
            // whole plan has come, so nobody closes the window on it
            let r = self.followed(&argv)?;
            (r.code, r.stderr)
        } else {
            self.sys.stream(&argv, look, &mut |line| {
                if is_set(&hung_up) {
                    return stop(
                        "stopped while copying the system because the installer was closed before it got the rest of your \
                                 choices",
                    );
                }
                let line = pycompat::strip(line.unwrap_or(""));
                if pycompat::isdigit(line) {
                    let n = pycompat::int(line)
                        .ok_or_else(|| Fail::Crash(format!("invalid literal for int() with base 10: {}", pycompat::repr(line))))?;
                    if n >= last + 10 {
                        last = n;
                        return Ok(Some(format!("INFO copied {last}%")));
                    }
                }
                Ok(None)
            })?
        };
        if code != 0 {
            let details = tail_chars(pycompat::strip(&err), 400);
            // (a full disk is no fault of the stick's)
            let full = err.contains("No space left on device");
            return stop(match self.stick_may_be_damaged() {
                _ if full => format!("couldn't copy the system: there isn't enough free space on the disk. unsquashfs said: {details}"),
                Some(why) => format!("couldn't copy the system: {why} unsquashfs said: {details}"),
                None => format!("couldn't copy the system. unsquashfs said: {details}"),
            });
        }
        Ok(())
    }

    /// When the copy failed and the image was read from the USB stick without its check having found it whole (YGG-281): the
    /// stick may be damaged, in plain words, and what to do. None when the check found it whole or the image was in memory
    /// (archiso's copytoram: the stick was not read).
    fn stick_may_be_damaged(&self) -> Option<String> {
        if self.os.sfs.starts_with(&format!("{}/", self.host.copytoram)) {
            return None;
        }
        let verdict = std::fs::read_to_string(py::join(&self.host.medium_check, crate::medium::VERDICT)).unwrap_or_default();
        let unchecked = match verdict.trim() {
            "good" => return None,
            v if v.starts_with("skipped") && v.contains("memory") => {
                " It couldn't be checked before installation, because that needs 2 GB more free memory than the size of the image, and \
                 your computer doesn't have that."
            }
            _ => "",
        };
        let name = &self.os.name;
        Some(format!(
            "the USB stick may be damaged, or the {name} image on it may be incomplete.{unchecked} Check the ISO file against its \
             published checksum (sha256sum or sha512sum), write the {name} ISO to the stick again (use another stick if this one is \
             old), and start installing again."
        ))
    }

    fn bind_mounts(&mut self) -> R<()> {
        // a fresh /run (the live system's would keep the new one busy at the end), with udev's part for the disk tools. The live
        // system's own are bound one way only, in the same call (--make-rslave): bind mounts are shared, and unmounting a shared
        // one at the end would unmount the live system's /dev/pts, /dev/shm ... too. A separate call afterwards could fail and
        // leave a shared one behind.
        let mounts: [(&str, &str, &[&str]); 5] = [
            ("proc", "proc", &["-t", "proc"]),
            ("sys", "sys", &["-t", "sysfs"]),
            ("/dev", "dev", &["--rbind", "--make-rslave"]),
            ("tmpfs", "run", &["-t", "tmpfs"]),
            ("/run/udev", "run/udev", &["--bind", "--make-rslave"]),
        ];
        for (src, dst, extra) in mounts {
            let d = py::join(&self.os.target, dst);
            py::makedirs(&d)?;
            if src.starts_with('/') {
                self.bound = true;
            }
            let mut argv = strings(&["mount"]);
            argv.extend(strings(extra));
            argv.extend(strings(&[src, &d]));
            self.run(&argv, None, true)?;
        }
        if py::isdir(&format!("{}/efivars", self.host.efi)) {
            let efivars = self.t("/sys/firmware/efi/efivars");
            self.run(&strings(&["mount", "-t", "efivarfs", "efivarfs", &efivars]), None, false)?;
        }
        Ok(())
    }

    fn write_fstab(&mut self, lines: &[String]) -> R<()> {
        let mut all = vec!["# Written by yggdrasil-install-system. <device> <mount point> <type> <options> <dump> <pass>".to_string()];
        all.extend_from_slice(lines);
        write_text(&self.t("/etc/fstab"), &(all.join("\n") + "\n"))
    }

    /// What the pages up to the Disk page chose: the OS's clean-up, the language, the keyboard, the font, the time zone.
    fn set_up_system(&mut self, p: &Py) -> R<()> {
        // the OS's own clean-up of everything that belongs to the live medium (live account, autologin, no-password rules ...),
        // and its kernels and start-up image presets put back
        match self.os.cleanup.clone() {
            Some(c) if py::exists(&self.t(&c)) => {
                let hooks = self.t(HOOKS);
                py::makedirs(&hooks)?;
                py::symlink("/dev/null", &py::join(&hooks, IMAGE_HOOK))?;
                let r = self.timed("the system's clean-up", |me| me.inside(&[c], None, false));
                // the mask goes whatever happened: no pacman after this one skips the image hook
                std::fs::remove_dir_all(&hooks).map_err(|e| py::oserror(&e, &hooks))?;
                let r = r?;
                self.say_warnings(&r.stdout)?;
                if r.code != 0 {
                    // as a failing program always stopped it here (its name and error output)
                    let argv = self.inside_argv(&[self.os.cleanup.clone().unwrap_or_default()]);
                    checked(&argv, r)?;
                }
            }
            _ => self.say(
                "WARN",
                "this system doesn't have a cleanup program for the installer's own settings (\"cleanup\" in its installer integration)",
            )?,
        }
        // a new machine id at first start (the medium's must not be shared)
        write_text(&self.t("/etc/machine-id"), "")?;
        // language
        let loc = p.at("locale").as_str().unwrap_or("").to_string();
        let gen = self.t("/etc/locale.gen");
        let text = if py::exists(&gen) { read_text(&gen)? } else { String::new() };
        if !has_locale_line(&text, &loc) {
            let charset = loc.split('.').nth(1).unwrap_or("UTF-8").to_string();
            let commented = line_starts(&text).into_iter().any(|i| commented_locale(&text, i, &loc).is_some());
            let text = if commented { uncomment_locale(&text, &loc) } else { format!("{text}{loc} {charset}\n") };
            write_text(&gen, &text)?;
        }
        // built only when the image does not have it (its own were built when it was made), and then only that one, not every
        // line of locale.gen; locale.gen still lists it for glibc's later updates (Labyrinth LAB-66)
        self.timed("language", |me| {
            let archive = me.inside(&strings(&["localedef", "--list-archive"]), None, false)?;
            let have = archive.code == 0 && archive.stdout.lines().any(|l| normal_locale(l.trim()) == normal_locale(&loc));
            if !have {
                let text = read_text(&gen)?;
                let charset = locale_charset(&text, &loc).unwrap_or_else(|| "UTF-8".into());
                // locale-gen's own call for one line of locale.gen
                let input = locale_input(&loc);
                let argv = ["localedef", "-i", &input, "-c", "-f", &charset, "-A", "/usr/share/locale/locale.alias", &loc];
                me.inside(&strings(&argv), None, false)?;
            }
            Ok(())
        })?;
        write_text(&self.t("/etc/locale.conf"), &format!("LANG={loc}\n"))?;
        // keyboard: the text console (its own keymap names), and the desktop (X11's setting, which Yggdrasil's session reads)
        let layout = p.at("keymap").as_str().unwrap_or("").to_string();
        let variant =
            if p.at("keymap_variant").truthy() { p.at("keymap_variant").as_str().unwrap_or("").to_string() } else { String::new() };
        let console = console_keymap(&layout, &variant, &self.os.target)?;
        let v_line = if variant.is_empty() { String::new() } else { format!("XKBVARIANT={variant}\n") };
        write_text(&self.t("/etc/vconsole.conf"), &format!("KEYMAP={console}\nXKBLAYOUT={layout}\n{v_line}"))?;
        py::makedirs(&self.t("/etc/X11/xorg.conf.d"))?;
        let v_opt = if variant.is_empty() { String::new() } else { format!("    Option \"XkbVariant\" \"{variant}\"\n") };
        write_text(
            &self.t("/etc/X11/xorg.conf.d/00-keyboard.conf"),
            &format!("Section \"InputClass\"\n    Identifier \"system-keyboard\"\n    MatchIsKeyboard \"on\"\n    Option \"XkbLayout\" \"{layout}\"\n{v_opt}EndSection\n"),
        )?;
        // the system font (the Font page): the computer's fontconfig file, which the login screen and the new account use;
        // nothing for the defaults
        let id = |k: &str| p.get(k).and_then(Py::as_str).unwrap_or("").to_string();
        let fonts = yggdrasil_conf::fonts::Prefs::from_ids(&id("font"), &id("font_mono")).unwrap_or_default();
        if yggdrasil_conf::fonts::render(&fonts).is_some() {
            let f = self.t(yggdrasil_conf::fonts::SYSTEM_PATH);
            yggdrasil_conf::fonts::save_to(std::path::Path::new(&f), &fonts).map_err(|e| py::oserror(&e, &f))?;
            self.say("INFO", &format!("system font: {}, {}", fonts.sans_choice().name, fonts.mono_choice().name))?;
        }
        // time zone and the hardware clock in UTC
        let lt = self.t("/etc/localtime");
        if py::lexists(&lt) {
            py::remove(&lt)?;
        }
        py::symlink(&format!("/usr/share/zoneinfo/{}", p.at("timezone").as_str().unwrap_or("")), &lt)?;
        self.inside(&strings(&["hwclock", "--systohc", "--utc"]), None, false)?;
        Ok(())
    }

    /// What the pages after the Disk page chose: the computer's name and the account, the saved networks, the login screen.
    fn set_up_account(&mut self, p: &Py) -> R<()> {
        // the computer's name
        let host = p.at("hostname").as_str().unwrap_or("").to_string();
        write_text(&self.t("/etc/hostname"), &format!("{host}\n"))?;
        write_text(&self.t("/etc/hosts"), &format!("127.0.0.1 localhost\n::1 localhost\n127.0.1.1 {host}.localdomain {host}\n"))?;
        // the account: an administrator through sudo (wheel); root stays locked
        let u = p.at("user");
        let login = u.at("login").as_str().unwrap_or("").to_string();
        let mut groups = vec![];
        for g in self.os.groups.clone() {
            if self.inside_code(&["getent", "group", &g])? == 0 {
                groups.push(g);
            }
        }
        let name = u.get("name").and_then(Py::as_str).unwrap_or("").to_string();
        // its number: that of the folder which it has on a /home that was kept, else one that nothing in /home has
        let homes = std::path::PathBuf::from(self.t("/home"));
        let (accounts, all_groups) = (self.plain_text("/etc/passwd")?, self.plain_text("/etc/group")?);
        // (a /home that was kept says which numbers the accounts of the earlier system had, and a /var what they left)
        let ranges = [self.plain_text("/etc/subuid")?, self.plain_text("/etc/subgid")?];
        let mut ever = Ever::read(&homes).map_err(Fail::Stop)?;
        ever.add_accounts(&accounts, [&ranges[0], &ranges[1]]);
        ever.add_traces(&homes, std::path::Path::new(&self.t("/var")));
        let before = account_number::before(&homes, &login, &accounts, &all_groups).map_err(Fail::Stop)?;
        let number = match before {
            Some(Before::Own(number)) => number,
            _ => account_number::next(&homes, &accounts, &all_groups, &ever).map_err(Fail::Stop)?,
        };
        let strangers = before.is_none() && account_number::left_behind(&homes, &accounts).map_err(Fail::Stop)?;
        // (useradd cannot make a folder where a link leads to none)
        let make = if before == Some(Before::Link) { "-M" } else { "-m" };
        let mut useradd = strings(&["useradd", make, "-G", &groups.join(","), "-s", "/bin/bash", "-c", &name, "-u", &number.to_string()]);
        let login_defs = read_plain(std::path::Path::new(&self.t("/etc/login.defs"))).ok().flatten().unwrap_or_default();
        useradd.extend(ever.options(number, [&ranges[0], &ranges[1]], &String::from_utf8_lossy(&login_defs)));
        useradd.push(login.clone());
        self.inside(&useradd, None, true)?;
        let ranges = [self.plain_text("/etc/subuid")?, self.plain_text("/etc/subgid")?];
        ever.add_accounts(&self.plain_text("/etc/passwd")?, [&ranges[0], &ranges[1]]);
        if let Err(e) = ever.write(&homes) {
            self.say("WARN", &format!("couldn't save the assigned account numbers in /home: {}", why(&e)))?;
        }
        match before {
            Some(Before::Other(number)) => self.say(
                "WARN",
                &format!(
                    "/home/{login} already existed and belongs to account number \
                                                                      {number}, which the new account can't have. To give it to the new \
                                                                      account, run as root: chown -R {login}: /home/{login}"
                ),
            )?,
            Some(Before::Link) => self.say(
                "WARN",
                &format!(
                    "/home/{login} already existed and is a link, so it stays as it is. The \
                                                             folder it points to may be missing or belong to another account. To give \
                                                             it to the new account, run as root: chown -RH {login}: /home/{login}"
                ),
            )?,
            Some(Before::Own(number)) => {
                if let Some(other) = account_number::shared(&homes, &login, number).map_err(Fail::Stop)? {
                    let name = other.file_name().unwrap_or_default();
                    self.say(
                        "WARN",
                        &format!(
                            "{name:?} in /home has the same account number as /home/{login} ({number}), so it now \
                                               belongs to {login} too. If it's someone else's, give it to their account. Run as \
                                               root: chown -R NAME: /home/FOLDER"
                        ),
                    )?;
                }
            }
            None => {}
        }
        if strangers {
            self.say(
                "WARN",
                &format!(
                    "/home has folders from earlier accounts that don't belong to {login}. To give one to {login}, \
                                       run as root: chown -R {login}: /home/NAME"
                ),
            )?;
        }
        let password = u.at("password").as_str().unwrap_or("");
        self.inside(&strings(&["chpasswd"]), Some(&format!("{login}:{password}\n")), true)?;
        self.inside(&strings(&["passwd", "-l", "root"]), None, false)?;
        self.account_layout(p, &login)?;
        py::makedirs(&self.t("/etc/sudoers.d"))?;
        let sudoers = self.t(&format!("/etc/sudoers.d/10-{}-wheel", self.os.id));
        write_text(&sudoers, "# Written by yggdrasil-install-system: administrators (the wheel group) use sudo with their own password.\n%wheel ALL=(ALL:ALL) ALL\n")?;
        py::chmod(&sudoers, 0o440)?;
        // the networks joined in the live session, so the new system is online at its first start
        self.carry_networks(&login)?;
        // the login screen: greetd with Yggdrasil's greeter; never leave the system without one
        if !py::exists(&self.t("/usr/lib/systemd/system/greetd.service")) {
            return stop("the system doesn't have a login screen (greetd is missing)");
        }
        self.inside(&strings(&["systemctl", "enable", "-f", "greetd.service"]), None, true)?;
        Ok(())
    }

    /// A file of the new system that has to be a plain one: its text, nothing when it is missing.
    fn plain_text(&self, path: &str) -> R<String> {
        match read_plain(std::path::Path::new(&self.t(path))) {
            Ok(Some(bytes)) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Ok(None) => stop(format!("{path} in the new system isn't a regular file")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => stop(format!("couldn't read {path} in the new system ({})", why(&e))),
        }
    }

    /// The desktop's layout chosen on the Appearance page: the Windows-style one goes into the new account's
    /// ~/.config/yggdrasil/panel.conf (yggdrasil-conf's file, which the panel and Settings read; the rest of it the defaults),
    /// owned by the account. The macOS-style one is the default and needs no file. The home is the one the new system's
    /// /etc/passwd gives the account (useradd follows that system's own defaults, which may put homes elsewhere than /home);
    /// without it nothing is written. A link where a folder should be, anywhere on the way, is never followed.
    fn account_layout(&mut self, p: &Py, login: &str) -> R<()> {
        use yggdrasil_conf::{DesktopLayout, PanelConf};
        if p.get("layout").and_then(Py::as_str).and_then(DesktopLayout::parse) != Some(DesktopLayout::Windows) {
            return Ok(());
        }
        let linked = |c: &Self, path: &str| {
            std::path::Path::new(path).ancestors().any(|a| a != std::path::Path::new("/") && py::islink(&c.t(&a.to_string_lossy())))
        };
        let passwd =
            if linked(self, "/etc/passwd") { None } else { read_plain(std::path::Path::new(&self.t("/etc/passwd"))).ok().flatten() };
        let Some(home) = passwd.and_then(|text| passwd_home(&String::from_utf8_lossy(&text), login)) else {
            return self.say(
                "WARN",
                "the new account doesn't have a home folder in the new system's /etc/passwd, so the desktop layout \
                                     wasn't changed",
            );
        };
        let config = format!("{home}/.config");
        let dir = format!("{config}/yggdrasil");
        if linked(self, &dir) {
            return self.say("WARN", "the new account's settings folder is a link, so the desktop layout wasn't changed");
        }
        py::makedirs(&self.t(&dir))?;
        let conf = PanelConf { layout: DesktopLayout::Windows, ..PanelConf::default() };
        write_text(&self.t(&format!("{dir}/panel.conf")), &conf.to_text())?;
        self.inside(&strings(&["chown", "-R", &format!("{login}:"), &config]), None, false)?;
        self.say("INFO", "desktop layout: Windows-style")
    }

    /// The networks saved in the live session (NetworkManager's files, the Wi-Fi joined there with its password) go to the new
    /// system as they are, so it is online at its first start without asking again (as Calamares' networkcfg does): the folder
    /// root's alone (0700), each file 0600. A profile only the live account could use becomes the new account's (network_for).
    /// Only plain files directly in the folder are taken: a link is never followed, and anything else is left behind. Nothing
    /// here stops the install, and no network's name or password is said, only how many were carried over.
    fn carry_networks(&mut self, login: &str) -> R<()> {
        use std::os::unix::ffi::OsStrExt;
        let live = self.host.nm_connections.clone();
        if py::islink(&live) || !py::isdir(&live) {
            return Ok(());
        }
        let mut names: Vec<std::ffi::OsString> = match std::fs::read_dir(&live) {
            Ok(rd) => rd.flatten().map(|e| e.file_name()).filter(|n| n.as_bytes().ends_with(b".nmconnection")).collect(),
            Err(e) => return self.say("WARN", &format!("couldn't read the networks saved in the installer ({})", why(&e))),
        };
        names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        let mut got = vec![];
        let mut left = 0;
        for n in names {
            match read_plain(&std::path::Path::new(&live).join(&n)) {
                Ok(Some(data)) => got.push((n, network_for(&data, login))),
                Ok(None) => left += 1,
                Err(e) => self.say("WARN", &format!("couldn't read a saved network ({})", why(&e)))?,
            }
        }
        if left > 0 {
            let text = if left == 1 {
                "1 of the networks saved in the installer wasn't copied because it isn't a regular file".to_string()
            } else {
                format!("{left} of the networks saved in the installer weren't copied because they aren't regular files")
            };
            self.say("WARN", &text)?;
        }
        if got.is_empty() {
            return Ok(());
        }
        let dir = self.t(NM_CONNECTIONS);
        if py::islink(&dir) {
            return self.say("WARN", "the new system's folder for saved networks is a link, so none were copied");
        }
        if let Err(e) = private_dir(&dir) {
            return self.say("WARN", &format!("couldn't create the new system's folder for saved networks ({})", why(&e)));
        }
        let mut copied = 0;
        for (n, data) in got {
            let dst = std::path::Path::new(&dir).join(&n);
            match write_private(&dst, &data) {
                Ok(()) => copied += 1,
                Err(e) => {
                    let _ = std::fs::remove_file(&dst);
                    self.say("WARN", &format!("couldn't save a network to the new system ({})", why(&e)))?;
                }
            }
        }
        if copied > 0 {
            self.say("INFO", &format!("networks copied to the new system: {copied}"))?;
        }
        Ok(())
    }

    /// Runs `f` with the new system able to look up names: its /run is empty, so its resolv.conf (a link into /run) points
    /// nowhere; the live system's own answers are lent to it for the time being.
    fn with_dns(&mut self, f: &mut dyn FnMut(&mut Self) -> R<()>) -> R<()> {
        let link = self.t("/etc/resolv.conf");
        let live = match std::fs::read(&self.host.resolv_conf) {
            Ok(bytes) => py::universal(&py::decode(&bytes)?),
            Err(_) => String::new(),
        };
        let mut made = None;
        if py::islink(&link) {
            let to = std::fs::read_link(&link).map_err(|e| py::oserror(&e, &link))?;
            // normalised whether relative or not: a link with ".." in it must not lead outside the new system
            let dest = pycompat::normpath(&py::join("/etc", &to.to_string_lossy()));
            let path = self.t(&dest);
            if !py::exists(&path) {
                py::makedirs(&py::dirname(&path))?;
                write_text(&path, &live)?;
                made = Some(path);
            }
        }
        let result = f(self);
        if let Some(path) = made {
            py::remove(&path)?;
        }
        result
    }

    /// Removes packages from the new system (pacman -Rns). One that a program staying on the system needs (Sarina's bubblewrap
    /// and binutils, which Flatpak and the compilers use too) cannot go and is kept: that is no fault, so it is only noted.
    /// Returns the ones kept.
    pub fn remove_packages(&mut self, names: &[String]) -> R<Vec<String>> {
        let mut left: Vec<String> = vec![];
        for n in names {
            if !left.contains(n) {
                left.push(n.clone());
            }
        }
        if left.is_empty() {
            return Ok(vec![]);
        }
        let mut argv = strings(&["pacman", "-Rns", "--noconfirm"]);
        argv.extend(left.iter().cloned());
        if self.inside(&argv, None, false)?.code == 0 {
            return Ok(vec![]);
        }
        // one at a time, until a round removes nothing more (a package another one on the list needed goes in a later round)
        loop {
            let have = self.installed_of(&left, true)?;
            left.retain(|x| have.contains(x));
            if let Some(p) = &mut self.progress {
                p.shared(left.len());
            }
            let mut kept = vec![];
            for x in &left {
                if self.inside_code(&["pacman", "-Rns", "--noconfirm", x])? != 0 {
                    kept.push(x.clone());
                }
            }
            if kept.is_empty() || kept.len() == left.len() {
                return Ok(kept);
            }
            left = kept;
        }
    }

    /// A program that failed in step 8 without stopping the install (YGG-507): its exit code and its own last lines for the log,
    /// as `SAID` lines, which the window keeps in its log and shows nowhere.
    pub(crate) fn log_failure(&mut self, program: &str, r: &Output) -> R<()> {
        self.say("SAID", &format!("{program} failed (exit code {})", r.code))?;
        for line in failure::last_lines(r) {
            self.say("SAID", &format!("{program}: {line}"))?;
        }
        Ok(())
    }

    /// The person's one sentence about it: what is known, and that the install left it for later.
    fn not_installed(&mut self, what: &str, why: failure::Why, program: &str) -> R<()> {
        self.say("WARN", &format!("couldn't install {what}: {}. You can try again from Agora", why.sentence(program)))
    }

    /// The browsers of the medium that were not chosen, out of the new system.
    fn remove_other_browsers(&mut self, plan: &catalog::BrowserPlan) -> R<()> {
        let installed = self.installed_of(&plan.remove, true)?;
        let have: Vec<String> = plan.remove.iter().filter(|x| installed.contains(*x)).cloned().collect();
        if !have.is_empty() {
            self.say("INFO", &format!("removing browsers you didn't choose: {}", have.join(", ")))?;
            let kept = self.remove_packages(&have)?;
            if !kept.is_empty() {
                self.say("INFO", &format!("kept, because other apps need them: {}", kept.join(", ")))?;
            }
        }
        Ok(())
    }

    /// What was not chosen, out of the new system: before its updates, which would otherwise be installed only to be removed.
    /// Gives the packages of the chosen browsers.
    pub(crate) fn remove_what_was_not_chosen(&mut self, p: &Py) -> R<Vec<String>> {
        let mut browsers = vec![];
        if let Some(chosen) = p.get("browsers") {
            let chosen: Vec<String> = chosen.as_list().unwrap_or(&[]).iter().filter_map(|b| b.as_str().map(str::to_string)).collect();
            let plan = catalog::browser_plan(&catalog::entries(self.os.browsers_file.as_deref(), "browsers"), &chosen);
            self.remove_other_browsers(&plan)?;
            browsers = plan.install;
        }
        self.remove_other_parts(p)?;
        Ok(browsers)
    }

    /// The browsers chosen in the installer: the others that came on the medium are removed, the rest installed (from the
    /// repositories, or Flathub; both need the internet, and a browser that cannot be had is left for Agora: never a reason to
    /// stop the install), and the default one opens web links and sits in the dock.
    fn set_up_browsers(&mut self, p: &Py) -> R<()> {
        let Some(chosen) = p.get("browsers") else {
            return Ok(());
        };
        let chosen: Vec<String> = chosen.as_list().unwrap_or(&[]).iter().filter_map(|b| b.as_str().map(str::to_string)).collect();
        let catalog = catalog::entries(self.os.browsers_file.as_deref(), "browsers");
        let plan = catalog::browser_plan(&catalog, &chosen);
        self.remove_other_browsers(&plan)?;
        // asked after the removal (pacman -Rns may have taken a package that was only another one's dependency)
        let installed = self.installed_of(&plan.install, true)?;
        let missing: Vec<String> = plan.install.iter().filter(|x| !installed.contains(*x)).cloned().collect();
        let flat = plan.flatpaks.clone();
        // each download an equal part of the browsers' share: the packages together, then each app from Flathub
        let downloads = usize::from(!missing.is_empty()) + flat.len();
        let until = |k: usize| OTHERS_REMOVED + (BROWSERS_DONE - OTHERS_REMOVED) * k as f64 / downloads as f64;
        if downloads > 0 {
            self.with_dns(&mut |me: &mut Self| {
                if !missing.is_empty() {
                    me.stretch(until(1), "getting ready to download")?;
                    let named = catalog::names(&catalog, &missing).join(", ");
                    me.say("INFO", &format!("downloading and installing {named}"))?;
                    me.ready_pacman()?;
                    let mut argv = strings(&["pacman", "-S", "--needed", "--noconfirm"]);
                    argv.extend(missing.iter().cloned());
                    let r = me.inside(&argv, None, false)?;
                    if r.code != 0 {
                        me.log_failure("pacman -S", &r)?;
                        if let Some(why) = me.updates_not_wanted(p)? {
                            let failed = failure::pacman(&r.stderr).sentence("pacman");
                            let newer = if me.synced { "newer" } else { "the" };
                            me.say(
                                "WARN",
                                &format!(
                                    "couldn't install {named}: {failed}. It may need {newer} updates, which aren't installed ({why}). \
                                     Get it from Agora after the first update"
                                ),
                            )?;
                        } else {
                            // the medium's package lists may be older than the mirrors: bring the system up to date with them.
                            // Only when this worked are the lists the new system's own (forget_copied_lists): pacman writes the
                            // lists it fetched before the upgrade, which can still fail
                            let mut argv = strings(&["pacman", "-Syu", "--needed", "--noconfirm"]);
                            argv.extend(missing.iter().cloned());
                            let r = me.inside(&argv, None, false)?;
                            me.synced = r.code == 0;
                            if me.synced {
                                me.say("UPDATES", "INSTALLED")?;
                            } else {
                                me.log_failure("pacman -Syu", &r)?;
                                me.not_installed(&named, failure::pacman(&r.stderr), "pacman")?;
                            }
                        }
                    }
                }
                for (i, app) in flat.iter().enumerate() {
                    me.stretch(until(downloads - flat.len() + i + 1), "getting ready to download")?;
                    me.say("INFO", &format!("installing {app} from Flathub"))?;
                    let added = me.inside(
                        &strings(&[
                            "flatpak",
                            "remote-add",
                            "--system",
                            "--if-not-exists",
                            "flathub",
                            "https://dl.flathub.org/repo/flathub.flatpakrepo",
                        ]),
                        None,
                        false,
                    )?;
                    if added.code != 0 {
                        me.log_failure("flatpak remote-add", &added)?;
                    }
                    let r =
                        me.inside(&strings(&["flatpak", "install", "--system", "-y", "--noninteractive", "flathub", app]), None, false)?;
                    if r.code != 0 {
                        me.log_failure("flatpak install", &r)?;
                        // without the remote the install only says that it is not there
                        let first = if added.code != 0 && failure::no_remote(&r.stderr) { &added } else { &r };
                        me.not_installed(&format!("{app} from Flathub"), failure::flatpak(&first.stderr), "flatpak")?;
                    }
                }
                Ok(())
            })?;
        }
        // the default: the one picked, else the first chosen; only one that is really there now
        let mut order: Vec<String> = vec![];
        if p.at("default_browser").truthy() {
            order.push(p.at("default_browser").as_str().unwrap_or("").to_string());
        }
        order.extend(chosen.iter().cloned());
        let dirs = [self.t("/usr/share/applications"), self.t("/var/lib/flatpak/exports/share/applications")];
        let mut default: Option<String> = None;
        for bid in &order {
            let b = catalog.iter().find(|x| catalog::id(x) == *bid);
            for d in b.map(|b| texts(b.at("desktop"))).unwrap_or_default() {
                if dirs.iter().any(|dd| py::exists(&py::join(dd, &d))) {
                    default = Some(d);
                    break;
                }
            }
            if default.as_deref().is_some_and(|d| !d.is_empty()) {
                break;
            }
        }
        let default = default.filter(|d| !d.is_empty());
        if chosen.is_empty() {
            self.say("INFO", "no browser selected. You can get one from Agora")?;
        } else if let Some(d) = &default {
            self.say("INFO", &format!("default browser: {d}"))?;
            let mf = self.t("/etc/xdg/mimeapps.list");
            let text = if py::exists(&mf) { read_text(&mf)? } else { String::new() };
            write_text(&mf, &catalog::mimeapps_with_browser(&text, d))?;
        } else {
            self.say("WARN", "couldn't install any of the browsers you chose. You can get one from Agora later")?;
        }
        let dock = self.t("/etc/yggdrasil/dock");
        if py::exists(&dock) {
            let ids: HashSet<String> =
                catalog.iter().flat_map(|b| texts(b.at("desktop"))).map(|d| drop_last(&d, ".desktop".len())).collect();
            let text = read_text(&dock)?;
            let default_id = default.as_deref().map(|d| drop_last(d, ".desktop".len()));
            write_text(&dock, &catalog::dock_with_browser(&text, &ids, default_id.as_deref()))?;
        }
        Ok(())
    }

    /// The optional parts chosen in the installer (an assistant, a security monitor): those on the medium are kept, with their
    /// services on, or removed when not chosen; chosen ones the medium does not carry are written down for the new user's
    /// first login (the integration's "first_login" file, which the OS's own program reads), or left for Agora when the OS
    /// names no such file. Never a reason to stop the install.
    fn set_up_extras(&mut self, p: &Py) -> R<()> {
        let Some((comps, plan)) = self.remove_other_parts(p)? else {
            return Ok(());
        };
        let login = p.at("user").at("login").as_str().unwrap_or("").to_string();
        for cid in &plan.keep {
            let c = comps.get(cid).cloned().unwrap_or(Py::None);
            for unit in texts(c.at("enable_system")) {
                self.inside(&strings(&["systemctl", "enable", &unit]), None, false)?;
            }
            let global = texts(c.at("enable_global"));
            if !global.is_empty() {
                let mut argv = strings(&["systemctl", "--global", "enable"]);
                argv.extend(global);
                self.inside(&argv, None, false)?;
            }
            let groups = texts(c.at("add_groups"));
            if !groups.is_empty() && !login.is_empty() {
                self.inside(&strings(&["usermod", "-aG", &groups.join(","), &login]), None, false)?;
            }
        }
        let names_of = |ids: &[String]| ids.iter().map(|c| catalog::component_name(&comps, c)).collect::<Vec<_>>().join(", ");
        if !plan.keep.is_empty() {
            self.say("INFO", &format!("kept: {}", names_of(&plan.keep)))?;
        }
        match (&self.os.first_login_file.clone(), plan.queue.is_empty()) {
            (_, true) => {}
            (None, false) => {
                self.say("INFO", &format!("not included with the installer, available in Agora: {}", names_of(&plan.queue)))?
            }
            (Some(file), false) => {
                let f = self.t(file);
                py::makedirs(&py::dirname(&f))?;
                let list = dict(vec![("user", s(&login)), ("components", Py::List(plan.queue.iter().map(|c| s(c)).collect()))]);
                write_text(&f, &list.dumps())?;
                // the user's first login removes it once everything is installed
                self.inside(&strings(&["chown", &login, file]), None, false)?;
                self.say(
                    "INFO",
                    &format!(
                        "not included with the installer, installed when you first sign in (needs an internet connection): {}",
                        names_of(&plan.queue)
                    ),
                )?;
            }
        }
        Ok(())
    }

    /// The plan without the chosen optional parts that need something this system does not get (`needs` in the OS's list). The window
    /// leaves out what it can tell, but another system's boot loader on the EFI partition, which keeps Secure Boot from being set up,
    /// is only seen here: the person chose the part then, so its absence is a warning for the last page.
    fn without_useless_parts(&mut self, mut p: Py, secure_boot: bool, encrypted: bool) -> R<Py> {
        let Some(chosen) = p.at("extras").as_list().map(<[Py]>::to_vec) else { return Ok(p) };
        let parts = catalog::entries(self.os.extras_file.as_deref(), "extras");
        let mut kept = vec![];
        for id in chosen {
            let part = parts.iter().find(|e| id.as_str() == Some(&catalog::id(e)));
            let missing = match part.map(catalog::needs) {
                None => None,
                Some(None) => Some("something this installer doesn't recognize"),
                Some(Some(needs)) => needs.into_iter().find_map(|need| match need {
                    Need::SecureBoot => (!secure_boot).then_some("Secure Boot, which isn't being set up"),
                    Need::Encryption => (!encrypted).then_some("an encrypted disk"),
                }),
            };
            match (part, missing) {
                (Some(part), Some(missing)) => {
                    let name = part.at("name").as_str().or(id.as_str()).unwrap_or_default();
                    self.say("WARN", &format!("{name} wasn't installed. It needs {missing}"))?;
                }
                _ => kept.push(id),
            }
        }
        if let Py::Dict(plan) = &mut p {
            plan.insert("extras".into(), Py::List(kept));
        }
        Ok(p)
    }

    /// The optional parts of the medium that were not chosen, out of the new system; the plan for the chosen ones.
    fn remove_other_parts(&mut self, p: &Py) -> R<Option<(crate::pyjson::Dict, catalog::ExtrasPlan)>> {
        let Some(chosen) = p.get("extras") else {
            return Ok(None);
        };
        let chosen: Vec<String> = chosen.as_list().unwrap_or(&[]).iter().filter_map(|e| e.as_str().map(str::to_string)).collect();
        let catalog = catalog::entries(self.os.extras_file.as_deref(), "extras");
        let comps = catalog::components(self.os.components_file.as_deref());
        let names: Vec<String> = comps.values().flat_map(catalog::component_packages).collect();
        let installed = self.installed_of(&names, true)?;
        let base = catalog::base_packages(self.os.base_packages_file.as_deref());
        let plan = catalog::extras_plan(&catalog, &chosen, &comps, &installed, &base);
        if !plan.remove.is_empty() {
            self.say("INFO", &format!("removing what you didn't choose: {}", plan.remove.join(", ")))?;
            let kept = self.remove_packages(&plan.remove)?;
            if !kept.is_empty() {
                self.say("INFO", &format!("kept, because other apps need them: {}", kept.join(", ")))?;
            }
        }
        Ok(Some((comps, plan)))
    }

    /// The install key's path: the key file of the encrypted /, in a root-only folder in memory.
    fn key_file(&self) -> String {
        self.key_file_of(&self.os.mapper)
    }

    /// The path in memory of the key file of the partition that is opened as `name`.
    fn key_file_of(&self, name: &str) -> String {
        if name == self.os.mapper {
            return py::join(&self.host.keys, "crypto_keyfile.bin");
        }
        py::join(&self.host.keys, &format!("{name}.key"))
    }

    /// The key file of the partition that is opened as `name`, made before its encryption: 4096 random bytes in a root-only folder in memory.
    fn new_key_file(&mut self, name: &str) -> R<String> {
        py::makedirs(&self.host.keys)?;
        py::chmod(&self.host.keys, 0o700)?;
        let key = self.key_file_of(name);
        let bytes = self.sys.random(4096);
        std::fs::write(&key, bytes).map_err(|e| py::oserror(&e, &key))?;
        py::chmod(&key, 0o400)?;
        Ok(key)
    }

    /// Encrypted system, step 6. GRUB: the start-up image opens it with the key file (key slot 0), so the password is typed
    /// once (in GRUB); the key moves into the new system, readable by no one (root reads it regardless). systemd-boot: the
    /// start-up image asks for the password itself, for the disk /etc/crypttab names (`luks`, by its LUKS UUID; sd-encrypt
    /// copies the lines marked x-initrd.attach into every image); no key goes into the new system, and the install key stays
    /// in memory until its slot is removed (`remove_install_key`).
    /// The partitions beside / are opened after it, from /etc/crypttab with their key files on it: without x-initrd.attach, so neither
    /// their lines nor their keys get into a start-up image.
    /// One that is kept in a system that is not encrypted (`luks`: None) has no key file: its password is asked for at each start.
    fn encryption_setup(&mut self, luks: Option<&str>) -> R<()> {
        let mut lines = vec![];
        if let Some(luks) = luks.filter(|_| self.os.boot_loader == Loader::SystemdBoot) {
            let uuid = self.uuid_of(luks)?;
            lines.push(format!("{} UUID={uuid} none x-initrd.attach", self.os.mapper));
        }
        let beside: Vec<_> = self.opened.iter().filter(|(name, _)| *name != self.os.mapper).cloned().collect();
        if !beside.is_empty() && luks.is_some() {
            let keys = self.t(CRYPT_KEYS);
            py::makedirs(&keys)?;
            py::chmod(&keys, 0o700)?;
        }
        for (name, part) in beside {
            if luks.is_none() {
                lines.push(format!("{name} UUID={} none", self.uuid_of(&part)?));
                continue;
            }
            let (from, key) = (self.key_file_of(&name), format!("{CRYPT_KEYS}/{name}.key"));
            let to = self.t(&key);
            write_bytes(&to, &std::fs::read(&from).map_err(|e| py::oserror(&e, &from))?)?;
            py::chmod(&to, 0o400)?;
            // swap has no password: without `headless` a start that finds its key file gone would ask for one, and wait for ever
            let options = if name.starts_with(&format!("{}-swap", self.os.id)) { " headless" } else { "" };
            lines.push(format!("{name} UUID={} {key}{options}", self.uuid_of(&part)?));
        }
        if !lines.is_empty() {
            let path = self.t("/etc/crypttab");
            let head = "# Written by yggdrasil-install-system. <name> <device> <key file> <options>";
            write_bytes(&path, format!("{head}\n{}\n", lines.join("\n")).as_bytes())?;
            py::chmod(&path, 0o600)?;
        }
        match self.os.boot_loader {
            Loader::Grub if luks.is_some() => {
                let from = self.key_file();
                let key = self.t("/crypto_keyfile.bin");
                std::fs::copy(&from, &key).map_err(|e| py::oserror(&e, &key))?;
                py::chmod(&key, 0o000)?;
                // the others' stay in memory: the system may have to be made a second time (`updates_broke_off`)
                let _ = std::fs::remove_file(&from);
                let _ = std::fs::remove_dir(&self.host.keys);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// systemd-boot, an encrypted disk, the end of step 9 (after the boot entry and Secure Boot's signatures): the install key's
    /// slot removed (luksRemoveKey finds it by the key), so the password's is the disk's only one, and the key forgotten. A
    /// failure stops the install, as a boot entry that cannot be written does: the disk would keep a slot nobody needs.
    fn remove_install_key(&mut self, luks: &str) -> R<()> {
        let key = self.key_file();
        let r = self.run(&strings(&["cryptsetup", "luksRemoveKey", "--batch-mode", "--key-file", &key, luks]), None, false)?;
        self.forget_key_files();
        if r.code != 0 {
            let said = if r.stderr.is_empty() { &r.stdout } else { &r.stderr };
            return stop(format!(
                "couldn't remove the installer's own key from the encrypted disk {luks}. cryptsetup said: {}",
                tail_chars(pycompat::strip(said), 400)
            ));
        }
        self.say("INFO", "the installer's own key was removed from the encrypted disk. Only the password unlocks it")
    }

    /// The live system's copies of the key files go once the install key's slot is removed (systemd-boot), and when the install ends or
    /// stops.
    fn forget_key_files(&mut self) {
        let _ = std::fs::remove_dir_all(&self.host.keys);
    }

    /// Whether the new system's start-up image is built with systemd (Arch's default since mkinitcpio 39) rather than busybox.
    fn systemd_initramfs(&mut self) -> R<bool> {
        let bytes = match std::fs::read(self.t("/etc/mkinitcpio.conf")) {
            Ok(b) => b,
            Err(_) => return Ok(true),
        };
        let text = py::universal(&py::decode(&bytes)?);
        let hooks = pycompat::splitlines(&text).into_iter().find(|l| pycompat::strip(l).starts_with("HOOKS=")).unwrap_or("");
        Ok(format!(" {} ", hooks.replace(['(', ')'], " ")).contains(" systemd "))
    }

    /// The start-up images and, at the same time, GRUB on the EFI partition (`grub`: its grub-install calls, one after the
    /// other since they share /boot/grub/x86_64-efi; they write other files than mkinitcpio; none on systemd-boot, whose
    /// program is there before: `bootctl`). The menu waits for both.
    fn initramfs(&mut self, encrypted: bool, grub: Vec<Vec<String>>) -> R<()> {
        self.kernel_copies()?;
        py::makedirs(&self.t("/etc/mkinitcpio.conf.d"))?;
        if encrypted {
            // GRUB: whichever the image is built with, and the key file inside it; systemd-boot: sd-encrypt (for an image built
            // with systemd: step 1 and `images_open_the_disk` below), which asks for the password itself, and no key file
            let (hook, how, files) = match self.os.boot_loader {
                Loader::Grub => (
                    if self.systemd_initramfs()? { "sd-encrypt" } else { "encrypt" },
                    "with the key file inside this image, so the password is asked once, by GRUB.",
                    "FILES+=(/crypto_keyfile.bin)\n",
                ),
                Loader::SystemdBoot => ("sd-encrypt", "as /etc/crypttab says, and asks for its password.", ""),
            };
            let conf = format!(
                "# Written by yggdrasil-install-system: the system disk is encrypted. \"{hook}\" opens it (before resume and filesystems)
# {how}
if [[ \" ${{HOOKS[*]}} \" != *\" encrypt \"* && \" ${{HOOKS[*]}} \" != *\" sd-encrypt \"* ]]; then
  _ly=()
  for _h in \"${{HOOKS[@]}}\"; do
    [[ $_h == resume || $_h == filesystems ]] && [[ \" ${{_ly[*]}} \" != *\" {hook} \"* ]] && _ly+=({hook})
    _ly+=(\"$_h\")
  done
  HOOKS=(\"${{_ly[@]}}\")
  unset _ly _h
fi
{files}"
            );
            write_text(&self.t(&format!("/etc/mkinitcpio.conf.d/{}-encrypt.conf", self.os.id)), &conf)?;
        }
        // every kernel's image at the same time, one `mkinitcpio -p PRESET` each (Labyrinth LAB-66: 7.65 s for two instead of
        // 14.6 s one after the other); each build has its own work folder and image, and every exit code is checked
        let mut presets: Vec<String> = match py::listdir(&self.t("/etc/mkinitcpio.d")) {
            Ok(names) => {
                names.into_iter().filter_map(|n| n.strip_suffix(".preset").map(str::to_string)).filter(|n| !n.is_empty()).collect()
            }
            Err(_) => vec![],
        };
        presets.sort();
        // systemd-boot: nothing but the password opens the disk once the install key's slot is gone (step 9), so every image
        // must be able to ask for it
        if encrypted && self.os.boot_loader == Loader::SystemdBoot {
            self.images_open_the_disk(&presets)?;
        }
        let mut jobs: Vec<Vec<Vec<String>>> = if presets.is_empty() {
            // no preset to name: mkinitcpio's own -P, as before
            vec![vec![strings(&["mkinitcpio", "-P"])]]
        } else {
            presets.iter().map(|p| vec![strings(&["mkinitcpio", "-p", p])]).collect()
        };
        let images = jobs.len();
        let with_grub = !grub.is_empty();
        let name = if with_grub {
            jobs.push(grub);
            "start-up images and boot loader, together"
        } else {
            "start-up images"
        };
        let done = self.timed(name, |me| me.inside_together(&jobs))?;
        self.timing.part("start-up images (mkinitcpio)", done[..images].iter().map(|j| j.ms).max().unwrap_or(0));
        if with_grub {
            self.timing.part("boot loader (grub-install)", done[images].ms);
        }
        // the images first, then GRUB's own install (its fallback copy may fail: never a reason to stop)
        for (job, result) in jobs.iter().zip(&done).take(images + 1) {
            for (argv, out) in job.iter().zip(&result.outputs).take(1) {
                checked(&self.inside_argv(argv), out.clone())?;
            }
        }
        // GRUB's image holds the key on an encrypted disk: only root may read it (in /boot); systemd-boot's UKIs hold no key, and
        // are on FAT, whose mode is fstab's
        if self.os.boot_loader == Loader::Grub {
            let boot = self.t("/boot");
            for img in py::listdir(&boot)? {
                if img.starts_with("initramfs-") {
                    py::chmod(&format!("{boot}/{img}"), 0o600)?;
                }
            }
        }
        Ok(())
    }

    /// GRUB's settings (grub-install reads GRUB_ENABLE_CRYPTODISK from them) and the grub-install calls for
    /// `initramfs`.
    fn grub_settings(&mut self, encrypted: bool, crypt_uuid: &str, fallback: bool, secure_boot: bool) -> R<Vec<Vec<String>>> {
        let path = self.t("/etc/default/grub");
        let mut text = if py::exists(&path) { read_text(&path)? } else { String::new() };
        let mut options = self.os.kernel_options.clone();
        let mapper = self.os.mapper.clone();
        if encrypted {
            if self.systemd_initramfs()? {
                options.extend([
                    format!("rd.luks.name={crypt_uuid}={mapper}"),
                    format!("rd.luks.key={crypt_uuid}=/crypto_keyfile.bin"),
                    format!("root=/dev/mapper/{mapper}"),
                ]);
            } else {
                options.extend([
                    format!("cryptdevice=UUID={crypt_uuid}:{mapper}"),
                    "cryptkey=rootfs:/crypto_keyfile.bin".to_string(),
                    format!("root=/dev/mapper/{mapper}"),
                ]);
            }
        }
        // systemd would hibernate into an encrypted swap partition, but the start-up image has no key for it: nothing could resume
        if self.opened.iter().any(|(name, _)| name.strip_prefix(&self.os.id).is_some_and(|role| role.starts_with("-swap"))) {
            options.push("noresume".to_string());
        }
        let mut values = self.os.grub_defaults.clone();
        values.push(("GRUB_CMDLINE_LINUX_DEFAULT".into(), format!("'{}'", options.join(" "))));
        // With it, grub-install finds /boot/grub on the LUKS2 disk and builds cryptodisk, luks2 and the cipher's and hash's
        // modules into its image; luks2 needs argon2 (moddep.lst: luks2, argon2, gcry_kdf, gcry_blake2), so the password
        // slot's Argon2id opens without --modules
        if encrypted {
            values.push(("GRUB_ENABLE_CRYPTODISK".into(), "y".into()));
        }
        for (k, v) in &values {
            text = grub_set(&text, k, &format!("{k}={v}"));
        }
        write_text(&path, &text)?;
        let id = format!("--bootloader-id={}", self.loader_id());
        let esp = format!("--efi-directory={}", self.layout.esp);
        // --no-nvram: this runs before the Install click, so the firmware's boot entries are left as they are; boot_entry writes
        // GRUB's in step 9, once the person clicked Install (Labyrinth LAB-66)
        let mut loader = vec![strings(&["grub-install", "--target=x86_64-efi", &esp, &id, "--recheck", "--no-nvram"])];
        // a second copy at the firmware's fallback path, for computers that forget boot entries; not on an EFI partition that
        // was there before (Windows' own): its fallback is another system's
        if fallback {
            loader.push(strings(&["grub-install", "--target=x86_64-efi", &esp, "--removable"]));
        }
        // built for Secure Boot (secure_boot::GRUB_OPTIONS): both copies
        if secure_boot {
            for argv in &mut loader {
                argv.extend(strings(&secure_boot::GRUB_OPTIONS));
            }
        }
        Ok(loader)
    }

    /// Whether Secure Boot is set up by this install (`secure_boot::decide`), said in one line; false and silent for an OS that
    /// does not ask for it. Read here, in the new system: its sbctl (the clean-up has run), the keys it must not come with and
    /// the other boot loaders on its EFI partition (before the boot loader is installed there: on systemd-boot an EFI/systemd
    /// found now is another system's). ENCRYPTED: the file system of an encrypted /.
    fn secure_boot_decision(&mut self, encrypted: Option<&str>) -> R<bool> {
        if !self.os.secure_boot {
            return Ok(false);
        }
        // the OS's own folder there is GRUB's (grub-install writes it again); systemd-boot never writes it, so on systemd-boot it
        // is an earlier install's GRUB, whose system may still be there, and counts as another system's
        let ours = match self.os.boot_loader {
            Loader::Grub => self.loader_id(),
            Loader::SystemdBoot => String::new(),
        };
        let others = secure_boot::other_loaders(std::path::Path::new(&self.t(&format!("{}/EFI", self.layout.esp))), &ours);
        let path = std::path::Path::new;
        let here = secure_boot::Here::read(path(&self.t("/")), path(&self.host.efi), path(&self.host.tpm));
        match here.decide(self.os.boot_loader, &others, encrypted) {
            Decision::SetUp => {
                let how = match self.os.boot_loader {
                    Loader::Grub => "GRUB built for it, and signed boot files",
                    Loader::SystemdBoot => "signed systemd-boot, unified kernel images, and other boot files",
                };
                self.say(
                    "INFO",
                    &format!(
                        "Secure Boot will be set up with its own keys and Microsoft's, {how}. The keys are enrolled when the new \
                              system first starts"
                    ),
                )?;
                Ok(true)
            }
            Decision::Not(why) => self.say("INFO", &format!("Secure Boot isn't set up: {why}")).map(|()| false),
            Decision::Refused(why) => self.say("WARN", &format!("Secure Boot isn't set up: {why}")).map(|()| false),
        }
    }

    /// Secure Boot's keys and signatures inside the new system (step 9): `sbctl create-keys`, then on GRUB one `sbctl sign -s` for
    /// each boot file (`grub_files`); on systemd-boot one for its program, from / to / (`secure_boot::sign_systemd_boot`), and
    /// the signed copy on the EFI partition (`signed_program`): the images and memtest are the OS's to sign. Then the
    /// certificate is left for programs without root (`signed_with`), before the OS's last checks, whose snapshot of the new
    /// system holds it. A failure is one WARN, with what sbctl said, and the system starts as before (Secure Boot stays off in
    /// the firmware and nothing is checked); the install goes on, with whatever sbctl made left there: an OS whose finish program
    /// then cannot sign with those keys either ends it there. True when it is all done: `secure_boot_check` follows, after
    /// the OS's last checks.
    fn secure_boot_prepare(&mut self, fallback: bool) -> R<bool> {
        let done = |o: &R<Output>| matches!(o, Ok(o) if o.code == 0);
        let r = self.inside(&strings(&["sbctl", "create-keys"]), None, false);
        if !done(&r) {
            return self.secure_boot_failed(&secure_boot::with_said("sbctl couldn't create the keys", &r));
        }
        let signings = match self.os.boot_loader {
            Loader::Grub => self.grub_files(fallback)?.iter().map(|f| strings(&["sbctl", "sign", "-s", f])).collect(),
            Loader::SystemdBoot => vec![secure_boot::sign_systemd_boot()],
        };
        for argv in &signings {
            let r = self.inside(argv, None, false);
            if !done(&r) {
                let file = argv.last().map_or("", String::as_str);
                return self.secure_boot_failed(&secure_boot::with_said(&format!("sbctl couldn't sign {file}"), &r));
            }
        }
        if self.os.boot_loader == Loader::SystemdBoot {
            // the fallback copy only when bootctl wrote one: on an EFI partition kept as it is, it is another system's
            let copied =
                self.signed_program(fallback && py::exists(&self.t(&format!("{}/{}", self.layout.esp, crate::systemd_boot::FALLBACK))));
            if let Err(Fail::Stop(m) | Fail::Crash(m)) = copied {
                return self.secure_boot_failed(&format!("couldn't copy the signed systemd-boot to the EFI partition: {m}"));
            }
        }
        self.signed_with().map(|()| true)
    }

    /// GRUB's boot files to sign (`secure_boot::files`), as they are now: the fallback copy may have failed (never a reason to stop), and
    /// only a file that is there is signed.
    fn grub_files(&self, fallback: bool) -> R<Vec<String>> {
        let there = |file: &str| py::exists(&self.t(file));
        let kernels: Vec<String> = py::listdir(&self.t("/boot"))?.into_iter().filter(|n| n.starts_with("vmlinuz-")).collect();
        let fallback = fallback && there(&format!("{}/{}", self.layout.esp, crate::systemd_boot::FALLBACK));
        Ok(secure_boot::files(&self.loader_id(), fallback, there(secure_boot::MEMTEST), &kernels))
    }

    /// After the OS's last checks (step 10), which build the start-up images again: `sbctl verify --json` of everything the firmware or
    /// the menu may start (`grub_files`, `secure_boot::systemd_boot_files`), whose JSON must say every one is signed. Err when
    /// systemd-boot or every image is gone. How many
    /// there are; None after one WARN when one is not, and then the certificate goes again: nobody is told to switch Secure
    /// Boot on for a system that would not start with it.
    fn secure_boot_check(&mut self, fallback: bool) -> R<Option<usize>> {
        let wanted = match self.os.boot_loader {
            Loader::Grub => Ok(self.grub_files(fallback)?),
            Loader::SystemdBoot => secure_boot::systemd_boot_files(&self.t(""), self.layout.esp),
        };
        let why = match wanted {
            // whatever Secure Boot is, the new system would not start: as in step 7, that is no warning
            Err(why) => return stop(format!("the new system can't start after its last checks: {why}")),
            Ok(wanted) => {
                // only what the JSON says counts: sbctl exits 0 for unsigned files
                let r = self.inside(&secure_boot::verify_argv(self.layout.esp, &wanted), None, false);
                let missing = match &r {
                    Ok(o) => secure_boot::unsigned(&o.stdout, &wanted),
                    Err(_) => Err("couldn't run sbctl verify".to_string()),
                };
                match missing {
                    Ok(m) if m.is_empty() => return Ok(Some(wanted.len())),
                    Ok(m) => format!("not signed: {}", m.join(", ")),
                    Err(why) => secure_boot::with_said(&why, &r),
                }
            }
        };
        let _ = std::fs::remove_file(self.t(yggdrasil_conf::secure_boot::SIGNED_WITH));
        self.secure_boot_failed(&why).map(|_| None)
    }

    /// Why Secure Boot is not set up after all, in the set-up's one WARN; false.
    fn secure_boot_failed(&mut self, why: &str) -> R<bool> {
        self.say(
            "WARN",
            &format!("Secure Boot isn't set up: {why}. The system starts as before, with Secure Boot left off in the firmware"),
        )
        .map(|()| false)
    }

    /// Leaves the certificate the boot files are signed with where each account can read it
    /// (`yggdrasil_conf::secure_boot::SIGNED_WITH`): with it, a program without root can ask the firmware whether it would start
    /// this system. Settings alone reads it, so a failure is one WARN and Secure Boot is set up all the same.
    fn signed_with(&mut self) -> R<()> {
        use yggdrasil_conf::secure_boot::{certificate, SBCTL_CERTIFICATE, SIGNED_WITH};
        let (from, to) = (self.t(SBCTL_CERTIFICATE), self.t(SIGNED_WITH));
        let written = (|| -> R<()> {
            let pem = py::read_text(&from)?;
            certificate(&pem).ok_or_else(|| Fail::Stop(format!("{SBCTL_CERTIFICATE} doesn't contain a certificate")))?;
            if let Some(dir) = std::path::Path::new(&to).parent().map(|d| d.to_string_lossy()) {
                py::makedirs(&dir)?;
                py::chmod(&dir, 0o755)?;
            }
            write_text(&to, &pem)?;
            py::chmod(&to, 0o644)
        })();
        match written {
            Ok(()) => Ok(()),
            Err(Fail::Stop(m) | Fail::Crash(m)) => {
                self.say("WARN", &format!("couldn't save the certificate the boot files are signed with for Settings: {m}"))
            }
        }
    }

    /// The first start's one try at enrolling the keys (step 10, once the OS's last checks passed: an install that fails
    /// there leaves the firmware alone and nothing armed, and the fresh-install snapshot is taken before this): a root-only
    /// marker, which names the boot loader and the EFI partition's place (`secure_boot::marker_text`), and the unit that runs
    /// `--secure-boot-enroll` when the new system has started. A failure is one WARN.
    fn secure_boot_arm(&mut self, signed: usize) -> R<()> {
        let marker = self.t(secure_boot::MARKER);
        let text = secure_boot::marker_text(self.os.boot_loader, self.layout.esp);
        let written = (|| -> R<()> {
            if let Some(dir) = std::path::Path::new(&marker).parent() {
                py::makedirs(&dir.to_string_lossy())?;
            }
            write_text(&marker, &text)?;
            py::chmod(&marker, 0o600)
        })();
        // a marker that could not be written is like a unit that could not be enabled: nothing armed, one WARN, the install is done
        if let Err(Fail::Stop(m) | Fail::Crash(m)) = written {
            let _ = std::fs::remove_file(&marker);
            return self.secure_boot_failed(&format!("couldn't write the marker: {m}")).map(|_| ());
        }
        let r = self.inside(&strings(&["systemctl", "enable", secure_boot::UNIT]), None, false);
        if !matches!(&r, Ok(o) if o.code == 0) {
            let _ = std::fs::remove_file(&marker);
            let why = secure_boot::with_said(&format!("couldn't turn on {}", secure_boot::UNIT), &r);
            return self.secure_boot_failed(&why).map(|_| ());
        }
        self.say(
            "INFO",
            &format!("Secure Boot: keys made and {signed} boot files signed; the keys are enrolled when the new system first starts"),
        )
    }

    /// GRUB's bootloader id: its folder on the EFI partition (`EFI/<id>`); and the firmware boot entry's label, systemd-boot's
    /// too.
    fn loader_id(&self) -> String {
        self.os.name.replace(' ', "_")
    }

    /// GRUB's firmware boot entry (step 9, after the Install click; grub-install ran in step 7 with --no-nvram), the one
    /// grub-install 2.16 itself writes (grub_install_register_efi): none when a boot entry the firmware lists already names
    /// GRUB's file on this EFI partition (efibootmgr's list, compared without case), else `efibootmgr -q -c
    /// -d DISK -p N -w -L ID -l \EFI\ID\grubx64.efi`, N the EFI partition's number on its disk (its device's last
    /// digits: the kernel's number for it, GPT's slot), the same label and file as before. systemd-boot's (YGG-443): the file
    /// `\EFI\systemd\systemd-bootx64.efi`, the same label. This EFI partition is known by its PARTUUID, from blkid: an earlier
    /// install can have left an entry for the same path on another disk, or on a partition that is gone (grub-install would leave
    /// it at that one; YGG-310). On a disk with an MBR table the list names it otherwise (`names_partition`).
    fn boot_entry(&mut self, disk: &str, esp: &str) -> R<()> {
        let id = self.loader_id();
        let file = match self.os.boot_loader {
            Loader::Grub => format!("\\EFI\\{id}\\grubx64.efi"),
            Loader::SystemdBoot => crate::systemd_boot::ENTRY_FILE.to_string(),
        };
        let listed = self.inside(&strings(&["efibootmgr"]), None, false)?.stdout;
        let wanted = file.to_ascii_lowercase();
        let ours = pycompat::strip(&self.capture(&["blkid", "-s", "PARTUUID", "-o", "value", esp], false)?).to_ascii_lowercase();
        let named = listed.lines().any(|l| {
            let line = l.to_ascii_lowercase();
            l.strip_prefix("Boot").is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
                && line.contains(&wanted)
                && names_partition(&line, &ours)
        });
        if named {
            return self.say("INFO", &format!("the firmware already has a boot entry for {file}, so it's kept as it is"));
        }
        let number = number_of(esp);
        if number.is_empty() {
            return stop(format!("the EFI partition {esp} doesn't have a partition number in its name"));
        }
        self.inside(&strings(&["efibootmgr", "-q", "-c", "-d", disk, "-p", number, "-w", "-L", &id, "-l", &file]), None, true)?;
        Ok(())
    }

    /// Windows beside the new system (YGG-66): when the EFI partition, mounted at /boot/efi, holds Windows' boot manager (an
    /// EFI partition kept as it is; one made or formatted now holds only GRUB), GRUB's settings get a menu entry that starts it
    /// (beside.rs: /etc/grub.d/26_windows, by the EFI partition's file system UUID), so this menu and every later one list
    /// Windows. Nothing on the EFI partition or on Windows' own changes for it. Never a reason to stop the install: without
    /// the entry Windows still starts from the firmware's boot menu.
    fn windows_entry(&mut self, esp: &str) -> R<()> {
        use crate::beside::{grub_script, windows_boot_manager, GRUB_SCRIPT};
        if esp.is_empty() || !windows_boot_manager(std::path::Path::new(&self.t(self.layout.esp))) {
            return Ok(());
        }
        let uuid = pycompat::strip(&self.capture(&["blkid", "-s", "UUID", "-o", "value", esp], false)?).to_string();
        let Some(script) = grub_script(&uuid) else {
            return self
                .say("WARN", &format!("Windows isn't in the boot menu, because the EFI partition {esp} doesn't have a usable UUID"));
        };
        let path = self.t(GRUB_SCRIPT);
        let written =
            py::makedirs(&py::dirname(&path)).and_then(|()| write_bytes(&path, script.as_bytes())).and_then(|()| py::chmod(&path, 0o755));
        if written.is_err() {
            return self.say("WARN", &format!("Windows isn't in the boot menu, because {GRUB_SCRIPT} couldn't be written"));
        }
        self.say("INFO", &format!("Windows' boot manager is on the EFI partition {esp}, so Windows is in the boot menu"))
    }

    /// The boot menu, once GRUB and the start-up images are in place.
    fn boot_menu(&mut self) -> R<()> {
        // the plain menu first (the theme's installer keeps a copy of it to fall back on), then the OS's own look, if it has one
        self.timed("boot menu (grub-mkconfig)", |me| me.inside(&strings(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"]), None, true))?;
        if let Some(theme) = self.os.boot_theme.clone().filter(|t| py::exists(&self.t(t))) {
            let r = self.timed("boot menu theme", |me| me.inside(&[theme], None, false))?;
            if r.code != 0 {
                let said = if r.stderr.is_empty() { &r.stdout } else { &r.stderr };
                let name = self.os.name.clone();
                self.say(
                    "WARN",
                    &format!(
                        "couldn't install the {name} menu theme, so the plain menu is used: {}",
                        tail_chars(pycompat::strip(said), 200)
                    ),
                )?;
            }
        }
        Ok(())
    }

    /// Writes what is still in memory to the new system's disks (sync -f, its own file systems only), unmounts it and closes
    /// its encryption. Once the live system's /dev was bound into it, everything under it is made a slave first, so that
    /// umount -R can never reach the live system's own mounts whatever happened to the bind (a second guard: in the install's
    /// own mount namespace nothing is shared); when that cannot be done nothing is unmounted here, and the new system's mounts
    /// go when the install ends, its mount namespace with them. Returns what stays behind until a restart, for a WARN line: an
    /// encryption it opened and could not close. First of all `--updates`, which works on the new disk, is ended, and an install
    /// key still in memory (an install that stopped) is forgotten.
    pub fn unmount_all(&mut self) -> R<Option<String>> {
        self.end_updates();
        self.forget_key_files();
        // an install that stopped in the followed step is no longer getting anywhere
        self.progress = None;
        let target = self.os.target.clone();
        // first, so that a hard power-off right after the install loses nothing, whatever the rest manages
        if !self.mounted.is_empty() {
            let mut argv = strings(&["sync", "-f"]);
            argv.extend(self.mounted.iter().cloned());
            self.run(&argv, None, false)?;
        }
        let left_open = |names: &[String]| {
            (!names.is_empty())
                .then(|| format!("the new system's encrypted disk ({}) stays unlocked until your computer restarts", names.join(", ")))
        };
        let opened: Vec<String> = self.opened.iter().map(|(name, _)| name.clone()).collect();
        if self.bound && self.run(&strings(&["mount", "--make-rslave", &target]), None, false)?.code != 0 {
            return Ok(left_open(&opened));
        }
        if self.run(&strings(&["umount", "-R", &target]), None, false)?.code != 0 {
            self.run(&strings(&["umount", "-R", "-l", &target]), None, false)?;
        }
        let mut left = vec![];
        for name in opened.iter().rev() {
            if self.run(&strings(&["cryptsetup", "close", name]), None, false)?.code != 0 {
                left.push(name.clone());
            }
        }
        Ok(left_open(&left))
    }

    /// Steps 4 to 7: the disk formatted and mounted, the system copied, set up, and able to start; whether Secure Boot is set up
    /// for it. `again`: that answer from the first time, when this is the second (`updates_broke_off`): the window stays in the
    /// step it is in, and no updates are fetched.
    pub(crate) fn new_system(&mut self, p: &Py, work: &Work, again: Option<bool>) -> R<bool> {
        let step = |me: &mut Self, n: usize| match again {
            None => me.step(n),
            Some(_) => me.again(n),
        };
        step(self, 4)?;
        let fstab = self.format_and_mount(&work.uses)?;
        if again.is_none() {
            self.start_updates(p)?;
        }
        step(self, 5)?;
        self.copy_system()?;
        step(self, 6)?;
        self.bind_mounts()?;
        self.write_fstab(&fstab)?;
        // systemd-boot's command line, before anything in the new system can build a start-up image
        if self.os.boot_loader == Loader::SystemdBoot {
            let btrfs = work.uses.iter().any(|u| u.1 == "/" && u.2.as_deref() == Some("btrfs"));
            self.kernel_cmdline(&arg(&work.root)?, btrfs, work.encrypted)?;
        }
        self.set_up_system(p)?;
        if work.encrypted || !self.opened.is_empty() {
            let root_part = arg(&work.root_part)?;
            self.encryption_setup(work.encrypted.then_some(root_part.as_str()))?;
        }
        self.updates_system_whole();
        step(self, 7)?;
        self.boot_files(work, again)
    }

    /// Step 7: the boot loader and the start-up images. Whether Secure Boot is set up is decided once (`decided`): the second
    /// time the boot loader found on the EFI partition would be this install's own.
    pub(crate) fn boot_files(&mut self, work: &Work, decided: Option<bool>) -> R<bool> {
        // the firmware's fallback copy only on an EFI partition made for this system (erased or formatted now)
        let esp_formatted = work.esp_formatted();
        let root_fs = work.uses.iter().find(|u| u.1 == "/").and_then(|u| u.2.clone()).unwrap_or_default();
        let crypt_fs = work.encrypted.then_some(root_fs.as_str());
        Ok(match self.os.boot_loader {
            Loader::Grub => {
                let crypt_uuid = self.uuid_of(&arg(&work.root_part)?)?;
                self.uuid_of(&arg(&work.root)?)?;
                // Secure Boot (YGG-296): decided here, before GRUB is installed, since GRUB's options depend on it; an OS that
                // does not ask for it hears nothing and installs as before
                let secure_boot = decided.map_or_else(|| self.secure_boot_decision(crypt_fs), Ok)?;
                let loader = self.grub_settings(work.encrypted, &crypt_uuid, esp_formatted, secure_boot)?;
                self.initramfs(work.encrypted, loader)?;
                secure_boot
            }
            Loader::SystemdBoot => {
                // Secure Boot (YGG-455): decided before systemd-boot reaches the EFI partition, so a loader found there now is
                // another system's; what it signs waits for the Install click (step 9), after the program is on the EFI
                // partition and checked
                let secure_boot = decided.map_or_else(|| self.secure_boot_decision(crypt_fs), Ok)?;
                let ukis = self.uki_presets()?;
                // only onto an EFI partition made or formatted now; one kept as it is waits for the Install click
                if esp_formatted {
                    self.timed("boot loader (bootctl)", |me| me.bootctl())?;
                    self.loader_settings(false)?;
                }
                self.initramfs(work.encrypted, vec![])?;
                self.ukis_made(&ukis)?;
                secure_boot
            }
        })
    }

    /// The new system off the disk again, before it is made a second time: its encryption stays open, and nothing is formatted
    /// that is still mounted anywhere here.
    pub(crate) fn take_off(&mut self, work: &Work) -> R<()> {
        // GRUB: the install key went into the new system
        let key = self.t("/crypto_keyfile.bin");
        if work.encrypted && self.os.boot_loader == Loader::Grub {
            py::makedirs(&self.host.keys)?;
            py::chmod(&self.host.keys, 0o700)?;
            std::fs::copy(&key, self.key_file()).map_err(|e| py::oserror(&e, &key))?;
            py::chmod(&self.key_file(), 0o400)?;
        }
        let target = self.os.target.clone();
        // as in unmount_all: never through a bind to the live system's own mounts
        let off = self.run(&strings(&["mount", "--make-rslave", &target]), None, false)?.code == 0
            && self.run(&strings(&["umount", "-R", &target]), None, false)?.code == 0;
        let mounts = self.run(&strings(&["findmnt", "-rno", "SOURCE"]), None, false)?;
        let mut mounted = mounts.stdout.lines().map(|l| l.split('[').next().unwrap_or(l).trim());
        let formatted: Vec<&str> = work.uses.iter().filter(|u| u.2.is_some()).filter_map(|u| u.0.as_str()).collect();
        if !off || mounts.code != 0 || mounted.any(|m| formatted.contains(&m)) {
            return stop(
                "the updates stopped partway, and the unfinished system is still in use, so it can't be set up again without them. \
                 Restart your computer from the USB stick and install again",
            );
        }
        self.bound = false;
        self.mounted.clear();
        Ok(())
    }

    /// The install: `p` is the plan, or a two-part plan's first part (the disk and what the pages before it chose); `rest`
    /// gives the whole plan before step 8, and does what it is handed meanwhile, for as long as that says so.
    pub fn install(&mut self, p: &Py, rest: &mut Rest) -> R<()> {
        self.step(1)?;
        self.preflight(p)?;
        // Every mount of the new system is made where only this program and what it starts see it (YGG-468): the live
        // system's sandboxed services get a copy of the live system's mounts whenever they start, and a copy of the new
        // system's would keep it mounted, and its encryption open, after the cleanup unmounted it here.
        if let Err(e) = self.sys.own_mounts() {
            return stop(format!("couldn't create a separate mount namespace for the installation: {e}"));
        }
        self.step(2)?;
        let disk = p.at("disk").as_str().unwrap_or("").to_string();
        let (mut plan, root_part): (Vec<Use>, Py) = if p.at("mode").as_str() == Some("erase") {
            self.say("INFO", &format!("installing on {disk}. Everything on it is erased"))?;
            let (esp, root_part) = self.partition(&disk)?;
            (vec![(s(&esp), ESP_ROLE.into(), Some("vfat".into())), (s(&root_part), "/".into(), Some("btrfs".into()))], s(&root_part))
        } else {
            self.say("INFO", &format!("installing on the partitions you chose on {}", crate::plan::disk_paths(p).join(" and ")))?;
            let made = self.manual_partition(p)?;
            let mut plan = vec![];
            for u in iterate(index(p, "use")?)? {
                let partname = index(&u, "part")?.clone();
                let dev = made.iter().find(|(k, _)| Some(k.as_str()) == partname.as_str()).map_or(partname.clone(), |(_, v)| v.clone());
                let mount = index(&u, "mount")?.as_str().unwrap_or("").to_string();
                let fmt = index(&u, "format")?.as_str().map(str::to_string);
                plan.push((dev, mount, fmt));
            }
            let root_part = plan.iter().find(|u| u.1 == "/").map(|u| u.0.clone()).unwrap_or(Py::None);
            (plan, root_part)
        };
        // where the EFI partition and a boot partition are mounted, from here on
        self.layout = Layout::of(self.os.boot_loader, plan.iter().any(|u| u.1 == BOOT_ROLE));
        self.step(3)?;
        let encrypted = p.at("encrypt").truthy();
        let password = p.at("encrypt_password").as_str().unwrap_or("").to_string();
        // the passwords typed for encrypted partitions that are kept, in the order of `plan`
        let typed = |part: &Py| {
            let u = p.at("use").as_list().unwrap_or(&[]).iter().find(|u| u.at("part") == part);
            u.and_then(crate::plan::kept_password).map(str::to_string)
        };
        let typed: Vec<Option<String>> = plan.iter().map(|u| typed(&u.0)).collect();
        let mut kept = vec![];
        if encrypted || typed.iter().any(Option::is_some) {
            let uses = plan.iter().zip(&typed).map(|(u, typed)| (u.1.as_str(), (encrypted && u.2.is_some()) || typed.is_some()));
            let names = crypt_names(&self.os.id, &self.os.mapper, uses);
            for ((u, name), typed) in plan.iter_mut().zip(names).zip(typed) {
                let dev = arg(&u.0)?;
                let Some(name) = name else {
                    if encrypted && u.2.is_none() && u.1 != ESP_ROLE && u.1 != BOOT_ROLE {
                        self.say("INFO", &format!("{} ({dev}) is kept as it is and isn't encrypted", u.1))?;
                    }
                    continue;
                };
                if let Some(typed) = typed {
                    let done = self.keep_encrypted(&dev, &u.1, &name, &typed, encrypted);
                    kept.push(self.on_disk(&dev, done)?);
                    u.0 = s(&format!("{MAPPER}{name}"));
                    continue;
                }
                self.was_changed(&dev);
                let done = self.encrypt(&dev, &name, (u.1 != "swap").then_some(password.as_str()));
                u.0 = s(&self.on_disk(&dev, done)?);
            }
        }
        if !encrypted {
            self.say("INFO", "not encrypted (as chosen)")?;
        }
        let root = plan.iter().find(|u| u.1 == "/").map_or(root_part.clone(), |u| u.0.clone());
        let work = Work { uses: plan, root, root_part, encrypted };
        let esp_formatted = work.esp_formatted();
        let secure_boot = self.new_system(p, &work, None)?;
        // the rest of the choices: the same plan, or in a two-part plan the whole plan once the person clicked Install
        let p = rest(self, &mut |me| me.updates_before_the_click(p, &work, secure_boot))?;
        let p = &self.without_useless_parts(p, secure_boot, encrypted)?;
        self.end_updates();
        // (it has begun already when the click came while the updates went in)
        if self.progress.is_none() {
            self.step(FOLLOWED_STEP)?;
        }
        self.install_updates(p, &work, secure_boot)?;
        self.stretch(ACCOUNT_DONE, "setting up your account")?;
        self.timed("account", |me| me.set_up_account(p))?;
        self.stretch(OTHERS_REMOVED, "setting up browsers")?;
        self.use_prefetched()?;
        self.timed("browsers", |me| me.set_up_browsers(p))?;
        self.stretch(1.0, "setting up optional features")?;
        self.timed("optional parts", |me| me.set_up_extras(p))?;
        // the install's own pacman is done: the package lists it copied go before the OS's last checks, whose snapshot of the
        // new system (Labyrinth's fresh-install snapshot) would keep them
        self.forget_copied_lists()?;
        self.step(9)?;
        // the files mkarchiso left out of the image's /boot, before the menu that names them is written (boot_files.rs)
        if !self.os.boot_files_from_medium.is_empty() {
            self.timed("boot files from the install medium", |me| me.boot_files_from_medium())?;
        }
        let esp = work.uses.iter().find(|u| u.1 == ESP_ROLE).map(|u| arg(&u.0)).transpose()?.unwrap_or_default();
        match self.os.boot_loader {
            Loader::Grub => {
                // Windows on the EFI partition kept: its entry, before the menu that lists it
                self.windows_entry(&esp)?;
                self.boot_menu()?;
            }
            // systemd-boot's menu is its UKIs, and Windows' boot manager it finds by itself
            Loader::SystemdBoot => {
                // an EFI partition kept as it is gets systemd-boot only now: until the click another system may start from it
                if !esp_formatted {
                    self.kept_esp()?;
                    self.loader_settings(true)?;
                }
                if crate::beside::windows_boot_manager(std::path::Path::new(&self.t(self.layout.esp))) {
                    self.say(
                        "INFO",
                        &format!(
                            "Windows' boot manager is on the EFI partition {esp}, so Windows is in the boot menu (hold the space \
                                  bar while your computer starts)"
                        ),
                    )?;
                }
            }
        }
        // the firmware's boot entry only now: an install stopped before the Install click (or before this) changed nothing there
        // (it names the EFI partition's disk, which need not be the one of /)
        let esp_disk = disk_of(&esp, &crate::plan::disk_paths(p)).unwrap_or(&disk);
        self.timed("firmware boot entry (efibootmgr)", |me| me.boot_entry(esp_disk, &esp))?;
        // Secure Boot's keys and signatures after the Install click (nothing of it before), and before the finishing program, so
        // it signs what it builds; the firmware's keys are only changed at the new system's first start
        let signed = secure_boot && self.timed("Secure Boot: keys and signatures (sbctl)", |me| me.secure_boot_prepare(esp_formatted))?;
        // systemd-boot: the install key's slot goes at the end of step 9, after the boot entry and the signatures and before the
        // OS's last checks: from here on only the password opens the disk
        if encrypted && self.os.boot_loader == Loader::SystemdBoot {
            self.remove_install_key(&arg(&work.root_part)?)?;
        }
        self.step(10)?;
        if let Some(finish) = self.os.finish.clone().filter(|f| py::exists(&self.t(f))) {
            let r = self.timed("the system's last checks", |me| me.inside(&[finish], None, false))?;
            self.say_warnings(&r.stdout)?;
            if r.code != 0 {
                let said = if r.stdout.is_empty() { &r.stderr } else { &r.stdout };
                return stop(format!("the last checks of the new system failed: {}", tail_chars(pycompat::strip(said), 400)));
            }
        }
        // the first start's enrollment is armed only now, when the OS's last checks held and everything is found signed after them
        if signed {
            if let Some(files) = self.timed("Secure Boot: are the boot files signed (sbctl)", |me| me.secure_boot_check(esp_formatted))? {
                self.secure_boot_arm(files)?;
            }
        }
        self.old_keys_go(&kept)?;
        self.write_timing()?;
        self.write_log()?;
        if let Some(left) = self.unmount_all()? {
            self.say("WARN", &left)?;
        }
        // DONE with the milliseconds since the program started
        let ms = self.timing.now();
        self.say("DONE", &ms.to_string())
    }
}

/// A file's bytes, written anew (no link followed: an old file or link there is replaced).
pub(crate) fn write_bytes(path: &str, data: &[u8]) -> R<()> {
    let _ = std::fs::remove_file(path);
    std::fs::write(path, data).map_err(|e| py::oserror(&e, path))
}

/// A program's own arguments, without the chroot and search path around it (`inside_argv`), nor the namespaces.
fn own_argv(argv: &[String]) -> &[String] {
    let own = if argv.first().map(String::as_str) == Some("chroot") { argv.get(4..).unwrap_or(&[]) } else { argv };
    if own.first().map(String::as_str) == Some("unshare") {
        let program = own.iter().skip(1).position(|a| !a.starts_with("--")).map_or(own.len(), |n| n + 1);
        &own[program..]
    } else {
        own
    }
}

/// A program's output, or the install stopped with its error output when it did not exit 0.
fn checked(argv: &[String], r: Output) -> R<Output> {
    if r.code != 0 {
        let shown = own_argv(argv);
        let head = shown[..shown.len().min(3)].join(" ");
        let said = if r.stderr.is_empty() { &r.stdout } else { &r.stderr };
        return stop(format!("{head} failed: {}", tail_chars(pycompat::strip(said), 400)));
    }
    Ok(r)
}

/// Why a disk or a partition that something holds stops the install.
fn in_use(dev: &str) -> String {
    format!(
        "{dev} is in use (something on it is open, such as an encrypted partition, an LVM, or a RAID). Nothing was changed. Close \
             it, or restart your computer, then install again"
    )
}

/// What nothing may hold open when a manual plan's changes begin: each of its `disks` whose table is written anew or gets partitions, and
/// elsewhere the partitions that are deleted, formatted or mounted.
fn to_be_free(p: &Py, disks: &[Disk]) -> Vec<String> {
    let mut out = vec![];
    for (changes, d) in on_disks(p).zip(disks) {
        if ["new_table", "create", "shrink"].iter().any(|key| changes.at(key).truthy()) {
            out.push(d.path.as_str().unwrap_or("").to_string());
        }
        let goes = |q: &crate::disks::Part| {
            let deleted = changes.at("delete").as_list().unwrap_or(&[]);
            let used = p.at("use").as_list().unwrap_or(&[]);
            deleted.iter().any(|n| n.whole() == Some(q.number.value)) || used.iter().any(|u| u.at("part") == &q.path)
        };
        let parts = d.partitions.iter().filter(|q| !changes.at("new_table").truthy() && goes(q));
        out.extend(parts.filter_map(|q| q.path.as_str()).map(str::to_string));
    }
    out
}

/// What a manual plan leaves on one of its disks.
struct Changed<'a> {
    disk: &'a Disk,
    deleted: Vec<Int>,
}

impl Changed<'_> {
    fn is_deleted(&self, n: i128) -> bool {
        self.deleted.iter().any(|x| x.value == n && x.value.abs() < crate::pyjson::CLAMP)
    }

    /// The partition `dev` of this disk that is still there (a path given twice is the last partition's).
    fn kept(&self, dev: &str) -> Option<&crate::disks::Part> {
        self.disk.partitions.iter().rev().find(|q| q.path.as_str() == Some(dev)).filter(|q| !self.is_deleted(q.number.value))
    }
}

/// What the plan's `changes` on the disk `d` leave there: the partitions they name exist and are not in use, and the new ones fit in
/// free space. An error in words otherwise (`on`: which disk, where the plan has more than one).
fn changed<'a>(changes: &'a Py, d: &'a Disk, uses: &[Py], on: &str, loader: Loader) -> R<Result<Changed<'a>, String>> {
    for q in &d.partitions {
        if matches!(q.path, Py::List(_) | Py::Dict(_)) {
            return crash(format!("unhashable type: '{}'", q.path.type_name()));
        }
    }
    // {q["number"]: q}: a number given twice keeps the last partition
    let by_num = |n: i128| d.partitions.iter().rev().find(|q| q.number.value == n);
    let new_table = changes.at("new_table").truthy();
    let mut deleted: Vec<Int> = if new_table {
        d.partitions.iter().map(|q| q.number.clone()).collect()
    } else {
        let named = changes.at("delete").as_list().unwrap_or(&[]);
        named.iter().filter_map(|n| if let Py::Int(i) = n { Some(i.clone()) } else { None }).collect()
    };
    deleted.sort_by(|a, b| (a.value, a.text.len(), &a.text).cmp(&(b.value, b.text.len(), &b.text)));
    deleted.dedup();
    let creates = changes.at("create").as_list().unwrap_or(&[]);
    // (a further disk that is only used as it is needs no table)
    let changes_nothing = !on.is_empty() && deleted.is_empty() && creates.is_empty();
    if !new_table && !d.table.truthy() && !changes_nothing {
        return Ok(Err(format!("the disk{} doesn't have a partition table. Create a new one", on.replace(" on", ""))));
    }
    for n in &deleted {
        match by_num(n.value).filter(|_| n.value.abs() < crate::pyjson::CLAMP) {
            None => return Ok(Err(format!("there's no partition {} to delete{on}", n.text))),
            Some(q) if q.mounted => return Ok(Err(format!("{} is in use (mounted)", q.path.py_str()))),
            Some(_) => {}
        }
    }
    let here = |part: &str| match part.strip_prefix("new:") {
        Some(id) => creates.iter().any(|c| c.at("id").as_str() == Some(id)),
        None => d.partitions.iter().any(|q| q.path.as_str() == Some(part)),
    };
    let starts = |u: &Py| [Some(ESP_ROLE), Some(BOOT_ROLE)].contains(&u.at("mount").as_str());
    let boot = uses.iter().any(|u| starts(u) && u.at("part").as_str().is_some_and(here));
    let cannot = |why: String| Ok(Err(format!("can't make these changes to {}: {why}", d.path.py_str())));
    if !new_table {
        let changes_it = !deleted.is_empty() || !creates.is_empty() || changes.at("shrink") != &Py::None;
        if let Some(why) = crate::disks::table_problem(d.table.as_str().unwrap_or(""), changes_it, boot) {
            return cannot(why);
        }
        let first = d.first_usable.filter(|first| creates.iter().any(|c| c.at("start").whole().unwrap_or(0) < *first));
        if let Some(first) = first {
            return cannot(format!(
                "its partition table keeps the first {} MB free, where a new partition would start. Use the partition that's there now \
                 instead of deleting it, or create a new partition table",
                (first + MIB - 1) / MIB
            ));
        }
    }
    if !new_table && d.table.as_str() == Some("dos") {
        let parts: Vec<_> = d.partitions.iter().map(|q| (q.number.value, q.start.value, q.size.value)).collect();
        let whole = |c: &Py, key: &str| c.at(key).whole().unwrap_or(0);
        let new: Vec<_> = creates.iter().map(|c| (whole(c, "start"), whole(c, "start") + whole(c, "size"))).collect();
        let boot = boot && loader == Loader::SystemdBoot;
        let gone: Vec<i128> = deleted.iter().map(|n| n.value).collect();
        if let Some(why) = crate::disks::mbr_problem(&parts, &gone, &new, boot, d.mbr) {
            return cannot(why);
        }
    }
    let after = Changed { disk: d, deleted };
    // Windows' NTFS partition to be shrunk first (YGG-309), and its new size, which counts for the free space
    let shrink = match changes.at("shrink") {
        Py::None => None,
        sh => Some((sh.at("part").as_str().unwrap_or(""), sh.at("size").whole().unwrap_or(0))),
    };
    if let Some((partname, size)) = shrink {
        if let Some(problem) = shrink_problem(partname, size, after.kept(partname).filter(|_| !new_table), d, uses) {
            return Ok(Err(problem));
        }
    }
    let size_now = |q: &crate::disks::Part| shrink.filter(|(dev, _)| q.path.as_str() == Some(*dev)).map_or(q.size.value, |(_, size)| size);
    let kept: Vec<(i128, i128)> =
        d.partitions.iter().filter(|q| !after.is_deleted(q.number.value)).map(|q| (q.start.value, size_now(q))).collect();
    let gaps = free_space(&kept, MIB, d.size.value - MIB);
    let mut taken: Vec<(i128, i128)> = vec![];
    for c in creates {
        let (start, size) = (c.at("start").whole().unwrap_or(0), c.at("size").whole().unwrap_or(0));
        let inside_gap = gaps.iter().any(|g| g.0 <= start && start + size <= g.0 + g.1);
        let overlaps = taken.iter().any(|t| start < t.0 + t.1 && t.0 < start + size);
        if !inside_gap || overlaps || start.rem_euclid(MIB) != 0 {
            return Ok(Err(format!("a new partition doesn't fit in the free space{on}")));
        }
        taken.push((start, size));
    }
    Ok(Ok(after))
}

/// A manual plan against its disks as they are now (`disks`, the one of / first): what it changes on each fits there (`changed`), the
/// partitions it uses are there, / is big enough, and the EFI partition has room for what the install writes there (esp.rs: free
/// space on one kept as it is, size on one formatted or made); with systemd-boot (`loader`) a boot partition, or an EFI partition
/// that holds /boot, has room for the start-up images too (esp.rs `BOOT_MIN`), and is on the EFI partition's disk. An error, or None.
pub fn manual_fits(p: &Py, disks: &[Disk], loader: Loader) -> R<Option<String>> {
    let uses = p.at("use").as_list().unwrap_or(&[]);
    let mut after: Vec<Changed> = vec![];
    for (changes, d) in on_disks(p).zip(disks) {
        let on = if disks.len() > 1 { format!(" on {}", d.path.py_str()) } else { String::new() };
        match changed(changes, d, uses, &on, loader)? {
            Ok(c) => after.push(c),
            Err(problem) => return Ok(Some(problem)),
        }
    }
    // with systemd-boot and no boot partition, the EFI partition is /boot
    let esp_holds_boot = loader == Loader::SystemdBoot && !uses.iter().any(|u| u.at("mount").as_str() == Some(BOOT_ROLE));
    // the disks (by their place in the plan) of the EFI partition and a boot partition
    let (mut esp_on, mut boot_on) = (None, None);
    for u in uses {
        let partname = index(u, "part")?.as_str().unwrap_or("").to_string();
        let mount = index(u, "mount")?.as_str().unwrap_or("").to_string();
        let (place, size) = if let Some(id) = partname.strip_prefix("new:") {
            let made = on_disks(p).enumerate().find_map(|(i, changes)| {
                let made = changes.at("create").as_list().unwrap_or(&[]).iter().rev().find(|c| c.at("id").as_str() == Some(id))?;
                Some((i, made.at("size").whole().unwrap_or(0)))
            });
            made.unwrap_or((0, 0))
        } else {
            let Some((i, q)) = after.iter().enumerate().find_map(|(i, c)| Some((i, c.kept(&partname)?))) else {
                let on: Vec<String> = after.iter().map(|c| c.disk.path.py_str()).collect();
                return Ok(Some(format!("{partname} isn't a partition on {} (or it's being deleted)", on.join(" or "))));
            };
            if q.mounted {
                return Ok(Some(format!("{partname} is in use (mounted)")));
            }
            if let Some(problem) = crate::disks::extended_problem(&partname, q.number.value, q.size.value) {
                return Ok(Some(problem));
            }
            let keep = *index(u, "format")? == Py::None;
            if keep && mount == ESP_ROLE && q.fstype.as_str() != Some("vfat") {
                return Ok(Some(format!(
                    "{partname} doesn't have a FAT file system, so it can't be used as the EFI partition as it is. \
                                        Format it"
                )));
            }
            let kept = || crate::disks::kept_problem(&partname, q.fstype.as_str().unwrap_or(""), &mount);
            if let Some(problem) = (keep && mount != ESP_ROLE).then(kept).flatten() {
                return Ok(Some(problem));
            }
            if keep && mount == ESP_ROLE {
                if let Some(problem) = crate::esp::kept_problem(&partname, q.size.value, q.fs_free, loader) {
                    return Ok(Some(problem));
                }
                // kept: its free space counts, not its size
                esp_on = Some(i);
                continue;
            }
            (i, q.size.value)
        };
        match mount.as_str() {
            "/" if place != 0 => return Ok(Some("the system (/) has to be on the disk the plan names first".into())),
            "/" if size < MIN_ROOT => return Ok(Some(format!("/ needs at least {} GB", MIN_ROOT / GIB))),
            ESP_ROLE => {
                esp_on = Some(place);
                if let Some(problem) = crate::esp::formatted_problem(size) {
                    return Ok(Some(problem));
                }
            }
            BOOT_ROLE => boot_on = Some(place),
            _ => {
                let made = index(u, "format")?.as_str();
                let small = made.and_then(|format| crate::disks::small_problem(&mount, format, size, p.at("encrypt").truthy()));
                if small.is_some() {
                    return Ok(small);
                }
            }
        }
        let holds_boot = mount == BOOT_ROLE || (mount == ESP_ROLE && esp_holds_boot);
        if let Some(problem) = crate::esp::boot_problem(size, mount == ESP_ROLE).filter(|_| holds_boot) {
            return Ok(Some(problem));
        }
    }
    if boot_on.is_some() && boot_on != esp_on {
        return Ok(Some(
            "the boot partition (/boot) must be on the same disk as the EFI partition, because systemd-boot only looks for it there".into(),
        ));
    }
    Ok(None)
}

/// What is wrong with shrinking `partname` (`q`, None when it is not a partition on the disk or is being deleted) to `size`
/// bytes (YGG-309), or None: an NTFS partition, not in use or used by the plan, made smaller and ending on a MiB, and no smaller
/// than Windows' smallest (ntfs.rs), with nothing the root side found against shrinking it now.
fn shrink_problem(partname: &str, size: i128, q: Option<&crate::disks::Part>, d: &Disk, uses: &[Py]) -> Option<String> {
    let Some(q) = q else {
        return Some(format!("{partname} isn't a partition on {} (or it's being deleted)", d.path.py_str()));
    };
    if q.fstype.as_str() != Some("ntfs") {
        return Some(format!("{partname} isn't an NTFS partition. Only Windows' NTFS partition can be shrunk"));
    }
    if q.mounted {
        return Some(format!("{partname} is in use (mounted)"));
    }
    if uses.iter().any(|u| u.at("part").as_str() == Some(partname)) {
        return Some(format!("{partname} is being shrunk, so it can't also be used for the new system"));
    }
    if size <= 0 || size >= q.size.value {
        return Some(format!("the new size doesn't make {partname} smaller"));
    }
    if (q.start.value + size) % MIB != 0 {
        return Some(format!("{partname} shrunk to {size} bytes wouldn't end on a MiB boundary"));
    }
    let Some(n) = &q.ntfs else {
        return Some(format!("Windows' partition {partname} was not checked before shrinking it"));
    };
    if let Some(why) = &n.refused {
        return Some(format!("can't shrink Windows' partition {partname} right now: {why}"));
    }
    if size < n.smallest() {
        return Some(format!(
            "Windows' partition {partname} can't be shrunk below {} MB. Windows uses {} MB of it, and {} GB or 10% of it stays free",
            n.smallest() / MIB,
            n.used / MIB,
            crate::ntfs::KEEP_FREE / GIB
        ));
    }
    None
}

/// A keyring folder copied with its modes (gnupg's private-keys-v1.d is 700, its keys 600): folders and files only, never the
/// agent's sockets or a link.
pub(crate) fn copy_keyring(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let kind = e.file_type()?;
        let to = dst.join(e.file_name());
        if kind.is_dir() {
            copy_keyring(&e.path(), &to)?;
        } else if kind.is_file() {
            std::fs::copy(e.path(), &to)?;
        }
    }
    std::fs::set_permissions(dst, std::fs::Permissions::from_mode(std::fs::metadata(src)?.permissions().mode() & 0o7777))
}

/// The image archiso copied into memory at boot for one that was on the stick (`/run/archiso/bootmnt/<dir>/x86_64/airootfs.sfs`
/// becomes `<copytoram>/airootfs.sfs`): with copytoram, which archiso does by itself for an image under 4 GiB when memory
/// allows, it then unmounts the stick, so the stick's path is gone. None for an image named some other way (an OS's own
/// medium, YGGDRASIL_INSTALL_SFS): that one is never swapped for another.
pub fn ram_copy(sfs: &str, copytoram: &str) -> Option<String> {
    let name = sfs.strip_prefix("/run/archiso/bootmnt/")?.rsplit('/').next()?;
    (!name.is_empty()).then(|| format!("{copytoram}/{name}"))
}

/// Whether this line of efibootmgr's list (in small letters) names the partition with this PARTUUID (blkid's, in small letters). On an
/// MBR disk that is the disk's signature and the partition's number, "0a1b2c3d-01", which the list has as "HD(1,MBR,0xa1b2c3d,...".
fn names_partition(line: &str, partuuid: &str) -> bool {
    let hex = |t: &str| u32::from_str_radix(t, 16).ok();
    let mbr = partuuid.split_once('-').filter(|(disk, _)| disk.len() == 8).and_then(|(disk, n)| Some((hex(disk)?, hex(n)?)));
    match mbr {
        Some((disk, n)) => line.contains(&format!("hd({n},mbr,{disk:#x},")),
        None => !partuuid.is_empty() && line.contains(partuuid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_names_its_partition_by_guid_or_mbr_signature() {
        let guid = "0fc63daf-8483-4772-8e79-3d69d8477de4";
        let gpt = format!("boot0001* example\thd(1,gpt,{guid},0x800,0x100000)/\\efi\\example\\grubx64.efi");
        let mbr = "boot0002* example\thd(1,mbr,0xa1b2c3d,0x800,0x100000)/\\efi\\example\\grubx64.efi";
        assert!(names_partition(&gpt, guid) && !names_partition(mbr, guid));
        assert!(names_partition(mbr, "0a1b2c3d-01"), "the list leaves the leading zero out");
        for other in ["0a1b2c3d-02", "1a1b2c3d-01", "", "0a1b2c3d-"] {
            assert!(!names_partition(mbr, other), "{other:?}");
        }
        assert!(!names_partition(&gpt, "") && !names_partition(&gpt, "0a1b2c3d-01"));
    }

    #[test]
    fn the_home_is_the_accounts_line_in_passwd() {
        let passwd = "root:x:0:0::/root:/bin/bash\nadam:x:1001:1001::/home/adam:/bin/bash\nada:x:1000:1000:Ada:/srv/people/ada:/bin/bash\n";
        assert_eq!(passwd_home(passwd, "ada").as_deref(), Some("/srv/people/ada"));
        assert_eq!(passwd_home(passwd, "adam").as_deref(), Some("/home/adam"));
        assert_eq!(passwd_home(passwd, "ad"), None);
        assert_eq!(passwd_home("", "ada"), None);
        assert_eq!(passwd_home("ada:x:1000:1000::/home/ada\n", "ada"), None, "a line short of a field");
        assert_eq!(passwd_home("ada:x:1000:1000:://srv//./ada/:/bin/bash", "ada").as_deref(), Some("/srv/ada"));
        for odd in ["home/ada", "", "/", "/home/../etc", "/home/ada/.."] {
            assert_eq!(passwd_home(&format!("ada:x:1000:1000::{odd}:/bin/bash\n"), "ada"), None, "{odd}");
        }
    }

    #[test]
    fn grub_settings_replace_the_first_line_or_are_added() {
        let text = "GRUB_DEFAULT=saved\n#GRUB_TIMEOUT=5\nGRUB_CMDLINE_LINUX_DEFAULT=\"loglevel=3\"\n";
        let t = grub_set(text, "GRUB_TIMEOUT", "GRUB_TIMEOUT=2");
        assert_eq!(t, "GRUB_DEFAULT=saved\nGRUB_TIMEOUT=2\nGRUB_CMDLINE_LINUX_DEFAULT=\"loglevel=3\"\n");
        assert_eq!(
            grub_set(&t, "GRUB_DEFAULT", "GRUB_DEFAULT=0"),
            "GRUB_DEFAULT=0\nGRUB_TIMEOUT=2\nGRUB_CMDLINE_LINUX_DEFAULT=\"loglevel=3\"\n"
        );
        assert_eq!(grub_set("X=1\n", "GRUB_X", "GRUB_X=y"), "X=1\nGRUB_X=y\n");
        assert_eq!(grub_set("X=1", "GRUB_X", "GRUB_X=y"), "X=1GRUB_X=y\n", "as the script did: no line break added first");
        assert_eq!(grub_set("#\n  GRUB_X=1\nY\n", "GRUB_X", "GRUB_X=2"), "GRUB_X=2\nY\n", "\\s* crosses line breaks");
        assert_eq!(grub_set("GRUB_DEFAULTS=1\n", "GRUB_DEFAULT", "GRUB_DEFAULT=0"), "GRUB_DEFAULTS=1\nGRUB_DEFAULT=0\n");
    }

    #[test]
    fn locale_gen_lines() {
        let text = "# en_US.UTF-8 UTF-8\n#en_US ISO-8859-1\nde_DE.UTF-8 UTF-8\n";
        assert!(has_locale_line(text, "de_DE.UTF-8"));
        assert!(!has_locale_line(text, "en_US.UTF-8"));
        assert!(!has_locale_line(text, "de_DE"));
        assert_eq!(uncomment_locale(text, "en_US.UTF-8"), "en_US.UTF-8 UTF-8\n#en_US ISO-8859-1\nde_DE.UTF-8 UTF-8\n");
        assert_eq!(uncomment_locale("#\nen_GB.UTF-8 UTF-8\n", "en_GB.UTF-8"), "en_GB.UTF-8 UTF-8\n", "\\s* crosses line breaks");
        assert_eq!(uncomment_locale("#a x\n#a\n#a y\n", "a"), "a x\na\na y\n", "as re.sub does it");
    }

    #[test]
    fn locale_names_as_glibc_keeps_them() {
        assert_eq!(normal_locale("en_US.UTF-8"), "en_US.utf8");
        assert_eq!(normal_locale("en_US.utf8"), "en_US.utf8");
        assert_eq!(normal_locale("de_DE.ISO-8859-1"), "de_DE.iso88591");
        assert_eq!(normal_locale("sr_RS.UTF-8@latin"), "sr_RS.utf8@latin");
        assert_eq!(normal_locale("en_US"), "en_US");
        assert_eq!(normal_locale("ja_JP.8859"), "ja_JP.iso8859");
        assert_eq!(locale_input("de_DE.UTF-8@euro"), "de_DE@euro");
        assert_eq!(locale_input("en_US.UTF-8"), "en_US");
        assert_eq!(locale_input("en_US"), "en_US");
        let gen = "#en_US.UTF-8 UTF-8\nde_DE.UTF-8 UTF-8\nde_DE ISO-8859-1\n";
        assert_eq!(locale_charset(gen, "de_DE.UTF-8").as_deref(), Some("UTF-8"));
        assert_eq!(locale_charset(gen, "de_DE").as_deref(), Some("ISO-8859-1"));
        assert_eq!(locale_charset(gen, "en_US.UTF-8"), None, "a commented line is no line");
    }

    #[test]
    fn python_division() {
        assert_eq!(floor_div(7, 2).unwrap(), 3);
        assert_eq!(floor_div(-7, 2).unwrap(), -4);
        assert_eq!(floor_div(7, -2).unwrap(), -4);
        assert!(floor_div(1, 0).is_err());
        assert_eq!(drop_last("vivaldi-stable.desktop", 8), "vivaldi-stable");
        assert_eq!(drop_last("x", 8), "");
    }

    /// A 500 GB disk beside Windows as lsblk and root's read of the FAT describe it: Windows' EFI partition (`esp_mib` big,
    /// `esp_free` bytes free on it), its reserved partition, Windows, and the free space at the end.
    fn beside_windows(esp_mib: i128, esp_free: Option<i128>) -> Disk {
        let part = |n: i128, start: i128, size: i128, fs: &str, efi: bool, fs_free: Option<i128>| crate::disks::Part {
            path: s(&format!("/dev/vda{n}")),
            number: Int::new(n),
            start: Int::new(start),
            size: Int::new(size),
            fstype: s(fs),
            label: s(""),
            efi,
            recovery: None,
            mounted: false,
            fs_free,
            ntfs: None,
            windows_boot: None,
            extended_end: None,
        };
        let windows = 200 * GIB;
        Disk {
            path: s("/dev/vda"),
            size: Int::new(500 * GIB),
            model: String::new(),
            removable: false,
            transport: s("nvme"),
            big_enough: true,
            sector: 512,
            table: s("gpt"),
            fstype: s(""),
            label: s(""),
            seen: String::new(),
            partitions: vec![
                part(1, MIB, esp_mib * MIB, "vfat", true, esp_free),
                part(2, (1 + esp_mib) * MIB, 16 * MIB, "", false, None),
                part(3, (17 + esp_mib) * MIB, windows, "ntfs", false, None),
            ],
            free: vec![],
            mbr: None,
            first_usable: None,
        }
    }

    /// The new system in the free space after Windows, with Windows' EFI partition kept as it is (`esp_format`: null) or
    /// formatted.
    fn beside_windows_plan(esp_mib: i128, esp_format: &str) -> Py {
        let start = (17 + esp_mib) * MIB + 200 * GIB;
        loads(
            &format!(
                r#"{{"disk": "/dev/vda", "mode": "manual", "new_table": false, "delete": [],
                "create": [{{"id": "a", "start": {start}, "size": {}, "kind": "linux"}}],
                "use": [{{"part": "/dev/vda1", "mount": "/boot/efi", "format": {esp_format}}},
                        {{"part": "new:a", "mount": "/", "format": "btrfs"}}]}}"#,
                100 * GIB
            ),
            OTHER_NESTING,
        )
        .unwrap()
    }

    /// YGG-309: a plan that shrinks Windows' partition (to 150 GB here) and puts the new system in the room made: refused
    /// unless it is Windows' NTFS partition, read before (step 1 or --probe) and not refused, shrunk no further than it keeps,
    /// ending on a MiB, and not used for the new system as well.
    #[test]
    fn a_shrink_of_windows_is_checked_before_anything_runs() {
        let windows_at = 117 * MIB;
        // the plan: `shrink` (none: Windows kept whole), the new / at `start`, and `more` partitions used
        let plan = |shrink: Option<(&str, i128)>, start: i128, more: &str| {
            let shrink = shrink.map(|(part, size)| format!(r#""shrink": {{"part": "{part}", "size": {size}}},"#)).unwrap_or_default();
            loads(
                &format!(
                    r#"{{"disk": "/dev/vda", "mode": "manual", "new_table": false, "delete": [], {shrink}
                    "create": [{{"id": "a", "start": {start}, "size": {}, "kind": "linux"}}],
                    "use": [{{"part": "/dev/vda1", "mount": "/boot/efi", "format": null}}, {more}
                            {{"part": "new:a", "mount": "/", "format": "btrfs"}}]}}"#,
                    100 * GIB
                ),
                OTHER_NESTING,
            )
            .unwrap()
        };
        let to = |part: &str, size: i128| plan(Some((part, size)), windows_at + size, "");
        let read = |n: Option<crate::ntfs::Ntfs>| {
            let mut d = beside_windows(100, Some(200 * MIB));
            d.partitions[2].ntfs = n;
            d
        };
        let fine = || read(Some(crate::ntfs::Ntfs { used: 60 * GIB, min: 55 * GIB, windows: true, refused: None }));
        let refused = |p: &Py, d: &Disk| manual_fits(p, std::slice::from_ref(d), Loader::Grub).unwrap().unwrap_or_default();
        let shrunk = to("/dev/vda3", 150 * GIB);
        assert_eq!(manual_fits(&shrunk, &[fine()], Loader::Grub).unwrap(), None);
        // the same new partition without the shrink overlaps Windows
        assert!(manual_fits(&plan(None, windows_at + 150 * GIB, ""), &[fine()], Loader::Grub).unwrap().is_some());
        assert_eq!(refused(&shrunk, &read(None)), "Windows' partition /dev/vda3 was not checked before shrinking it");
        let hibernated = read(Some(crate::ntfs::Ntfs::refused(crate::ntfs::Refusal::Hibernated)));
        assert!(refused(&shrunk, &hibernated).starts_with(
            "can't shrink Windows' partition /dev/vda3 right now: Windows is hibernated or was shut down with Fast Startup \
                          on"
        ));
        // 60 GB used: 80 GB at least (60 + 20; a tenth free decides from 180 GB used on)
        assert_eq!(
            refused(&to("/dev/vda3", 70 * GIB), &fine()),
            "Windows' partition /dev/vda3 can't be shrunk below 81920 MB. Windows uses 61440 MB of it, and 20 GB or 10% of it stays free"
        );
        assert_eq!(manual_fits(&to("/dev/vda3", 80 * GIB), &[fine()], Loader::Grub).unwrap(), None);
        assert_eq!(
            refused(&to("/dev/vda1", 50 * MIB), &fine()),
            "/dev/vda1 isn't an NTFS partition. Only Windows' NTFS partition can be shrunk"
        );
        assert_eq!(refused(&to("/dev/vda3", 200 * GIB), &fine()), "the new size doesn't make /dev/vda3 smaller");
        assert_eq!(
            refused(&plan(Some(("/dev/vda3", 150 * GIB + 512)), windows_at + 151 * GIB, ""), &fine()),
            format!("/dev/vda3 shrunk to {} bytes wouldn't end on a MiB boundary", 150 * GIB + 512)
        );
        assert_eq!(refused(&to("/dev/vda9", 150 * GIB), &fine()), "/dev/vda9 isn't a partition on /dev/vda (or it's being deleted)");
        let mut mounted = fine();
        mounted.partitions[2].mounted = true;
        assert_eq!(refused(&shrunk, &mounted), "/dev/vda3 is in use (mounted)");
        // shrunk, and used for the new system as well
        let twice =
            plan(Some(("/dev/vda3", 150 * GIB)), windows_at + 150 * GIB, r#"{"part": "/dev/vda3", "mount": "/home", "format": null},"#);
        assert_eq!(refused(&twice, &fine()), "/dev/vda3 is being shrunk, so it can't also be used for the new system");
    }

    /// YGG-267: Windows' own 100 MB EFI partition is used as it is when its file system has room for GRUB and for Windows'
    /// own updates after it; one too full is refused, and says how much is free and why more is needed.
    #[test]
    fn windows_own_100_mb_efi_partition_is_kept_when_it_has_room() {
        use crate::esp::tests::{fat_image, windows_files};
        let mib = MIB as u64;
        let fat_free = |files: &[u64]| crate::esp::free_bytes(&mut std::io::Cursor::new(fat_image(100 * mib, 512, 2, 32, files).0));
        let usual = fat_free(&windows_files()).unwrap();
        let kept = beside_windows_plan(100, "null");
        assert_eq!(manual_fits(&kept, &[beside_windows(100, Some(usual))], Loader::Grub).unwrap(), None);
        // a maker's firmware updates left on it besides Windows' own files: too little free
        let mut crowded = windows_files();
        crowded.extend([18 * mib, 18 * mib, 10 * mib]);
        let full = fat_free(&crowded).unwrap();
        assert_eq!(full / MIB, 17);
        assert_eq!(
            manual_fits(&kept, &[beside_windows(100, Some(full))], Loader::Grub).unwrap().as_deref(),
            Some(
                "the EFI partition /dev/vda1 has 17 MB free, but installing next to what's on it needs 18 MB free (2 MB for the boot \
                 menu, and 16 MB so the system already there can update its own startup files)"
            )
        );
        // its free space unknown: a small one is not used blind, one of the old minimum's size is
        assert!(manual_fits(&kept, &[beside_windows(100, None)], Loader::Grub)
            .unwrap()
            .unwrap()
            .starts_with("couldn't read the free space"));
        assert_eq!(manual_fits(&beside_windows_plan(300, "null"), &[beside_windows(300, None)], Loader::Grub).unwrap(), None);
        // formatted for the install, its size counts, not what was on it
        let formatted = beside_windows_plan(100, r#""vfat""#);
        assert_eq!(
            manual_fits(&formatted, &[beside_windows(100, Some(usual))], Loader::Grub).unwrap().as_deref(),
            Some("a new or newly formatted EFI partition needs at least 260 MB")
        );
        assert_eq!(manual_fits(&beside_windows_plan(300, r#""vfat""#), &[beside_windows(300, Some(0))], Loader::Grub).unwrap(), None);
    }

    /// YGG-443: with systemd-boot a boot partition, and an EFI partition that holds /boot (no boot partition beside it),
    /// needs room for the start-up images: 1 GiB at least (esp.rs `BOOT_MIN`); with GRUB the EFI partition's own rule.
    #[test]
    fn with_systemd_boot_the_boot_partition_needs_a_gigabyte() {
        let start = 317 * MIB + 200 * GIB;
        // Windows' EFI partition kept, a new boot partition of `boot` bytes, then /
        let beside = |boot: i128| {
            loads(
                &format!(
                    r#"{{"disk": "/dev/vda", "mode": "manual", "new_table": false, "delete": [],
                    "create": [{{"id": "b", "start": {start}, "size": {boot}, "kind": "xbootldr"}},
                               {{"id": "a", "start": {}, "size": {}, "kind": "linux"}}],
                    "use": [{{"part": "/dev/vda1", "mount": "/boot/efi", "format": null}},
                            {{"part": "new:b", "mount": "/boot", "format": "vfat"}},
                            {{"part": "new:a", "mount": "/", "format": "btrfs"}}]}}"#,
                    start + GIB,
                    100 * GIB
                ),
                OTHER_NESTING,
            )
            .unwrap()
        };
        let d = beside_windows(300, Some(200 * MIB));
        assert_eq!(manual_fits(&beside(crate::esp::BOOT_MIN), std::slice::from_ref(&d), Loader::SystemdBoot).unwrap(), None);
        assert_eq!(
            manual_fits(&beside(crate::esp::BOOT_MIN - 1), std::slice::from_ref(&d), Loader::SystemdBoot).unwrap().as_deref(),
            Some("the boot partition (/boot) needs at least 1 GB")
        );
        // an EFI partition made for the install, with no boot partition: it is /boot
        let esp = |size: i128| {
            loads(
                &format!(
                    r#"{{"disk": "/dev/vda", "mode": "manual", "new_table": false, "delete": [],
                    "create": [{{"id": "e", "start": {start}, "size": {size}, "kind": "efi"}},
                               {{"id": "a", "start": {}, "size": {}, "kind": "linux"}}],
                    "use": [{{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}},
                            {{"part": "new:a", "mount": "/", "format": "btrfs"}}]}}"#,
                    start + GIB,
                    100 * GIB
                ),
                OTHER_NESTING,
            )
            .unwrap()
        };
        assert_eq!(manual_fits(&esp(crate::esp::BOOT_MIN), std::slice::from_ref(&d), Loader::SystemdBoot).unwrap(), None);
        assert_eq!(
            manual_fits(&esp(crate::esp::BOOT_MIN - 1), std::slice::from_ref(&d), Loader::SystemdBoot).unwrap().as_deref(),
            Some("an EFI partition that also contains /boot needs at least 1 GB")
        );
        assert_eq!(
            manual_fits(&esp(crate::esp::BOOT_MIN - 1), std::slice::from_ref(&d), Loader::Grub).unwrap(),
            None,
            "GRUB's /boot is inside /"
        );
        // an existing partition as the boot partition: its own size counts
        let with_boot = beside_windows(300, Some(200 * MIB));
        let part = |n: i128, size: i128| crate::disks::Part {
            path: s(&format!("/dev/vda{n}")),
            number: Int::new(n),
            start: Int::new(start),
            size: Int::new(size),
            fstype: s("vfat"),
            label: s(""),
            efi: false,
            mounted: false,
            recovery: None,
            fs_free: None,
            ntfs: None,
            windows_boot: None,
            extended_end: None,
        };
        let existing = |size: i128| {
            let mut d = with_boot.clone();
            d.partitions.push(part(4, size));
            d
        };
        let on_4 = loads(
            &format!(
                r#"{{"disk": "/dev/vda", "mode": "manual", "new_table": false, "delete": [],
                "create": [{{"id": "a", "start": {}, "size": {}, "kind": "linux"}}],
                "use": [{{"part": "/dev/vda1", "mount": "/boot/efi", "format": null}},
                        {{"part": "/dev/vda4", "mount": "/boot", "format": "vfat"}},
                        {{"part": "new:a", "mount": "/", "format": "btrfs"}}]}}"#,
                start + GIB,
                100 * GIB
            ),
            OTHER_NESTING,
        )
        .unwrap();
        assert_eq!(manual_fits(&on_4, &[existing(crate::esp::BOOT_MIN)], Loader::SystemdBoot).unwrap(), None);
        assert_eq!(
            manual_fits(&on_4, &[existing(crate::esp::BOOT_MIN - 1)], Loader::SystemdBoot).unwrap().as_deref(),
            Some("the boot partition (/boot) needs at least 1 GB")
        );
    }
}
