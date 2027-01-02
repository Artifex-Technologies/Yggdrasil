//! A made-up computer for the tests, in the test process itself: every program the install runs is answered here and written
//! down (nothing is started), and its disks are /dev/vdz and the like. The new system goes into a scratch folder, and the live
//! system's places (integration files, zoneinfo, /sys/firmware/efi, resolv.conf, saved networks) are scratch folders too.

#![allow(dead_code)] // each test file uses its own part

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use install_system::install::Host;
use install_system::py::R;
use install_system::pyjson::{dict, int, s, Py};
use install_system::sys::{Clock, Job, Output, System};
use install_system::updates::News;
use install_system::Env;

pub const GB: i128 = 1024 * 1024 * 1024;
/// The search path programs inside the new system get (install.rs).
pub const INSIDE_PATH: &str = "PATH=/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin";
pub const MIB: i128 = 1024 * 1024;
pub const ACCOUNT_PW: &str = "pw-ACCOUNT-1";
pub const DISK_PW: &str = "pw-DISK-secret-2";

/// A scratch folder, removed afterwards.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new() -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!("install-system-it-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }

    pub fn path(&self, rest: &str) -> String {
        format!("{}/{}", self.0.display(), rest.trim_start_matches('/'))
    }

    pub fn write(&self, rest: &str, text: &str) {
        let p = self.path(rest);
        std::fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug)]
pub struct Partition {
    pub n: u32,
    pub start: i128,
    pub sectors: i128,
    pub fstype: String,
    pub efi: bool,
    pub mounted: bool,
    /// the free bytes on its FAT file system, as root reads them (None: not a FAT, or unreadable)
    pub fat_free: Option<i128>,
    /// what is on its file system (path, text): put where it is mounted
    pub files: Vec<(String, String)>,
    /// an NTFS file system, as ntfsresize, ntfscat and ntfsls find it
    pub ntfs: Option<Ntfs>,
}

/// An NTFS file system on a made-up partition (YGG-309).
#[derive(Clone, Debug)]
pub struct Ntfs {
    /// the file system's size (a shrink makes it smaller), its bytes in use and ntfsresize's smallest size for it
    pub size: i128,
    pub used: i128,
    pub min: i128,
    /// marked to be checked (Windows' dirty flag; ntfsresize sets it as it shrinks)
    pub dirty: bool,
    /// hiberfil.sys's bytes (None: no such file)
    pub hiberfil: Option<Vec<u8>>,
    /// the start of the journal ($LogFile)
    pub journal: Vec<u8>,
    /// a Windows folder at its root
    pub windows: bool,
}

/// A journal ($LogFile) of `len` bytes as Windows leaves it: two restart pages (4 KiB each, version `major`.`minor`, one
/// client in use, marked clean or not), the rest emptied (0xFF). The pages are byte for byte those of ntfs.rs's tests, which
/// ntfs-3g.probe read the same way in an image (tests/ntfs_images.rs writes them into real ones).
pub fn journal(len: usize, version: (u16, u16), clean: bool) -> Vec<u8> {
    journal_of_pages(4096, len, version, clean)
}

/// The same from a Windows whose memory pages are `size` bytes, a restart page's size.
pub fn journal_of_pages(size: usize, len: usize, (major, minor): (u16, u16), clean: bool) -> Vec<u8> {
    let blocks = size / 512;
    let page = |lsn: i64| {
        // the restart area begins after the update sequence: its number and two bytes for each 512
        let ra = (0x1E + 2 * (1 + blocks)).next_multiple_of(8).max(0x30);
        let mut b = vec![0u8; size];
        let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
        put(0, b"RSTR");
        put(4, &0x1Eu16.to_le_bytes());
        put(6, &(1 + blocks as u16).to_le_bytes());
        put(16, &(size as u32).to_le_bytes());
        put(20, &4096u32.to_le_bytes());
        put(24, &(ra as u16).to_le_bytes());
        put(26, &minor.to_le_bytes());
        put(28, &major.to_le_bytes());
        // the restart area: its LSN, one client (none free, the first in use), clean or not, the journal's size
        put(ra, &lsn.to_le_bytes());
        put(ra + 8, &1u16.to_le_bytes());
        put(ra + 10, &0xFFFFu16.to_le_bytes());
        put(ra + 12, &0u16.to_le_bytes());
        put(ra + 14, &(if clean { 2u16 } else { 0 }).to_le_bytes());
        // the sequence numbers' bits, as many as the journal's size leaves of 67
        put(ra + 16, &(67 - (usize::BITS - len.leading_zeros())).to_le_bytes());
        put(ra + 20, &0xD0u16.to_le_bytes());
        put(ra + 22, &0x30u16.to_le_bytes());
        put(ra + 24, &(len as i64).to_le_bytes());
        put(ra + 36, &0x30u16.to_le_bytes());
        put(ra + 38, &0x40u16.to_le_bytes());
        put(ra + 40, &1u32.to_le_bytes());
        // its client, "NTFS"
        let c = ra + 0x30;
        put(c, &lsn.to_le_bytes());
        put(c + 8, &lsn.to_le_bytes());
        put(c + 16, &0xFFFFu16.to_le_bytes());
        put(c + 18, &0xFFFFu16.to_le_bytes());
        put(c + 20, &1u16.to_le_bytes());
        put(c + 28, &8u32.to_le_bytes());
        for (i, ch) in "NTFS".encode_utf16().enumerate() {
            put(c + 32 + 2 * i, &ch.to_le_bytes());
        }
        // the update sequence: number 1 at the end of each 512 bytes (the bytes it stands for are zero)
        put(0x1E, &1u16.to_le_bytes());
        for i in 1..=blocks {
            put(i * 512 - 2, &1u16.to_le_bytes());
        }
        b
    };
    let mut log = page(0x1000);
    log.extend(page(0x1000));
    log.resize(len, 0xFF);
    log
}

impl Ntfs {
    /// Windows shut down fully: no hibernation file, the journal emptied, nothing marked.
    pub fn clean(size: i128, used: i128, min: i128) -> Ntfs {
        Ntfs { size, used, min, dirty: false, hiberfil: None, journal: vec![0xFF; 140_000], windows: true }
    }
}

/// What a made-up MBR table's extended partition has as its `fstype`: lsblk says 1 KiB of it, sfdisk its size.
pub const EXTENDED: &str = "extended";

/// The salt of the key in a slot that SECRET opens: another one for each key.
pub fn salt_of(secret: &[u8]) -> String {
    format!("salt{:x}", secret.iter().fold(7u64, |sum, b| sum.wrapping_mul(31).wrapping_add(*b as u64)))
}

/// A LUKS2 token: number, type, the slots it names, and the salt that the installer's has.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub number: String,
    pub kind: String,
    pub slots: Vec<String>,
    pub salt: Option<String>,
}

/// An encrypted partition with something on it, as cryptsetup sees it: what opens each slot, and its tokens.
#[derive(Clone, Debug, Default)]
pub struct Luks {
    pub inside: String,
    pub slots: Vec<(String, Vec<u8>)>,
    pub tokens: Vec<Token>,
    pub label: String,
    /// `cryptsetup reencrypt` was begun and not ended
    pub unfinished: bool,
    /// LUKS1 has no tokens, and nothing that --dump-json-metadata could show
    pub first_version: bool,
    /// Its header in this file instead, for the real cryptsetup (which opens nothing here: that needs root)
    pub image: Option<std::path::PathBuf>,
}

impl Luks {
    /// What cryptsetup does with ARGV on the partition DEV: its exit code and what it prints.
    fn cryptsetup(&mut self, argv: &[String], stdin: Option<&str>, dev: &str) -> Output {
        let after = |flag: &str| argv.iter().position(|a| a == flag).map(|i| argv[i + 1].clone());
        let opens = argv[1] == "open";
        if let Some(image) = &self.image {
            use std::io::Write;
            let mut real: Vec<String> = argv[1..].iter().map(|a| if a == dev { image.display().to_string() } else { a.clone() }).collect();
            if opens && !argv.iter().any(|a| a == "--test-passphrase") {
                real.pop();
                real.retain(|a| a != "--readonly");
                real.push("--test-passphrase".into());
            }
            let mut c = std::process::Command::new("cryptsetup");
            c.args(real).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            let mut child = c.spawn().unwrap();
            child.stdin.take().unwrap().write_all(stdin.unwrap_or("").as_bytes()).unwrap();
            let r = child.wait_with_output().unwrap();
            return out(r.status.code().unwrap(), &String::from_utf8_lossy(&r.stdout), &String::from_utf8_lossy(&r.stderr));
        }
        let secret = after("--key-file").map(|k| if k == "-" { stdin.unwrap().as_bytes().to_vec() } else { std::fs::read(k).unwrap() });
        let found = |slots: &[(String, Vec<u8>)]| slots.iter().find(|(_, s)| Some(s) == secret.as_ref()).map(|(n, _)| n.clone());
        match argv[1].as_str() {
            // (cryptsetup asks the tokens first: the TPM gives its key whatever was typed)
            "open" if self.tokens.iter().any(|t| t.kind == "systemd-tpm2") && !argv.iter().any(|a| a == "--disable-external-tokens") => {
                out(0, "", "")
            }
            "open" => match after("--key-slot") {
                Some(n) if !self.slots.iter().any(|(slot, s)| *slot == n && Some(s) == secret.as_ref()) => out(2, "", "No key available\n"),
                None if found(&self.slots).is_none() => out(2, "", "No key available with this passphrase.\n"),
                _ => out(0, "", ""),
            },
            "luksDump" if self.first_version && argv[2] == "--dump-json-metadata" => out(1, "", "Operation not supported\n"),
            "luksDump" if self.first_version => {
                let used = |n: u32| self.slots.iter().any(|(slot, _)| *slot == n.to_string());
                let lines = (0..8).map(|n| format!("Key Slot {n}: {}\n", if used(n) { "ENABLED" } else { "DISABLED" }));
                out(0, &lines.collect::<String>(), "")
            }
            "luksDump" => {
                let slots = self.slots.iter().map(|(n, s)| format!(r#""{n}":{{"type":"luks2","kdf":{{"salt":"{}"}}}}"#, salt_of(s)));
                let slots: Vec<String> = slots.chain(self.unfinished.then(|| r#""31":{"type":"reencrypt"}"#.to_string())).collect();
                let tokens = self.tokens.iter().map(|t| {
                    let salt = t.salt.as_ref().map(|s| format!(r#","salt":"{s}""#)).unwrap_or_default();
                    format!(r#""{}":{{"type":"{}","keyslots":{:?}{salt}}}"#, t.number, t.kind, t.slots)
                });
                let tokens: Vec<String> = tokens.collect();
                out(0, &format!(r#"{{"keyslots":{{{}}},"tokens":{{{}}}}}"#, slots.join(","), tokens.join(",")), "")
            }
            "luksAddKey" => {
                assert!(found(&self.slots).is_some(), "{argv:?}");
                let n = after("--new-key-slot").unwrap_or_else(|| self.slots.len().to_string());
                assert!(!self.slots.iter().any(|(slot, _)| *slot == n), "{argv:?}");
                self.slots.push((n, std::fs::read(argv.last().unwrap()).unwrap()));
                out(0, "", "")
            }
            "token" if argv[2] == "import" => {
                let token = install_system::pyjson::loads(stdin.unwrap(), 20).unwrap();
                let slot = token.at("keyslots").as_list().unwrap()[0].as_str().unwrap().to_string();
                assert!(self.slots.iter().any(|(n, _)| *n == slot), "cryptsetup refuses a token for no slot");
                let number = (0..).map(|n: u32| n.to_string()).find(|n| !self.tokens.iter().any(|t| t.number == *n)).unwrap();
                let salt = token.at("salt").as_str().map(str::to_string);
                self.tokens.push(Token { number, kind: token.at("type").as_str().unwrap().into(), slots: vec![slot], salt });
                out(0, "", "")
            }
            "token" => {
                let n = after("--token-id").unwrap();
                self.tokens.retain(|t| t.number != n);
                out(0, "", "")
            }
            "luksKillSlot" | "luksRemoveKey" => {
                let n = if argv[1] == "luksKillSlot" { argv.last().cloned() } else { found(&self.slots) }.unwrap();
                self.slots.retain(|(slot, _)| *slot != n);
                self.tokens.iter_mut().for_each(|t| t.slots.retain(|slot| *slot != n));
                assert!(argv[1] == "luksRemoveKey" || found(&self.slots).is_some(), "the last key that was given would go");
                out(0, "", "")
            }
            "config" => {
                self.label = after("--label").unwrap();
                out(0, "", "")
            }
            _ => out(0, "", ""),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub path: String,
    pub size: i128,
    pub table: String,
    pub parts: Vec<Partition>,
}

pub fn part_name(disk: &str, n: u32) -> String {
    if disk.ends_with(|c: char| c.is_ascii_digit()) {
        format!("{disk}p{n}")
    } else {
        format!("{disk}{n}")
    }
}

impl Disk {
    pub fn empty(path: &str, size: i128) -> Disk {
        Disk { path: path.into(), size, table: String::new(), parts: vec![] }
    }

    /// 500 GB with Windows: its EFI partition (1, 300 MiB, 270 MiB of it free, Windows' boot manager on it), its reserved
    /// partition (2), Windows (3), and 200 GB free at the end.
    pub fn windows(path: &str) -> Disk {
        let p = |n, start_mib: i128, size_mib: i128, fs: &str, efi: bool| Partition {
            n,
            start: start_mib * 2048,
            sectors: size_mib * 2048,
            fstype: fs.into(),
            efi,
            mounted: false,
            fat_free: efi.then_some(270 * MIB),
            files: if efi { windows_esp_files() } else { vec![] },
            ntfs: None,
        };
        Disk {
            path: path.into(),
            size: 500 * GB,
            table: "gpt".into(),
            parts: vec![p(1, 1, 300, "vfat", true), p(2, 301, 16, "", false), p(3, 317, 299 * 1024, "ntfs", false)],
        }
    }

    /// 500 GB with Windows taking all of it but 4 GiB at the end (too little to install beside it): its EFI partition (1),
    /// its reserved partition (2) and Windows (3: about 495 GiB, 150 GiB in use, shut down fully), Windows' folder on it.
    pub fn windows_full(path: &str) -> Disk {
        let mut d = Disk::windows(path);
        let c = &mut d.parts[2];
        c.sectors = (500 * GB - 4 * GB - MIB) / 512 - c.start;
        c.ntfs = Some(Ntfs::clean(c.sectors * 512, 150 * GB, 140 * GB));
        d
    }
}

/// What Windows keeps on its EFI partition, in the case Windows writes the names: its boot manager, the firmware's fallback
/// copy of it and the boot configuration.
pub fn windows_esp_files() -> Vec<(String, String)> {
    [
        ("EFI/Microsoft/Boot/bootmgfw.efi", "MZ Windows Boot Manager"),
        ("EFI/Microsoft/Boot/BCD", "boot configuration"),
        ("EFI/Boot/bootx64.efi", "MZ Windows Boot Manager"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect()
}

/// The made-up stick's UUID (an ISO's is its build time).
pub const STICK_UUID: &str = "2026-11-26-10-00-00-00";

/// The time of the live system's package lists (the medium's build, as the stick's UUID says: 2026-11-26 10:00 UTC), and of
/// the made-up mirrors' lists (2026-12-01), which are newer.
pub fn medium_lists_time() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_795_687_200)
}
pub fn mirror_lists_time() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_083_200)
}

/// The made-up mirrors' package lists, which a `pacman -Sy` in the new system fetches.
pub const MIRROR_LISTS: [(&str, &str); 2] = [("core.db", "the mirror's core list"), ("extra.db", "the mirror's extra list")];

/// A file given this modification time.
pub fn set_time(path: &str, time: std::time::SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

/// The sync half of a `pacman -Sy` (or `-Syu`) in the new system (given its folder) against the made-up mirrors (fetch_lists).
/// The fake's `pacman -Sy` does this and works (a test without the network fails it with `fail`); a test whose `-Syu` fails
/// after it synced runs this `during` it.
pub fn sync_lists(target: &str) {
    fetch_lists(&format!("{target}/var/lib/pacman/sync"));
}

/// A `pacman -Sy` into the sync folder `sync` against the made-up mirrors: each of the mirrors' lists comes when the folder has
/// none or an older one (pacman asks for it with its file's time, If-Modified-Since), downloaded into a folder of its own and
/// renamed into place with the mirror's time, as pacman does. A list the mirror has no newer one of stays as it is ("is up to
/// date").
fn fetch_lists(sync: &str) {
    let download = format!("{sync}/download-made-up");
    std::fs::create_dir_all(&download).unwrap();
    for (name, text) in MIRROR_LISTS {
        let path = format!("{sync}/{name}");
        if std::fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|t| t >= mirror_lists_time()) {
            continue;
        }
        let part = format!("{download}/{name}");
        std::fs::write(&part, text).unwrap();
        set_time(&part, mirror_lists_time());
        std::fs::rename(&part, &path).unwrap();
    }
    std::fs::remove_dir(&download).unwrap();
}

/// A test's change to the new system, given its folder.
pub type Change = fn(&str);

/// What a followed program prints: its argv prefix, and each line with the milliseconds of silence before it.
pub type Printed = (Vec<String>, Vec<(u64, String)>);

/// The made-up computer.
pub struct Fake {
    pub calls: Vec<(Vec<String>, Option<String>)>,
    pub out: Vec<String>,
    /// when each line of `out` was said (the made-up clock)
    pub out_at: Vec<u64>,
    pub err: Vec<String>,
    pub euid: u32,
    pub accounts: Vec<String>,
    /// the disks something holds (an LVM or a RAID on them, say): no program gets them for itself
    pub held: Vec<String>,
    pub disks: Vec<Disk>,
    pub live: Option<(String, String)>,
    /// archiso copied the image into memory at boot: the stick (live) is unmounted, found only by its UUID
    pub in_ram: bool,
    /// the live system's pacman-init.service has finished (its keyring is whole)
    pub live_keyring: bool,
    pub fs: HashMap<String, String>,
    /// the types of partitions as lsblk says them, by path, where they are not the ones by `efi`
    pub types: HashMap<String, String>,
    /// the kernel's numbers of the disks (DISK-SEQ), by path, where they are not 1
    pub disk_seq: HashMap<String, i128>,
    /// the first sector a GPT table gives to partitions, by the disk's path, where it is not 2048
    pub first_lba: HashMap<String, i128>,
    pub installed: Vec<String>,
    pub groups: Vec<String>,
    /// The encrypted partitions with something on them, by device
    pub luks: std::collections::HashMap<String, Luks>,
    /// argv prefixes that fail (inside the new system: the program's own argv)
    pub fail: Vec<Vec<String>>,
    pub target: String,
    pub medium: Vec<(String, String)>,
    pub random_calls: usize,
    /// the call (counted from 0) that fails, whatever it is
    pub fail_at: Option<usize>,
    /// for each call, whether it failed
    pub failed: Vec<bool>,
    /// the program started beside the install, what it was told, and between them the steps and programs of the install
    pub beside: Arc<Mutex<Vec<String>>>,
    /// whether that program still runs, and what happens once the install has slept that long (milliseconds)
    pub beside_runs: Arc<AtomicBool>,
    pub after_sleep: Option<(u64, Then)>,
    /// the package mirrors, for --prefetch
    pub mirror: Mirror,
    /// the made-up clock (milliseconds): each program takes TICK, the copy COPY_MS
    pub clock: Arc<AtomicU64>,
    /// what `--updates` is told when it says this line, one after the other
    pub on_line: Vec<(String, std::sync::mpsc::Sender<News>, Vec<News>)>,
    /// told when the program says READY (a test's stand-in for the window, sending the rest of the plan)
    pub on_ready: Option<std::sync::mpsc::Sender<()>>,
    /// The same at the first line that begins so.
    pub on_said: Option<(String, std::sync::mpsc::Sender<()>)>,
    /// When this program runs, with or after the updates' own pacman, the window sends this line (the Install click then).
    pub clicks: Option<(String, std::os::unix::net::UnixStream, String)>,
    /// the window's end of standard input, closed when this program runs (a test's stand-in for the window closing then)
    pub hang_up: Option<(String, std::os::unix::net::UnixStream)>,
    /// with the hang-up, the window's end of standard output closes too (it was killed): from then on every line fails as a
    /// write to a closed pipe does (YGG-298)
    pub output_closes_with_hang_up: bool,
    pub output_closed: bool,
    /// what systemd-detect-virt --vm says ("none": not a virtual machine)
    pub virt: String,
    /// the groups of jobs run at the same time (System::together), as they were asked
    pub together: Vec<Vec<Vec<Vec<String>>>>,
    /// a look into the new system while a program runs in it: (program, path in the new system)
    pub watch: Vec<(String, String)>,
    /// a change to the new system while a program runs in it: (the program's argv prefix, the change)
    pub during: Vec<(Vec<String>, Change)>,
    /// grub-install leaves its file on the EFI partition (GRUB's own, or the fallback copy for --removable), as the real one does
    pub grub_files: bool,
    /// what was seen then: (program, the path's link target or text, None when it was not there)
    pub seen: Vec<(String, Option<String>)>,
    /// argv prefixes (inside the new system: the program's own argv) that print this on standard output and exit 0
    pub answers: Vec<(Vec<String>, String)>,
    /// argv prefixes (as `answers`) that print nothing and exit with this
    pub ends: Vec<(Vec<String>, i32)>,
    /// argv prefixes (as `answers`) that print this on standard output and on standard error, and exit 1
    pub fail_saying: Vec<(Vec<String>, &'static str, &'static str)>,
    /// what followed programs print (System::stream; inside the new system: the program's own argv); each then ends as `run`
    /// says. One not named here prints what `run` says, at once
    pub prints: Vec<Printed>,
    /// the partition nodes looked for, those that never appear, and how long the program slept (ms)
    pub polled: Vec<String>,
    pub missing_nodes: Vec<String>,
    pub slept_ms: u64,
    /// the locales the new system's image has built (`localedef --list-archive`)
    pub archive: Vec<String>,
    /// the program put itself at the lowest priority
    pub lowered: bool,
    /// how many programs had run when the program took a mount namespace of its own (YGG-468), and whether that fails
    pub own_mounts_at: Option<usize>,
    pub own_mounts_fail: bool,
    /// the OS's own hook after mkinitcpio's image: it makes the UKI (/boot/EFI/Linux/<this ID>-<preset>.efi) of a preset that
    /// names none (`hook_presets`)
    pub uki_hook: Option<String>,
    /// the firmware's boot entries (its NVRAM), as `efibootmgr` lists them: written by `efibootmgr -c` and by a grub-install
    /// that registers itself (neither --no-nvram nor --removable), as GRUB does
    pub nvram: Vec<String>,
    /// when READY was said: the calls made until then and the firmware's boot entries then
    pub at_ready: Option<(usize, Vec<String>)>,
}

/// systemd-boot's program in the new system, and what is in it: the words that every systemd-boot has.
pub const SYSTEMD_BOOT: &str = "usr/lib/systemd/boot/efi/systemd-bootx64.efi";
pub const SYSTEMD_BOOT_TEXT: &str = "MZ #### LoaderInfo: systemd-boot 262.3-1 ####\n";

/// What the made-up `sbctl sign` adds to a file it signs, then that signing's own mark (how many programs had run by then) and a
/// newline: sbctl writes the signing time into each signature, so two signings of the same file differ. Once: a signed file is
/// left as it is, as sbctl leaves it.
pub const SIGNATURE: &str = "signed by sbctl, mark ";

/// The certificate the made-up `sbctl create-keys` writes.
pub const CERTIFICATE: &str = "-----BEGIN CERTIFICATE-----\nbWFkZSB1cA==\n-----END CERTIFICATE-----\n";

/// Whether the made-up `sbctl sign` signed `text`: its last line is a signature.
pub fn is_signed(text: &str) -> bool {
    text.lines().last().is_some_and(|l| l.starts_with(SIGNATURE))
}

/// A partition's made-up PARTUUID (blkid -s PARTUUID).
pub fn partuuid_of(dev: &str) -> String {
    format!("PARTUUID-OF-{}", dev.replace('/', "_"))
}

/// How long each made-up program takes, and the copy.
pub const TICK: u64 = 10;
pub const COPY_MS: u64 = 15_000;

/// The package mirrors as --prefetch meets them (through `nice ... pacman ...`).
#[derive(Clone, Debug)]
pub struct Mirror {
    /// no network
    pub offline: bool,
    /// the medium's package lists name versions the mirrors no longer have (a download with them fails)
    pub medium_old: bool,
    /// fresh lists were fetched (pacman -Sy, into the private database: only where its lists are older than the mirrors')
    pub synced: bool,
    /// free bytes where the packages go
    pub avail: i128,
}

/// The medium's mkinitcpio.conf: its start-up images are built with systemd.
pub const MKINITCPIO_CONF: &str = "HOOKS=(base systemd autodetect modconf kms keyboard sd-vconsole block filesystems fsck)\n";

pub fn medium() -> Vec<(String, String)> {
    [
        ("etc/locale.gen", "#en_US.UTF-8 UTF-8\n#de_DE.UTF-8 UTF-8\n"),
        (
            "etc/default/grub",
            "GRUB_DEFAULT=saved\nGRUB_TIMEOUT=5\nGRUB_CMDLINE_LINUX_DEFAULT=\"loglevel=3 quiet\"\n#GRUB_ENABLE_CRYPTODISK=y\n",
        ),
        ("etc/mkinitcpio.conf", MKINITCPIO_CONF),
        ("etc/xdg/mimeapps.list", "[Default Applications]\ntext/html=vivaldi-stable.desktop\n"),
        ("boot/initramfs-linux.img", "image\n"),
        ("boot/vmlinuz-linux", "the kernel\n"),
        ("usr/lib/modules/6.99-1-example/pkgbase", "linux\n"),
        ("usr/lib/modules/6.99-1-example/vmlinuz", "the kernel\n"),
        ("boot/initramfs-linux-lts.img", "image\n"),
        ("etc/mkinitcpio.d/linux.preset", "PRESETS=('default')\n"),
        ("etc/mkinitcpio.d/linux-lts.preset", "PRESETS=('default')\n"),
        ("usr/lib/systemd/system/greetd.service", "[Unit]\n"),
        ("usr/share/systemd/kbd-model-map", "uk\tgb\tpc105\t-\tx\nde-latin1\tde\tpc105\t-\tx\n"),
        ("usr/local/bin/example-install-cleanup", "#!/bin/sh\n"),
        ("usr/local/bin/example-install-finish", "#!/bin/sh\n"),
        ("usr/share/applications/firefox.desktop", "[Desktop Entry]\n"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect()
}

fn out(code: i32, stdout: &str, stderr: &str) -> Output {
    Output { code, stdout: stdout.into(), stderr: stderr.into() }
}

/// bash run for real: the install's own scripts that read mkinitcpio's settings as mkinitcpio does (on the made-up files).
fn bash(args: &[&str]) -> Output {
    let r = std::process::Command::new("bash").args(args).output().unwrap();
    out(r.status.code().unwrap_or(-1), &String::from_utf8_lossy(&r.stdout), &String::from_utf8_lossy(&r.stderr))
}

impl Fake {
    pub fn new(target: &str) -> Fake {
        Fake {
            calls: vec![],
            out: vec![],
            out_at: vec![],
            err: vec![],
            euid: 0,
            accounts: ["root", "nobody", "taken"].iter().map(|s| s.to_string()).collect(),
            held: vec![],
            disks: vec![Disk::empty("/dev/vdz", 500 * GB), Disk::empty("/dev/sdy", 16 * GB)],
            live: Some(("/dev/sdy1".into(), "sdy".into())),
            in_ram: false,
            live_keyring: false,
            fs: HashMap::new(),
            types: HashMap::new(),
            disk_seq: HashMap::new(),
            first_lba: HashMap::new(),
            installed: ["vivaldi", "firefox"].iter().map(|s| s.to_string()).collect(),
            groups: ["users", "wheel", "audio"].iter().map(|s| s.to_string()).collect(),
            luks: Default::default(),
            fail: vec![],
            target: target.into(),
            medium: medium(),
            random_calls: 0,
            fail_at: None,
            failed: vec![],
            beside: Default::default(),
            beside_runs: Default::default(),
            after_sleep: None,
            mirror: Mirror { offline: false, medium_old: false, synced: false, avail: 8 * GB },
            clock: Arc::new(AtomicU64::new(1_000_000)),
            on_line: vec![],
            on_ready: None,
            on_said: None,
            clicks: None,
            hang_up: None,
            output_closes_with_hang_up: false,
            output_closed: false,
            virt: "none".into(),
            together: vec![],
            watch: vec![],
            during: vec![],
            seen: vec![],
            answers: vec![],
            ends: vec![],
            fail_saying: vec![],
            prints: vec![],
            grub_files: false,
            polled: vec![],
            missing_nodes: vec![],
            slept_ms: 0,
            archive: vec!["C.utf8".into(), "en_US.utf8".into()],
            lowered: false,
            own_mounts_at: None,
            own_mounts_fail: false,
            uki_hook: None,
            nvram: vec!["Boot0000* Windows Boot Manager\tHD(1,GPT,0000-made-up)/\\EFI\\Microsoft\\Boot\\bootmgfw.efi".into()],
            at_ready: None,
        }
    }

    /// A boot entry added as efibootmgr -c adds it (the next free number), its partition by number and PARTUUID.
    fn add_boot_entry(&mut self, disk: &str, part: &str, label: &str, file: &str) {
        let n = self.nvram.len();
        let partuuid = part.parse().map_or("?".into(), |n| partuuid_of(&part_name(disk, n)));
        self.nvram.push(format!("Boot{n:04X}* {label}\tHD({part},GPT,{partuuid})/{file}"));
    }

    /// An image whose start-up presets make UKIs where systemd-boot's menu finds them (/boot/EFI/Linux/<id>-<kernel>.efi, as
    /// an OS's clean-up writes them), their images in a folder of their own, and systemd-boot's program.
    pub fn uki_presets(&mut self, id: &str) {
        self.medium.retain(|(p, _)| !p.starts_with("etc/mkinitcpio.d/"));
        for kernel in ["linux", "linux-lts"] {
            self.medium.push((
                format!("etc/mkinitcpio.d/{kernel}.preset"),
                format!(
                    "ALL_kver=\"/boot/vmlinuz-{kernel}\"\nPRESETS=('default')\ndefault_image=\"/var/lib/{id}/boot/initramfs-{kernel}.img\"\ndefault_uki=\"/boot/EFI/Linux/{id}-{kernel}.efi\"\n"
                ),
            ));
        }
        self.medium.push((format!("var/lib/{id}/boot/initramfs-linux.img"), "an older image\n".into()));
        self.medium.push((SYSTEMD_BOOT.into(), SYSTEMD_BOOT_TEXT.into()));
    }

    /// The same with presets that name no UKI: the OS's own hook makes it from the start-up image (`uki_hook`), and the kernel's
    /// copy is on /, where the clean-up left the one of the package it had then.
    pub fn hook_presets(&mut self, id: &str) {
        self.uki_presets(id);
        self.uki_hook = Some(id.into());
        for (_, text) in self.medium.iter_mut().filter(|(p, _)| p.starts_with("etc/mkinitcpio.d/")) {
            *text = text.lines().filter(|l| !l.starts_with("default_uki=")).map(|l| format!("{l}\n")).collect();
            *text = text.replace("/boot/vmlinuz-", &format!("/var/lib/{id}/boot/vmlinuz-"));
        }
        self.medium.retain(|(p, _)| p != "boot/vmlinuz-linux");
        self.medium.push((format!("var/lib/{id}/boot/vmlinuz-linux"), "the old kernel\n".into()));
    }

    /// The `efibootmgr -c` calls (each adds a firmware boot entry).
    pub fn nvram_writes(&self) -> Vec<&(Vec<String>, Option<String>)> {
        self.program_calls("efibootmgr").into_iter().filter(|(a, _)| a.iter().any(|x| x == "-c")).collect()
    }

    /// pacman as --prefetch runs it (after `nice -n 19 ionice -c 3`): -Sp/-Sup list what would be downloaded (each target and
    /// a library it needs, an update too after -Sy), -Swdd "downloads" one into --cachedir.
    fn mirror_pacman(&mut self, a: &[String]) -> Output {
        let opt = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned().unwrap_or_default();
        let op = a.iter().find(|x| x.starts_with("-S")).cloned().unwrap_or_default();
        let names: Vec<String> = a.iter().skip_while(|x| !x.starts_with("%r/%n %s")).skip(1).cloned().collect();
        // --updates' own calls name the file too, and its database is the new system's once that one is whole
        let files = a.iter().any(|x| x.ends_with(" %f"));
        let new_system = std::fs::read_link(format!("{}/local", opt("--dbpath"))).is_ok_and(|l| l.starts_with(&self.target));
        match op.as_str() {
            "-Sp" | "-Sup" => {
                if op == "-Sup" && !self.mirror.synced {
                    return out(1, "", "error: no fresh lists\n");
                }
                let mut l: Vec<String> = names.iter().map(|n| format!("extra/{n} 30000000")).collect();
                l.push("core/libexample 2000000".into());
                if op == "-Sup" {
                    l.push("core/systemd-update 9000000".into());
                }
                if files {
                    l.push("core/example-keyring 5000000".into());
                    if !new_system {
                        l.push("core/other-driver 400000000".into());
                    }
                    for line in &mut l {
                        let name = line.split([' ', '/']).nth(1).unwrap().to_string();
                        line.push_str(&format!(" {name}-1-1-x86_64.pkg.tar.zst"));
                    }
                }
                out(0, &(l.join("\n") + "\n"), "")
            }
            "-Sy" => {
                if self.offline() {
                    return out(1, "", "error: failed to synchronize all databases\n");
                }
                // fresh lists only for a private database whose lists are older than the mirrors' (copies dated now would be
                // "up to date", and pacman's -Sy works all the same)
                let sync = format!("{}/sync", opt("--dbpath"));
                fetch_lists(&sync);
                self.mirror.synced = std::fs::read_to_string(format!("{sync}/core.db")).is_ok_and(|t| t == MIRROR_LISTS[0].1);
                out(0, "", "")
            }
            "-Swdd" => {
                if self.offline() || (self.mirror.medium_old && !self.mirror.synced) {
                    return out(1, "", "error: failed retrieving file (404)\n");
                }
                let dir = opt("--cachedir");
                std::fs::create_dir_all(&dir).unwrap();
                for name in a.iter().skip_while(|x| *x != "-Swdd").skip(1) {
                    let name = name.rsplit('/').next().unwrap();
                    std::fs::write(format!("{dir}/{name}-1-1-x86_64.pkg.tar.zst"), "package").unwrap();
                }
                out(0, "", "")
            }
            "-Suw" => out(0, "", ""),
            "" if a.contains(&"-Q".to_string()) => {
                self.inside(&["pacman".to_string()].into_iter().chain(a.iter().skip_while(|x| *x != "-Q").cloned()).collect::<Vec<_>>())
            }
            _ => out(1, "", "pacman: unexpected\n"),
        }
    }

    fn disk(&mut self, path: &str) -> Option<&mut Disk> {
        self.disks.iter_mut().find(|d| d.path == path)
    }

    fn lsblk(&mut self, a: &[String]) -> Output {
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["-J", "-b", "-d", "-o", _] => {
                let list = self
                    .disks
                    .iter()
                    .map(|d| {
                        dict(vec![
                            ("name", s(&d.path[5..])),
                            ("path", s(&d.path)),
                            ("size", int(d.size)),
                            ("model", s("TEST DISK 0001")),
                            ("tran", Py::None),
                            ("ro", Py::Bool(false)),
                            ("type", s("disk")),
                            ("rm", Py::Bool(false)),
                            ("log-sec", int(512)),
                            ("disk-seq", int(self.disk_seq.get(&d.path).copied().unwrap_or(1))),
                        ])
                    })
                    .collect();
                out(0, &dict(vec![("blockdevices", Py::List(list))]).dumps(), "")
            }
            ["-J", "-b", "-o", _, disk] => {
                let Some(d) = self.disks.iter().find(|d| d.path == *disk) else {
                    return out(32, "", "not a block device\n");
                };
                let children = d
                    .parts
                    .iter()
                    .map(|q| {
                        let path = part_name(&d.path, q.n);
                        let fstype = self.fs.get(&path).cloned().unwrap_or_else(|| q.fstype.clone());
                        dict(vec![
                            ("path", s(&path)),
                            ("start", int(q.start)),
                            ("size", int(if fstype == EXTENDED { 1024 } else { q.sectors * 512 })),
                            ("fstype", if fstype.is_empty() || fstype == EXTENDED { Py::None } else { s(&fstype) }),
                            ("label", Py::None),
                            ("partlabel", Py::None),
                            (
                                "parttype",
                                match self.types.get(&path) {
                                    Some(t) if t.is_empty() => Py::None,
                                    Some(t) => s(t),
                                    None if q.efi => s("c12a7328-f81f-11d2-ba4b-00a0c93ec93b"),
                                    None => s("0fc63daf-8483-4772-8e79-3d69d8477de4"),
                                },
                            ),
                            ("partn", int(q.n as i128)),
                            ("pttype", s(&d.table)),
                            ("mountpoints", Py::List(vec![if q.mounted { s("/x") } else { Py::None }])),
                            ("type", s("part")),
                        ])
                    })
                    .collect();
                let top = dict(vec![
                    ("path", s(&d.path)),
                    ("start", Py::None),
                    ("size", int(d.size)),
                    ("fstype", self.fs.get(&d.path).map_or(Py::None, |t| s(t))),
                    ("pttype", if d.table.is_empty() { Py::None } else { s(&d.table) }),
                    ("type", s("disk")),
                    ("children", Py::List(children)),
                ]);
                out(0, &dict(vec![("blockdevices", Py::List(vec![top]))]).dumps(), "")
            }
            ["-nr", "-o", "MOUNTPOINTS", disk] => {
                let Some(d) = self.disks.iter().find(|d| d.path == *disk) else {
                    return out(32, "", "not a block device\n");
                };
                out(0, &(String::from("\n") + &d.parts.iter().map(|q| if q.mounted { "/x\n" } else { "\n" }).collect::<String>()), "")
            }
            ["-no", "PKNAME", src] => out(0, &self.live.clone().filter(|(s, _)| s == src).map(|(_, p)| p + "\n").unwrap_or_default(), ""),
            _ => out(1, "", "lsblk: unexpected\n"),
        }
    }

    fn sfdisk(&mut self, a: &[String], stdin: Option<&str>) -> Output {
        let disk = a.iter().find(|x| x.starts_with("/dev/")).cloned().unwrap_or_default();
        let first_lba = self.first_lba.get(&disk).copied().unwrap_or(2048);
        let Some(d) = self.disk(&disk) else {
            return out(1, "", "no such disk\n");
        };
        // -N n: partition n changed in place (only its size: ", SECTORS"), its start and the rest kept
        if let Some(i) = a.iter().position(|x| x == "-N") {
            let n: u32 = a.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(0);
            let sectors = stdin.unwrap_or("").trim().strip_prefix(',').and_then(|x| x.trim().parse::<i128>().ok());
            return match (d.parts.iter_mut().find(|q| q.n == n), sectors) {
                (Some(q), Some(sectors)) => {
                    q.sectors = sectors;
                    out(0, "", "")
                }
                _ => out(1, "", "sfdisk: unexpected -N\n"),
            };
        }
        let first = a.first().map(String::as_str);
        match first {
            Some("-J") => {
                let parts = d
                    .parts
                    .iter()
                    .map(|q| dict(vec![("node", s(&part_name(&d.path, q.n))), ("start", int(q.start)), ("size", int(q.sectors))]))
                    .collect();
                out(
                    0,
                    &dict(vec![(
                        "partitiontable",
                        dict(vec![
                            ("label", s("gpt")),
                            ("sectorsize", int(512)),
                            ("firstlba", int(first_lba)),
                            ("partitions", Py::List(parts)),
                        ]),
                    )])
                    .dumps(),
                    "",
                )
            }
            Some("--delete") => {
                let n: u32 = a[2].parse().unwrap_or(0);
                if !d.parts.iter().any(|q| q.n == n) {
                    return out(1, "", "no such partition\n");
                }
                d.parts.retain(|q| q.n != n);
                out(0, "", "")
            }
            Some("--part-type") => out(0, "", ""),
            Some("--append") => {
                let spec: HashMap<String, String> = stdin
                    .unwrap_or("")
                    .trim()
                    .split(',')
                    .filter_map(|kv| kv.trim().split_once('='))
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                // (a logical partition of an MBR table, in its extended one)
                let start: i128 = spec["start"].parse().unwrap();
                let inside = |q: &Partition| q.fstype == EXTENDED && (q.start..q.start + q.sectors).contains(&start);
                let mut n = if d.parts.iter().any(inside) { 5 } else { 1 };
                while d.parts.iter().any(|q| q.n == n) {
                    n += 1;
                }
                d.parts.push(Partition {
                    n,
                    start,
                    sectors: spec["size"].parse().unwrap(),
                    fstype: String::new(),
                    efi: spec["type"] == "uefi",
                    mounted: false,
                    fat_free: None,
                    files: vec![],
                    ntfs: None,
                });
                out(0, "", "")
            }
            Some("--wipe") => {
                d.table = "gpt".into();
                d.parts.clear();
                if a.iter().any(|x| x == "--wipe-partitions") {
                    // the EFI partition's size as the layout gives it (size=NGiB)
                    let gib = stdin.unwrap_or("").split(['=', ',', '\n']).skip_while(|w| *w != "size").nth(1);
                    let esp = gib.and_then(|g| g.strip_suffix("GiB")?.parse::<i128>().ok()).expect("the EFI partition's size") * GB / 512;
                    d.parts.push(Partition {
                        n: 1,
                        start: 2048,
                        sectors: esp,
                        fstype: String::new(),
                        efi: true,
                        mounted: false,
                        fat_free: None,
                        files: vec![],
                        ntfs: None,
                    });
                    d.parts.push(Partition {
                        n: 2,
                        start: 2048 + esp,
                        sectors: d.size / 512 - 2048 - esp - 34,
                        fstype: String::new(),
                        efi: false,
                        mounted: false,
                        fat_free: None,
                        files: vec![],
                        ntfs: None,
                    });
                }
                out(0, "", "")
            }
            _ => out(1, "", "sfdisk: unexpected\n"),
        }
    }

    /// The made-up NTFS on a partition device.
    fn ntfs_of(&mut self, dev: &str) -> Option<&mut Ntfs> {
        self.disks
            .iter_mut()
            .flat_map(|d| {
                let path = d.path.clone();
                d.parts.iter_mut().map(move |q| (part_name(&path, q.n), q))
            })
            .find(|(p, _)| p == dev)
            .and_then(|(_, q)| q.ntfs.as_mut())
    }

    /// ntfsresize as ntfs-3g 2026.11.30's says it (its words captured from runs on image files; its errors on standard output).
    fn ntfsresize(&mut self, a: &[String], stdin: Option<&str>) -> Output {
        const HEAD: &str = "ntfsresize v2026.11.30 (libntfs-3g)\n";
        const DIRTY: &str = "ERROR: Volume is scheduled for check.\nRun chkdsk /f and please try again, or see option -f.\n";
        let dev = a.last().cloned().unwrap_or_default();
        let opts: Vec<&str> = a[..a.len().saturating_sub(1)].iter().map(String::as_str).collect();
        let Some(n) = self.ntfs_of(&dev) else {
            return out(1, &format!("{HEAD}The device '{dev}' doesn't have a valid NTFS.\n"), "");
        };
        if n.dirty && !opts.contains(&"--force") {
            return out(1, &format!("{HEAD}{DIRTY}"), "");
        }
        let in_use = format!("Space in use       : {} MB (50.0%)\n", (n.used + 999_999) / 1_000_000);
        let size = opts.iter().position(|o| *o == "--size").and_then(|i| opts.get(i + 1)).and_then(|x| x.parse::<i128>().ok());
        match (opts.as_slice(), size) {
            (["--info", "--no-progress-bar"], _) => out(
                0,
                &format!("{HEAD}Device name        : {dev}\n{in_use}You might resize at {} bytes or {} MB (freeing 1 MB).\n", n.min, n.min / 1_000_000),
                "",
            ),
            (_, Some(new)) if new < n.min => out(
                1,
                &format!("{HEAD}{in_use}ERROR: New size can't be less than the space already occupied by data.\nYou either need to delete unused files or see the -i option.\n"),
                "",
            ),
            (["--no-action", "--no-progress-bar", "--size", _], Some(_)) => {
                out(0, &format!("{HEAD}{in_use}The read-only test run ended successfully.\n"), "")
            }
            (["--no-progress-bar", "--size", _], Some(new)) => {
                if stdin != Some("y\n") {
                    return out(1, &format!("{HEAD}Are you sure you want to proceed (y/[n])? OK quitting. NO CHANGES have been made to your NTFS volume.\n"), "");
                }
                n.size = new;
                n.dirty = true;
                n.journal = vec![0xFF; 140_000];
                out(0, &format!("{HEAD}{in_use}Schedule chkdsk for NTFS consistency check at Windows boot time ...\nSuccessfully resized NTFS on device '{dev}'.\n"), "")
            }
            _ => out(1, &format!("{HEAD}ntfsresize: unexpected\n"), ""),
        }
    }

    fn make_medium(&self) {
        for (path, text) in &self.medium {
            let p = format!("{}/{path}", self.target);
            std::fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let _ = std::os::unix::fs::symlink("../run/systemd/resolve/stub-resolv.conf", format!("{}/etc/resolv.conf", self.target));
    }

    fn inside(&mut self, a: &[String]) -> Output {
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        if let (true, ["grub-install", rest @ ..]) = (self.grub_files, a.as_slice()) {
            let file = if rest.contains(&"--removable") {
                "boot/efi/EFI/BOOT/BOOTX64.EFI".to_string()
            } else {
                let id = rest.iter().find_map(|x| x.strip_prefix("--bootloader-id=")).unwrap_or("grub");
                format!("boot/efi/EFI/{id}/grubx64.efi")
            };
            let path = format!("{}/{file}", self.target);
            std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(path, "MZ GRUB\n").unwrap();
        }
        match a.as_slice() {
            ["pacman", "-Q", names @ ..] if !names.is_empty() => {
                let (mut found, mut missing) = (String::new(), String::new());
                for x in names {
                    if self.installed.iter().any(|i| i == x) {
                        found.push_str(&format!("{x} 1.0-1\n"));
                    } else {
                        missing.push_str(&format!("error: package '{x}' was not found\n"));
                    }
                }
                out(if missing.is_empty() { 0 } else { 1 }, &found, &missing)
            }
            // the updates' own pacman: what it names is installed
            ["unshare", rest @ ..] if rest.contains(&"-Su") => {
                self.installed.extend(rest.iter().skip_while(|x| **x != "--cachedir").skip(2).map(|x| x.to_string()));
                out(0, "", "")
            }
            ["pacman", "-Rns", "--noconfirm", rest @ ..] => {
                self.installed.retain(|i| !rest.contains(&i.as_str()));
                out(0, "", "")
            }
            ["pacman", op, ..] if op.starts_with("-S") && op.contains('y') => {
                sync_lists(&self.target);
                out(0, "", "")
            }
            // a script that reads the new system's files under the root it is given (empty inside it): here, the target
            ["bash", "-c", script, name, root] => bash(&["-c", script, name, &format!("{}{root}", self.target)]),
            ["localedef", "--list-archive"] => out(0, &self.archive.iter().map(|l| format!("{l}\n")).collect::<String>(), ""),
            ["efibootmgr"] => {
                let order: Vec<&str> = self.nvram.iter().map(|e| &e[4..8]).collect();
                let list: String = self.nvram.iter().map(|e| format!("{e}\n")).collect();
                out(0, &format!("BootCurrent: 0000\nTimeout: 1 seconds\nBootOrder: {}\n{list}", order.join(",")), "")
            }
            ["efibootmgr", "-q", "-c", "-d", disk, "-p", part, "-w", "-L", label, "-l", file] => {
                self.add_boot_entry(disk, part, label, file);
                out(0, "", "")
            }
            // mkinitcpio -p builds what the preset's PRESETS name: for `default`, its UKI where default_uki says, or the OS's own
            // hook makes it (`uki_hook`)
            ["mkinitcpio", "-p", preset] => {
                let text = std::fs::read_to_string(format!("{}/etc/mkinitcpio.d/{preset}.preset", self.target)).unwrap_or_default();
                let value = |key: &str| {
                    text.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('=')).next_back().map(|v| v.trim_matches('"'))
                };
                let hooks = self.uki_hook.as_ref().map(|id| format!("/boot/EFI/Linux/{id}-{preset}.efi"));
                let uki = value("default_uki").map(str::to_string).or(hooks);
                if let (true, Some(uki)) = (value("PRESETS").is_some_and(|p| p.contains("'default'")), uki) {
                    let p = format!("{}{uki}", self.target);
                    std::fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
                    std::fs::write(p, format!("MZ {preset}'s unified kernel image\n")).unwrap();
                }
                out(0, "", "")
            }
            // bootctl install puts the new system's systemd-boot on the EFI partition, its fallback copy too, and its marker and
            // settings (in a chroot it says nothing when it cannot: --graceful); the program's signed copy when there is one
            ["bootctl", "install", esp, ..] => {
                let esp = format!("{}{}", self.target, esp.strip_prefix("--esp-path=").unwrap_or(""));
                let program = format!("{}/{SYSTEMD_BOOT}", self.target);
                if let Ok(program) = std::fs::read(format!("{program}.signed")).or_else(|_| std::fs::read(&program)) {
                    for (path, data) in [
                        ("EFI/systemd/systemd-bootx64.efi", program.clone()),
                        ("EFI/BOOT/BOOTX64.EFI", program),
                        ("loader/entries.srel", b"type1\n".to_vec()),
                        ("loader/loader.conf", b"#timeout 3\n#console-mode keep\n".to_vec()),
                    ] {
                        let p = format!("{esp}/{path}");
                        std::fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
                        std::fs::write(p, data).unwrap();
                    }
                }
                out(0, "", "")
            }
            // the keys and their certificates, for root only
            ["sbctl", "create-keys"] => {
                let certificate = format!("{}/var/lib/sbctl/keys/db/db.pem", self.target);
                std::fs::create_dir_all(Path::new(&certificate).parent().unwrap()).unwrap();
                std::fs::write(&certificate, CERTIFICATE).unwrap();
                std::fs::set_permissions(&certificate, std::os::unix::fs::PermissionsExt::from_mode(0o400)).unwrap();
                out(0, "", "")
            }
            // sbctl sign [-s] [-o OUTPUT] FILE: the file signed, to OUTPUT or where it is; one that is not there fails
            ["sbctl", "sign", .., file] => {
                let output = a.iter().position(|x| *x == "-o").and_then(|i| a.get(i + 1)).unwrap_or(file);
                match std::fs::read_to_string(format!("{}{file}", self.target)) {
                    Ok(mut text) => {
                        if !is_signed(&text) {
                            text.push_str(&format!("{SIGNATURE}{}\n", self.calls.len()));
                        }
                        std::fs::write(format!("{}{output}", self.target), text).unwrap();
                        out(0, &format!("✓ Signed {output}\n"), "")
                    }
                    Err(_) => out(1, "", &format!("failed to read {file}\n")),
                }
            }
            // sbctl verify --json of the files named: whether each is signed, -1 for one that is not there; one that is no program
            // ends it with nothing printed. With its sandbox on
            // (no --disable-landlock) sbctl 0.18 leaves out what is on neither the EFI partition nor its list (YGG-483), here
            // everything outside the EFI partition
            [esp, "sbctl", rest @ ..] if esp.starts_with("ESP_PATH=") && rest.contains(&"verify") => {
                let esp = format!("{}/", &esp["ESP_PATH=".len()..]);
                let all = rest.contains(&"--disable-landlock");
                let rows: Option<Vec<String>> = rest
                    .iter()
                    .filter(|file| file.starts_with('/') && (all || file.starts_with(&esp)))
                    .map(|file| {
                        let signed = match std::fs::read(format!("{}{file}", self.target)) {
                            Err(_) => -1,
                            Ok(text) if !text.starts_with(b"MZ") => return None,
                            Ok(text) => is_signed(&String::from_utf8_lossy(&text)) as i8,
                        };
                        Some(format!(r#"{{"file_name": "{file}", "is_signed": {signed}}}"#))
                    })
                    .collect();
                out(0, &rows.map_or(String::new(), |rows| format!("[{}]\n", rows.join(", "))), "")
            }
            // GRUB registers itself unless told not to (--no-nvram) or installing the fallback copy (--removable)
            ["grub-install", rest @ ..] if !rest.iter().any(|x| *x == "--no-nvram" || *x == "--removable") => {
                let label = rest.iter().find_map(|x| x.strip_prefix("--bootloader-id=")).unwrap_or("grub");
                let file = format!("\\EFI\\{label}\\grubx64.efi");
                if !self.nvram.iter().any(|e| e.to_lowercase().contains(&file.to_lowercase())) {
                    self.add_boot_entry("(grub-install's)", "?", label, &file);
                }
                out(0, "", "")
            }
            // useradd: the account's line in the new system's /etc/passwd and, with -m, its home, where that system's
            // /etc/default/useradd puts homes (HOME=; /home when it says nothing). It makes none where a link leads to nothing
            ["useradd", .., login] => {
                let base = std::fs::read_to_string(format!("{}/etc/default/useradd", self.target))
                    .ok()
                    .and_then(|t| t.lines().find_map(|l| l.strip_prefix("HOME=").map(str::to_string)))
                    .unwrap_or_else(|| "/home".into());
                let passwd = format!("{}/etc/passwd", self.target);
                let mut text = std::fs::read_to_string(&passwd).unwrap_or_default();
                let number = a.iter().position(|x| *x == "-u").map_or("1000", |i| a[i + 1]);
                text.push_str(&format!("{login}:x:{number}:{number}::{base}/{login}:/bin/bash\n"));
                std::fs::write(&passwd, text).unwrap();
                let home = format!("{}{base}/{login}", self.target);
                if a.contains(&"-m") && std::fs::create_dir_all(&home).is_err() {
                    return out(12, "", &format!("useradd: cannot create directory {base}/{login}"));
                }
                out(0, "", "")
            }
            ["getent", "passwd", number] => {
                let passwd = std::fs::read_to_string(format!("{}/etc/passwd", self.target)).unwrap_or_default();
                out(if passwd.lines().any(|l| l.split(':').nth(2) == Some(number)) { 0 } else { 2 }, "", "")
            }
            ["getent", "group", g] => {
                if self.groups.iter().any(|x| x == g) {
                    out(0, "", "")
                } else {
                    out(2, "", "")
                }
            }
            _ => out(0, "", ""),
        }
    }

    /// No network, from the start or since a test wrote this file.
    fn offline(&self) -> bool {
        self.mirror.offline || std::path::Path::new(&self.target).join("mirrors-gone").exists()
    }

    /// The calls of one program (by name, or the program run inside the new system).
    pub fn program_calls(&self, name: &str) -> Vec<&(Vec<String>, Option<String>)> {
        self.calls.iter().filter(|(a, _)| a[0] == name || (a[0] == "chroot" && a.get(4).map(String::as_str) == Some(name))).collect()
    }
}

/// What happens to a program beside the install after a while: it is given whether that one runs.
pub type Then = Box<dyn FnOnce(&Arc<AtomicBool>)>;

/// The stand-in for a program beside the install: what it was told, in the order of the install's own programs.
/// Told to hold still it does, and says so with its file in the new system.
struct Told(Arc<Mutex<Vec<String>>>, Arc<AtomicBool>, String);

impl install_system::sys::Beside for Told {
    fn tell(&mut self, line: &str) {
        self.0.lock().unwrap().push(format!("told {line}"));
        if line == "hold" {
            // once the batch it is loading is in
            let held = format!("{}/var/cache/yggdrasil-install-updates/held", self.2);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(600));
                let _ = std::fs::write(held, "");
            });
        }
    }

    fn runs(&mut self) -> bool {
        self.1.load(Ordering::SeqCst)
    }

    fn end(&mut self) {
        self.0.lock().unwrap().push("ended".into());
    }
}

impl System for Fake {
    fn beside(&mut self, argv: &[String]) -> R<Box<dyn install_system::sys::Beside>> {
        let argv: Vec<&str> = argv.iter().map(|a| a.rsplit('/').next().unwrap()).collect();
        self.beside.lock().unwrap().push(argv.join(" "));
        Ok(Box::new(Told(self.beside.clone(), self.beside_runs.clone(), self.target.clone())))
    }

    fn run(&mut self, argv: &[String], stdin: Option<&str>) -> R<Output> {
        self.clock.fetch_add(TICK, Ordering::SeqCst);
        self.calls.push((argv.to_vec(), stdin.map(str::to_string)));
        self.beside.lock().unwrap().push(argv[0].clone());
        let failing = self.fail_at == Some(self.calls.len() - 1);
        self.failed.push(failing);
        let own = if argv[0] == "chroot" { &argv[4..] } else { argv };
        if self.hang_up.as_ref().is_some_and(|(prog, _)| own.first() == Some(prog)) {
            self.hang_up = None;
            self.output_closed = self.output_closes_with_hang_up;
            // the program's own reader of standard input sees the end at once (a socket closed by its other end); a moment
            // for it to say so, as the program goes on meanwhile
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let updating = self.calls.iter().any(|(a, _)| a.get(4).is_some_and(|x| x == "unshare"));
        if updating && self.clicks.as_ref().is_some_and(|(prog, ..)| own.first() == Some(prog)) {
            use std::io::Write;
            let (_, mut window, line) = self.clicks.take().unwrap();
            window.write_all(format!("{line}\n").as_bytes()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300)); // (as above)
        }
        for (prog, path) in &self.watch {
            if argv[0] == "chroot" && own.first() == Some(prog) {
                let p = format!("{}/{path}", self.target);
                let seen = std::fs::read_link(&p).map(|l| l.to_string_lossy().into_owned()).or_else(|_| std::fs::read_to_string(&p)).ok();
                self.seen.push((prog.clone(), seen));
            }
        }
        for (prefix, change) in &self.during {
            if argv[0] == "chroot" && own.starts_with(prefix) {
                change(&self.target);
            }
        }
        if failing || self.fail.iter().any(|f| own.starts_with(f)) {
            *self.failed.last_mut().unwrap() = true;
            return Ok(out(1, "", "failed (made up)\n"));
        }
        if let Some((_, stdout, stderr)) = self.fail_saying.iter().find(|(prefix, _, _)| own.starts_with(prefix)) {
            *self.failed.last_mut().unwrap() = true;
            return Ok(out(1, stdout, stderr));
        }
        if let Some((_, said)) = self.answers.iter().find(|(prefix, _)| own.starts_with(prefix)) {
            return Ok(out(0, said, ""));
        }
        if let Some((_, code)) = self.ends.iter().find(|(prefix, _)| own.starts_with(prefix)) {
            return Ok(out(*code, "", ""));
        }
        let rest = &argv[1..];
        Ok(match argv[0].as_str() {
            "cryptsetup" if argv.iter().any(|a| self.luks.contains_key(a)) => {
                let dev = argv.iter().find(|a| self.luks.contains_key(*a)).unwrap();
                let luks = self.luks.get_mut(dev).unwrap();
                let r = luks.cryptsetup(argv, stdin, dev);
                if r.code == 0 && argv[1] == "open" && argv.last() != Some(dev) {
                    self.fs.insert(format!("/dev/mapper/{}", argv.last().unwrap()), luks.inside.clone());
                }
                r
            }
            // one that was made right before: the key file's slot
            "cryptsetup" if argv[1] == "luksDump" => out(
                0,
                &format!(r#"{{"keyslots":{{"0":{{"kdf":{{"salt":"{}"}}}}}},"tokens":{{}}}}"#, salt_of(argv.last().unwrap().as_bytes())),
                "",
            ),
            "lsblk" => self.lsblk(rest),
            "findmnt" => match &self.live {
                Some((src, _)) if !self.in_ram => out(0, &format!("{src}\n"), ""),
                _ => out(1, "", ""),
            },
            "systemctl" if rest == ["is-active", "pacman-init.service"] => {
                if self.live_keyring {
                    out(0, "active\n", "")
                } else {
                    out(3, "inactive\n", "")
                }
            }
            "sfdisk" => self.sfdisk(rest, stdin),
            "ntfsresize" => self.ntfsresize(rest, stdin),
            "ntfsls" => match self.ntfs_of(argv.last().unwrap()) {
                Some(n) if n.dirty => out(2, "Volume is scheduled for check.\n", ""),
                Some(n) => out(0, if n.windows { "$Recycle.Bin/\nProgram Files/\nWindows/\npagefile.sys\n" } else { "data.bin\n" }, ""),
                None => out(1, "", "Failed to mount\n"),
            },
            "systemd-detect-virt" => {
                if self.virt == "none" {
                    out(1, "none\n", "")
                } else {
                    out(0, &format!("{}\n", self.virt), "")
                }
            }
            "wipefs" => {
                if let Some(d) = self.disk(&argv[2]) {
                    d.table.clear();
                    d.parts.clear();
                }
                out(0, "", "")
            }
            "blkid" if argv[1..3] == ["-o", "device"] => match &self.live {
                Some((src, _)) if self.in_ram && argv[4] == format!("UUID={STICK_UUID}") => out(0, &format!("{src}\n"), ""),
                _ => out(2, "", ""),
            },
            "blkid" => {
                let dev = argv.last().unwrap().clone();
                if argv[2] == "TYPE" {
                    let mut kept = self.disks.iter().flat_map(|d| d.parts.iter().map(move |q| (part_name(&d.path, q.n), &q.fstype)));
                    let kept = kept.find(|(p, fs)| *p == dev && !fs.is_empty()).map(|(_, fs)| fs.clone());
                    out(0, &format!("{}\n", self.fs.get(&dev).cloned().or(kept).unwrap_or_else(|| "ext4".into())), "")
                } else if argv[2] == "LABEL" {
                    match self.luks.get(&dev).map(|l| l.label.as_str()) {
                        None | Some("") => out(2, "", ""),
                        Some(label) => out(0, &format!("{label}\n"), ""),
                    }
                } else if argv[2] == "PARTUUID" {
                    out(0, &format!("{}\n", partuuid_of(&dev)), "")
                } else {
                    out(0, &format!("UUID-OF-{}\n", dev.replace('/', "_")), "")
                }
            }
            p if p.starts_with("mkfs.") || p == "mkswap" => {
                let kind = if p == "mkswap" { "swap" } else { &p[5..] };
                self.fs.insert(argv.last().unwrap().clone(), kind.to_string());
                out(0, "", "")
            }
            // a partition's files appear where it is mounted (one formatted here has none left)
            "mount" => {
                if let [.., dev, dst] = argv {
                    let files =
                        self.disks.iter().flat_map(|d| d.parts.iter().map(move |q| (part_name(&d.path, q.n), q))).find(|(p, _)| p == dev);
                    let formatted = self.fs.contains_key(dev.as_str());
                    for (path, text) in files.map(|(_, q)| q.files.clone()).unwrap_or_default().into_iter().filter(|_| !formatted) {
                        let p = format!("{dst}/{path}");
                        std::fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
                        std::fs::write(p, text).unwrap();
                    }
                }
                out(0, "", "")
            }
            "chroot" => self.inside(&argv[4..]),
            "bash" => bash(&rest.iter().map(String::as_str).collect::<Vec<_>>()),
            // --prefetch: pacman -Q on the live system itself, its pacman (low priority), and the room left
            "pacman" => self.inside(argv),
            "nice" => self.mirror_pacman(argv),
            "df" if rest[0] == "--output=avail,used" => out(0, &format!("Avail Used\n{} 0\n", self.mirror.avail), ""),
            // the keyring package has keys in it
            "bsdtar" if argv[2].contains("example-keyring") => {
                let keys = format!("{}/{}", argv[4], argv[5]);
                std::fs::create_dir_all(&keys).unwrap();
                std::fs::write(format!("{keys}/example.gpg"), "keys").unwrap();
                out(0, "", "")
            }
            "df" => out(0, &format!("Avail\n{}\n", self.mirror.avail), ""),
            _ => out(0, "", ""),
        })
    }

    /// The jobs one after the other (each program written down as `run` does), each stopping at its first failure.
    fn together(&mut self, jobs: &[Vec<Vec<String>>]) -> R<Vec<Job>> {
        self.together.push(jobs.to_vec());
        let mut done = vec![];
        for job in jobs {
            let mut outputs = vec![];
            for argv in job {
                let r = self.run(argv, None)?;
                let failed = r.code != 0;
                outputs.push(r);
                if failed {
                    break;
                }
            }
            done.push(Job { ms: TICK * outputs.len() as u64, outputs });
        }
        Ok(done)
    }

    fn stream(
        &mut self,
        argv: &[String],
        quiet_ms: Option<u64>,
        line: &mut dyn FnMut(Option<&str>) -> R<Option<String>>,
    ) -> R<(i32, String)> {
        if argv[0] != "unsquashfs" {
            let own = if argv[0] == "chroot" { &argv[4..] } else { argv };
            let prints = self.prints.iter().find(|(prefix, _)| own.starts_with(prefix)).map(|(_, lines)| lines.clone());
            let r = self.run(argv, None)?;
            let lines = prints.unwrap_or_else(|| r.stdout.split_inclusive('\n').map(|l| (0, l.to_string())).collect());
            for (mut silence, text) in lines {
                while let Some(ms) = quiet_ms.filter(|ms| silence >= *ms) {
                    self.clock.fetch_add(ms, Ordering::SeqCst);
                    silence -= ms;
                    if let Some(said) = line(None)? {
                        self.out(&said)?;
                    }
                }
                self.clock.fetch_add(silence, Ordering::SeqCst);
                if let Some(said) = line(Some(&text))? {
                    self.out(&said)?;
                }
            }
            return Ok((r.code, r.stderr));
        }
        self.clock.fetch_add(COPY_MS, Ordering::SeqCst);
        self.calls.push((argv.to_vec(), None));
        let failing = self.fail_at == Some(self.calls.len() - 1);
        self.failed.push(failing);
        if failing || self.fail.iter().any(|f| argv.starts_with(f)) {
            *self.failed.last_mut().unwrap() = true;
            return Ok((1, "unsquashfs: failed (made up)\n".into()));
        }
        if let Some((_, _, stderr)) = self.fail_saying.iter().find(|(prefix, _, _)| argv.starts_with(prefix)) {
            *self.failed.last_mut().unwrap() = true;
            return Ok((1, stderr.to_string()));
        }
        self.make_medium();
        for p in ["0", "10", "55", "100"] {
            if p == "55" && self.hang_up.as_ref().is_some_and(|(prog, _)| prog == "unsquashfs") {
                self.hang_up = None;
                std::thread::sleep(std::time::Duration::from_millis(300)); // (as in `run`)
                assert!(quiet_ms.is_some_and(|ms| ms <= 1000), "it looks also while the copy prints nothing");
                line(None)?;
            }
            if let Some(said) = line(Some(&format!("{p}\n")))? {
                self.out(&said)?;
            }
        }
        Ok((0, String::new()))
    }

    fn sleep_ms(&mut self, ms: u64) {
        self.slept_ms += ms;
        self.clock.fetch_add(ms, Ordering::SeqCst);
        if let Some((_, then)) = self.after_sleep.take_if(|(at, _)| self.slept_ms >= *at) {
            then(&self.beside_runs);
        }
    }

    fn lower_priority(&mut self) {
        self.lowered = true;
    }

    fn own_mounts(&mut self) -> std::io::Result<()> {
        if self.own_mounts_fail {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        self.own_mounts_at = Some(self.calls.len());
        Ok(())
    }

    fn node_ready(&mut self, node: &str) -> bool {
        self.polled.push(node.to_string());
        !self.missing_nodes.iter().any(|n| n == node)
    }

    fn clock(&mut self) -> Clock {
        let c = self.clock.clone();
        Arc::new(move || c.load(Ordering::SeqCst))
    }

    fn random(&mut self, n: usize) -> Vec<u8> {
        self.random_calls += 1;
        vec![0x5a; n]
    }

    fn account_exists(&mut self, login: &str) -> bool {
        self.accounts.iter().any(|a| a == login)
    }

    fn fat_free(&mut self, dev: &str) -> Option<i128> {
        self.disks.iter().flat_map(|d| d.parts.iter().map(move |q| (part_name(&d.path, q.n), q))).find(|(p, _)| p == dev)?.1.fat_free
    }

    fn held(&mut self, disk: &str) -> bool {
        self.held.iter().any(|d| d == disk)
    }

    fn fat_holds(&mut self, dev: &str, path: &str) -> Option<bool> {
        let q = self.disks.iter().flat_map(|d| d.parts.iter().map(move |q| (part_name(&d.path, q.n), q))).find(|(p, _)| p == dev)?.1;
        q.fat_free.map(|_| q.files.iter().any(|(at, _)| format!("/{at}").eq_ignore_ascii_case(path)))
    }

    /// ntfscat of hiberfil.sys or of the journal (inode 2) on the made-up NTFS, as its first bytes.
    fn first_bytes(&mut self, argv: &[String], n: usize) -> R<install_system::sys::Head> {
        use install_system::sys::Head;
        self.clock.fetch_add(TICK, Ordering::SeqCst);
        self.calls.push((argv.to_vec(), None));
        self.failed.push(false);
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        let (dev, what) = match a.as_slice() {
            ["ntfscat", "-i", "2", dev] => (dev.to_string(), "journal"),
            ["ntfscat", dev, "hiberfil.sys"] => (dev.to_string(), "hiberfil"),
            _ => return Ok(Head { bytes: vec![], code: Some(1), stderr: "unexpected\n".into() }),
        };
        let Some(ntfs) = self.ntfs_of(&dev).cloned() else {
            return Ok(Head { bytes: vec![], code: Some(1), stderr: "Failed to mount\n".into() });
        };
        let file = if what == "journal" { Some(ntfs.journal) } else { ntfs.hiberfil };
        Ok(match file {
            None => Head { bytes: vec![], code: Some(1), stderr: "ERROR: Couldn't open inode: No such file or directory\n".into() },
            Some(b) if b.len() >= n => Head { bytes: b[..n].to_vec(), code: None, stderr: String::new() },
            Some(b) => Head { bytes: b, code: Some(0), stderr: String::new() },
        })
    }

    fn euid(&mut self) -> u32 {
        self.euid
    }

    fn out(&mut self, line: &str) -> R<()> {
        if self.output_closed {
            return Err(install_system::py::Fail::Crash("[Errno 32] Broken pipe".into()));
        }
        if let Some((first, rest)) = line.split_once('\n') {
            return self.out(first).and_then(|()| self.out(rest));
        }
        self.out.push(line.to_string());
        if line.starts_with("STEP ") {
            self.beside.lock().unwrap().push(line.split(' ').take(2).collect::<Vec<_>>().join(" "));
        }
        self.out_at.push(self.clock.load(Ordering::SeqCst));
        if self.on_line.first().is_some_and(|(l, ..)| l == line) {
            let (_, tx, news) = self.on_line.remove(0);
            news.into_iter().for_each(|n| tx.send(n).unwrap());
        }
        if self.on_said.as_ref().is_some_and(|(start, _)| line.starts_with(start)) {
            let _ = self.on_said.take().unwrap().1.send(());
        }
        if line == "READY" {
            self.at_ready = Some((self.calls.len(), self.nvram.clone()));
            if let Some(tx) = &self.on_ready {
                let _ = tx.send(());
            }
        }
        Ok(())
    }

    fn err(&mut self, line: &str) {
        self.err.push(line.to_string());
    }
}

/// The live system's places, in a scratch folder: an integration file naming the OS "Example", a zoneinfo with UTC and
/// Europe/Lisbon, UEFI with efivars, and the system to copy.
pub struct Live {
    pub dir: Dir,
    pub host: Host,
    pub env: Env,
}

impl Live {
    pub fn new() -> Live {
        let dir = Dir::new();
        dir.write(
            "share/integrations/example-installer.conf",
            "kind = installer\nname = Example\ncleanup = /usr/local/bin/example-install-cleanup\nfinish = /usr/local/bin/example-install-finish\nbrowsers = BROWSERS\nextras = EXTRAS\ncomponents = COMPONENTS\n",
        );
        let conf = std::fs::read_to_string(dir.path("share/integrations/example-installer.conf")).unwrap();
        let conf = conf
            .replace("BROWSERS", &dir.path("os/browsers.json"))
            .replace("EXTRAS", &dir.path("os/extras.json"))
            .replace("COMPONENTS", &dir.path("os/components.json"));
        dir.write("share/integrations/example-installer.conf", &conf);
        dir.write("os/browsers.json", r#"{"browsers": [{"id": "vivaldi", "packages": ["vivaldi"], "desktop": ["vivaldi-stable.desktop"]}, {"id": "firefox", "packages": ["firefox"], "desktop": ["firefox.desktop"]}]}"#);
        dir.write("os/extras.json", r#"{"extras": [{"id": "monitor", "components": ["monitor"]}]}"#);
        dir.write("os/components.json", r#"{"components": [{"id": "monitor", "packages": ["monitor-git"]}]}"#);
        dir.write("os-release", "NAME=\"Example OS\"\nID=example\n");
        dir.write("zoneinfo/UTC", "TZif");
        dir.write("zoneinfo/Europe/Lisbon", "TZif");
        dir.write("firmware/efi/efivars/x", "");
        // a TPM 2.0, as most computers have (a test of a computer without one removes the folder)
        dir.write("tpm/tpm0/tpm_version_major", "2\n");
        dir.write("resolv.conf", "# made up\n");
        dir.write("medium/airootfs.sfs", "squashfs\n");
        // the live system's mkinitcpio.conf, the medium's own (as in `medium()`)
        dir.write("mkinitcpio.conf", MKINITCPIO_CONF);
        dir.write("meminfo", "MemTotal:       16000000 kB\nMemFree:         9000000 kB\nMemAvailable:   12000000 kB\n");
        // a real computer's firmware (an unattended install needs a virtual machine's)
        dir.write("dmi/sys_vendor", "Example Computers\n");
        dir.write("dmi/product_name", "Example Desktop\n");
        dir.write("sys/block/vdz/serial", "TEST0001\n");
        // the live system's pacman: its installed list, the medium's package lists and its pacman.conf (for --prefetch)
        dir.write("pacman/local/ALPM_DB_VERSION", "9\n");
        dir.write("pacman/sync/core.db", "the medium's core list");
        dir.write("pacman/sync/extra.db", "the medium's extra list");
        // as old as the medium (they were fetched for its build)
        for list in ["core.db", "extra.db"] {
            set_time(&dir.path(&format!("pacman/sync/{list}")), medium_lists_time());
        }
        // the live system's keyring (archiso's pacman-init.service at each start)
        dir.write("gnupg/pubring.gpg", "the live keys");
        dir.write("gnupg/trustdb.gpg", "the live trust");
        dir.write("gnupg/private-keys-v1.d/local.key", "the local key");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path("gnupg/private-keys-v1.d"), std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(dir.path("gnupg/private-keys-v1.d/local.key"), std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        dir.write(
            "pacman.conf",
            "[options]\nParallelDownloads = 5\nSigLevel = Required DatabaseOptional\n[core]\nInclude = /etc/pacman.d/mirrorlist\n",
        );
        std::fs::create_dir_all(dir.path("target")).unwrap();
        let host = Host {
            integration_dirs: vec![dir.path("share/integrations"), dir.path("etc/integrations")],
            os_release: dir.path("os-release"),
            zoneinfo: dir.path("zoneinfo"),
            efi: dir.path("firmware/efi"),
            resolv_conf: dir.path("resolv.conf"),
            nm_connections: dir.path("nm/system-connections"),
            prefetch: dir.path("prefetch"),
            updates: dir.path("updates"),
            pacman_db: dir.path("pacman"),
            pacman_conf: dir.path("pacman.conf"),
            copytoram: dir.path("copytoram"),
            cmdline: dir.path("cmdline"),
            pacman_gnupg: dir.path("gnupg"),
            keys: dir.path("keys"),
            mkinitcpio_conf: dir.path("mkinitcpio.conf"),
            dmi: dir.path("dmi"),
            sys_block: dir.path("sys/block"),
            dev: dir.path("dev"),
            meminfo: dir.path("meminfo"),
            medium_check: dir.path("run-install"),
            boot_medium: dir.path("bootmnt"),
            install_lock: dir.path("install.lock"),
            tpm: dir.path("tpm"),
        };
        let env = Env { sfs: Some(dir.path("medium/airootfs.sfs")), target: Some(dir.path("target")) };
        Live { dir, host, env }
    }

    pub fn target(&self) -> String {
        self.dir.path("target")
    }

    pub fn fake(&self) -> Fake {
        Fake::new(&self.target())
    }

    /// Runs the program: (exit code, the made-up computer afterwards).
    pub fn run(&self, fake: &mut Fake, args: &[&str], plan: &str) -> i32 {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        install_system::main_with(&args, Box::new(std::io::Cursor::new(plan.as_bytes().to_vec())), &self.env, self.host.clone(), fake)
    }

    /// `--check-medium`; `stop` says when standard input closed.
    pub fn check_medium(&self, fake: &mut Fake, stop: &dyn Fn() -> bool) -> i32 {
        install_system::medium_with(&self.env, self.host.clone(), fake, stop)
    }

    /// `--unattended`.
    pub fn unattended(&self, fake: &mut Fake) -> i32 {
        install_system::unattended::main(&self.env, self.host.clone(), fake)
    }

    /// Runs the program with its standard input from `input` (a pipe a test writes to as the window would).
    pub fn run_from(&self, fake: &mut Fake, input: Box<dyn std::io::Read + Send>) -> i32 {
        install_system::main_with(&[], input, &self.env, self.host.clone(), fake)
    }

    /// --prefetch with these choices; `stop` says when standard input closed.
    pub fn prefetch(&self, fake: &mut Fake, choices: &str, stop: &dyn Fn() -> bool) -> i32 {
        install_system::prefetch_with(choices, &self.env, self.host.clone(), fake, stop)
    }

    pub fn read(&self, rest: &str) -> String {
        std::fs::read_to_string(format!("{}/{rest}", self.target())).unwrap_or_else(|e| panic!("{rest}: {e}"))
    }
}

/// The output without the milliseconds of `STEP n N ms text` and `DONE ms`, which follow the made-up clock.
pub fn plain(out: &[String]) -> Vec<String> {
    out.iter()
        .map(|l| {
            let w: Vec<&str> = l.splitn(5, ' ').collect();
            match w.as_slice() {
                ["STEP", n, total, ms, text] if ms.parse::<u64>().is_ok() => format!("STEP {n} {total} {text}"),
                ["DONE", ms] if ms.parse::<u64>().is_ok() => "DONE".to_string(),
                _ => l.clone(),
            }
        })
        .collect()
}

/// A plan the window could send: the whole of /dev/vdz.
pub fn plan() -> Py {
    install_system::pyjson::loads(
        &format!(
            r#"{{"disk": "/dev/vdz", "mode": "erase", "encrypt": false, "encrypt_password": "",
               "user": {{"name": "Ada Example", "login": "ada", "password": "{ACCOUNT_PW}"}},
               "hostname": "test-pc", "timezone": "Europe/Lisbon", "locale": "en_US.UTF-8", "keymap": "us", "keymap_variant": ""}}"#
        ),
        20,
    )
    .unwrap()
}

/// The plan with some values changed (JSON text for each).
pub fn plan_with(changes: &[(&str, &str)]) -> String {
    let mut p = plan();
    if let Py::Dict(d) = &mut p {
        for (k, v) in changes {
            d.insert(k.to_string(), install_system::pyjson::loads(v, 20).unwrap());
        }
    }
    p.dumps()
}

/// A manual plan beside Windows (Disk::windows): its EFI partition kept, a new btrfs / in the free space.
pub fn manual_plan(extra: &[(&str, &str)]) -> String {
    let mut changes = vec![
        ("mode", r#""manual""#),
        ("new_table", "false"),
        ("delete", "[]"),
        ("create", r#"[{"id": "r", "start": 322122547200, "size": 161061273600, "kind": "linux"}]"#),
        ("use", r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}, {"part": "new:r", "mount": "/", "format": "btrfs"}]"#),
    ];
    changes.extend_from_slice(extra);
    plan_with(&changes)
}

/// A manual plan across two disks (YGG-310): an EFI partition and / on /dev/vdz, /home on /dev/vdy, each with a new partition table.
pub fn two_disks(extra: &[(&str, &str)]) -> String {
    let mut changes = vec![
        ("mode", r#""manual""#),
        ("new_table", "true"),
        ("delete", "[]"),
        (
            "create",
            r#"[{"id": "e", "start": 1048576, "size": 2147483648, "kind": "efi"},
                {"id": "r", "start": 2148532224, "size": 107374182400, "kind": "linux"}]"#,
        ),
        (
            "use",
            r#"[{"part": "new:e", "mount": "/boot/efi", "format": "vfat"}, {"part": "new:r", "mount": "/", "format": "btrfs"},
                {"part": "new:h", "mount": "/home", "format": "ext4"}]"#,
        ),
        (
            "more_disks",
            r#"[{"disk": "/dev/vdy", "new_table": true, "delete": [],
                 "create": [{"id": "h", "start": 1048576, "size": 107374182400, "kind": "linux"}]}]"#,
        ),
    ];
    changes.extend_from_slice(extra);
    plan_with(&changes)
}

/// The plan the window makes beside Windows for an OS on systemd-boot: Windows' EFI partition kept, a new 1 GiB boot partition
/// and / after it, in the free space.
pub fn sd_beside_windows() -> String {
    manual_plan(&[
        (
            "create",
            r#"[{"id": "1", "start": 322122547200, "size": 1073741824, "kind": "xbootldr"},
                {"id": "2", "start": 323196289024, "size": 161061273600, "kind": "linux"}]"#,
        ),
        (
            "use",
            r#"[{"part": "/dev/vdz1", "mount": "/boot/efi", "format": null}, {"part": "new:1", "mount": "/boot", "format": "vfat"},
                {"part": "new:2", "mount": "/", "format": "btrfs"}]"#,
        ),
    ])
}

/// D1 of the faster install: the Disk page's confirmation sends the first part, steps 1 to 7 run while the person answers the
/// rest, and Install sends the whole plan.
pub fn first_part(full: &str) -> String {
    use install_system::pyjson::{Dict, Py};
    let p = install_system::pyjson::loads(full, 20).unwrap();
    let mut first = Dict::default();
    for (k, v) in p.as_dict().unwrap().iter().filter(|(k, _)| *k != "user" && *k != "hostname") {
        first.insert(k.clone(), v.clone());
    }
    first.insert("stage".into(), Py::Str("disk".into()));
    Py::Dict(first).dumps()
}
