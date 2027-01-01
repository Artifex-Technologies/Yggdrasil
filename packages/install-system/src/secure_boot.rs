//! Secure Boot for an OS that asks for it (`secure_boot = yes` in its installer integration file; YGG-296 on GRUB, YGG-455 on
//! systemd-boot): what the install does to set it up: its own keys (sbctl); the boot files signed (on GRUB a GRUB built for it,
//! the kernels and memtest; on systemd-boot its program, while the OS signs the images it builds and memtest); everything the
//! firmware may start found signed; and the keys enrolled at the new system's first start.
//!
//! Secure Boot's state itself (UEFI's `SecureBoot` and `SetupMode` variables) is `yggdrasil_conf::secure_boot::state`, read from
//! `Host::efi` + `/efivars` here and in install.rs.
//!
//! What is decided from what was read (`decide`), GRUB's files to sign (`files`), the marker's text (`marker_text`,
//! `read_marker`), what sbctl said (`unsigned`) and the enrollment's command line (`enroll_argv`) are pure functions. `tpm2`
//! reads the kernel's list of TPMs, `other_loaders` the EFI partition's folders, `efi_programs` a folder's EFI programs,
//! `systemd_boot_files` what a start on systemd-boot may start, and `enroll_main` the new system's files and runs sbctl. The install's steps that use them are in install.rs; the
//! first start's enrollment is `enroll_main` below.

use std::path::Path;

use yggdrasil_conf::secure_boot::{state, State};

use crate::conf::Loader;
use crate::systemd_boot::{CMDLINE, FALLBACK, ON_ESP, PROGRAM, PROGRAM_SIGNED, SNAPSHOT_UKIS, UKIS};

/// What GRUB is installed with under Secure Boot, both for its named copy and the fallback copy (GRUB 2.16). The firmware
/// checks GRUB's own file; GRUB then checks everything it loads (lockdown), and it refuses all of it ("verification requested
/// but nobody cares") unless a verifier takes the file. Without shim, the verifiers that can are the `tpm` module (it takes
/// and measures every file, command and the kernel command line, and needs no signature file for each: the only one with
/// that property) and the `pgp` one (a detached .sig for every file). `--disable-shim-lock` keeps GRUB from asking a shim
/// that is not there to verify the kernel; the kernel itself is then checked by the firmware, against the keys enrolled
/// (loader/efi/linux.c hands a modern kernel to LoadImage).
pub const GRUB_OPTIONS: [&str; 2] = ["--disable-shim-lock", "--modules=tpm"];

/// Where the first start's enrollment is waiting for its one try (root only): present only when the install signed
/// everything and the check passed. What it says: `marker_text`.
pub const MARKER: &str = "/var/lib/yggdrasil-install/secure-boot-pending";
/// The unit that runs `yggdrasil-install-system --secure-boot-enroll` once, after the new system reached its graphical target.
pub const UNIT: &str = "yggdrasil-secure-boot-enroll.service";
/// What sbctl keeps of the files it signs (one object, a file's path to where it came from and went to).
pub const FILES_DB: &str = "/var/lib/sbctl/files.json";
/// What makes sbctl use another layout than the one this install sets up (sbctl 0.18): its own configuration file (key folder and list
/// of signed files named in it), or the old /usr/share/secureboot folder where it keeps them without one.
pub const SBCTL_CONFIG: [&str; 2] = ["/etc/sbctl/sbctl.conf", "/usr/share/secureboot"];
/// memtest86+'s EFI program, when the OS has it (boot_files.rs), on either boot loader.
pub const MEMTEST: &str = "/boot/memtest86+/memtest86x64.efi";

/// Whether the computer has a TPM 2.0: the kernel's first TPM (`dir`/tpm0, /sys/class/tpm) says its version.
pub fn tpm2(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("tpm0/tpm_version_major")).is_ok_and(|v| v.trim() == "2")
}

/// The names under the EFI partition's EFI folder that are neither the fallback folder (BOOT), Windows' (Microsoft) nor `ours`
/// (GRUB's folder; empty on systemd-boot, which has none of its own name), compared without case, sorted: other systems' boot
/// loaders, which may stop starting once Secure Boot checks them (nothing of theirs is signed with our keys). BOOT is one of them
/// when a systemd-boot is in it: before ours is installed that is another system's, and this install does not replace it.
pub fn other_loaders(esp_efi: &Path, ours: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(esp_efi) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let name = n.to_ascii_lowercase();
            let fallback = || std::fs::read(esp_efi.join(n).join("BOOTX64.EFI"));
            match &name[..] {
                "microsoft" => false,
                "boot" => fallback().is_ok_and(|program| is_systemd_boot(&program)),
                _ => name != ours.to_ascii_lowercase(),
            }
        })
        .collect();
    names.sort();
    names
}

/// What the install does about Secure Boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Keys, the boot loader set up for it (GRUB built for it), every boot file signed, the keys enrolled at the first start.
    SetUp,
    /// Left as it is, and why (one INFO line).
    Not(String),
    /// Left as it is because the system image itself is wrong (one WARN line).
    Refused(String),
}

/// What this computer and the system image say of it: all but what is on the disk. The install program reads it of the new system, once,
/// at the start of step 7, before the boot loader is installed; the installer's window of the live one, which is the same image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Here {
    pub state: State,
    pub tpm2: bool,
    pub sbctl_present: bool,
    pub keys_in_image: bool,
    /// sbctl set up another way by the image (a configuration file, or the old /usr/share/secureboot folder): its files are elsewhere
    pub sbctl_configured: bool,
}

impl Here {
    /// Of the system under `root`, the firmware's folder `efi` (/sys/firmware/efi) and the kernel's list of TPMs (`tpm`, /sys/class/tpm).
    pub fn read(root: &Path, efi: &Path, tpm: &Path) -> Here {
        let at = |path: &str| root.join(path.trim_start_matches('/'));
        Here {
            state: yggdrasil_conf::secure_boot::state(&efi.join("efivars")),
            tpm2: tpm2(tpm),
            sbctl_present: at("/usr/bin/sbctl").exists(),
            keys_in_image: yggdrasil_conf::secure_boot::own_keys(root),
            sbctl_configured: SBCTL_CONFIG.iter().any(|p| at(p).symlink_metadata().is_ok()),
        }
    }

    /// Whether Secure Boot is set up (GRUB's options depend on this), for an OS that asked for it. `others`: the other boot loaders on
    /// the EFI partition; `encrypted`: the file system of an encrypted /. A TPM 2.0 is needed on GRUB only: its `tpm` module is what
    /// verifies the files GRUB loads (`GRUB_OPTIONS`). On systemd-boot the firmware itself checks each unified kernel image's file,
    /// with the kernel, start-up image and command line inside it (not what the image's stub takes from outside it, which is the OS's
    /// choice of stub in its presets). A signed start-up image for an encrypted / has to tell the disk from another one with the same
    /// UUID, by a secret on it, and btrfs alone leaves room for one.
    pub fn decide(self, loader: Loader, others: &[String], encrypted: Option<&str>) -> Decision {
        let Here { state, tpm2, sbctl_present, keys_in_image, sbctl_configured } = self;
        let not = |why: &str| Decision::Not(why.to_string());
        match state {
            State::SetupMode => {}
            State::On | State::Off => {
                return Decision::Not(format!(
                    "the firmware isn't in setup mode ({}). To set up Secure Boot, clear the firmware's Secure Boot keys before installing",
                    state.words().to_lowercase()
                ))
            }
            State::Absent => return not("your computer's firmware doesn't have Secure Boot"),
            State::Unknown => return not("couldn't read the state of Secure Boot"),
        }
        if loader == Loader::Grub && !tpm2 {
            return not("your computer doesn't have TPM 2.0, which GRUB needs for Secure Boot");
        }
        if !sbctl_present {
            return not("the system doesn't have sbctl, which creates and uses the keys");
        }
        if keys_in_image {
            return Decision::Refused("the system image came with Secure Boot keys, which are never reused".to_string());
        }
        if sbctl_configured {
            return Decision::Refused("the system image configures sbctl itself".to_string());
        }
        if !others.is_empty() {
            return Decision::Not(format!(
                "another system's boot loader is on the EFI partition ({}), and it may stop working unless Microsoft signed it",
                others.join(", ")
            ));
        }
        if let Some(kind) = encrypted.filter(|kind| loader == Loader::SystemdBoot && *kind != "btrfs") {
            return Decision::Not(format!("on an encrypted disk, it needs btrfs, but / is {kind}. To set it up, choose btrfs for /"));
        }
        Decision::SetUp
    }
}

/// GRUB's boot files to sign, as paths inside the new system, in the order they are signed (each with `sbctl sign -s`): GRUB's own file (`loader_id`'s folder on the EFI partition), the fallback copy when one was written,
/// every kernel, and memtest when it is there. Never anything of Windows' or of another system's.
pub fn files(loader_id: &str, fallback: bool, memtest: bool, kernels: &[String]) -> Vec<String> {
    let mut list = vec![format!("/boot/efi/EFI/{loader_id}/grubx64.efi")];
    if fallback {
        list.push("/boot/efi/EFI/BOOT/BOOTX64.EFI".to_string());
    }
    let mut kernels: Vec<&String> = kernels.iter().collect();
    kernels.sort();
    list.extend(kernels.into_iter().map(|k| format!("/boot/{k}")));
    if memtest {
        list.push(MEMTEST.to_string());
    }
    list
}

/// The one `sbctl sign` on systemd-boot: the new system's own program, signed to `PROGRAM_SIGNED`, which bootctl copies whenever it is
/// there (bootctl(1), "SIGNED .EFI FILES"), so `systemd-boot-update.service` puts a signed program on the EFI partition after
/// systemd was updated. Kept in sbctl's list (`-s`): sbctl's package hook signs the new program to it first.
pub fn sign_systemd_boot() -> Vec<String> {
    ["sbctl", "sign", "-s", "-o", PROGRAM_SIGNED, PROGRAM].map(String::from).to_vec()
}

/// What the firmware may start, or systemd-boot's menu, on the system at `root` ("" for the one that runs), and what bootctl puts on
/// the EFI partition (`esp`: where it is mounted) next, as paths inside that system: every one must be signed before the keys are
/// enrolled.
/// - systemd-boot's program on the EFI partition, its signed copy in the system, and the firmware's fallback copy when it is a
///   systemd-boot too (`is_systemd_boot`: on an EFI partition kept as it is, it is Windows' or another system's);
/// - the main unified kernel images (`UKIS`) and an OS's snapshot entries' (`SNAPSHOT_UKIS`);
/// - memtest when it is there.
///
/// Err without the program or without a main image: a system starts from these two, so they are gone or cannot be read (a boot
/// partition not mounted, say).
///
/// Never a /boot/vmlinuz-*: a signed kernel would start with any start-up image and command line. Never anything of Windows'
/// or of another system's. Never bootctl's backup of the program its update replaced (EFI/systemd/systemd-boot-fallbackx64.efi):
/// nothing starts it (docs/INSTALLER.md, "Secure Boot").
pub fn systemd_boot_files(root: &str, esp: &str) -> Result<Vec<String>, String> {
    let main = efi_programs(root, UKIS);
    if main.is_empty() {
        return Err(format!("there's no unified kernel image in {UKIS}"));
    }
    let mut list = vec![format!("{esp}/{ON_ESP}")];
    if !crate::py::exists(&format!("{root}{}", list[0])) {
        return Err(format!("systemd-boot isn't on the EFI partition ({} is missing)", list[0]));
    }
    let fallback = format!("{esp}/{FALLBACK}");
    if std::fs::read(format!("{root}{fallback}")).is_ok_and(|program| is_systemd_boot(&program)) {
        list.push(fallback);
    }
    list.push(PROGRAM_SIGNED.to_string());
    list.extend(main);
    list.extend(efi_programs(root, SNAPSHOT_UKIS));
    if crate::py::exists(&format!("{root}{MEMTEST}")) {
        list.push(MEMTEST.to_string());
    }
    Ok(list)
}

/// Whether an EFI program is a systemd-boot, of whatever system: by the words bootctl knows it by.
fn is_systemd_boot(program: &[u8]) -> bool {
    let words = b"#### LoaderInfo: systemd-boot ";
    program.windows(words.len()).any(|w| w == words)
}

/// The marker's text, for the first start's enrollment (`read_marker`): empty on GRUB, whose EFI partition is always at
/// /boot/efi; on systemd-boot the loader and where the EFI partition is mounted (`esp`), as `loader=` and `esp=` lines.
pub fn marker_text(loader: Loader, esp: &str) -> String {
    match loader {
        Loader::Grub => String::new(),
        Loader::SystemdBoot => format!("loader=systemd-boot\nesp={esp}\n"),
    }
}

/// What the marker says (`marker_text`): the boot loader and where the EFI partition is mounted. None for anything else.
pub fn read_marker(text: &str) -> Option<(Loader, String)> {
    if text.trim().is_empty() {
        return Some((Loader::Grub, crate::install::Layout::of(Loader::Grub, false).esp.to_string()));
    }
    let (mut loader, mut esp) = (None, None);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.split_once('=')? {
            ("loader", "systemd-boot") => loader = Some(Loader::SystemdBoot),
            ("esp", path) => esp = Some(crate::conf::absolute(Some(path))?),
            _ => return None,
        }
    }
    Some((loader?, esp?))
}

/// Every EFI program under `dir` of the system at `root` (a name ending in .efi, without case, as systemd-boot finds them), at
/// any depth, as paths inside that system, sorted; none when `dir` is not there.
pub fn efi_programs(root: &str, dir: &str) -> Vec<String> {
    let mut found = vec![];
    let mut folders = vec![format!("{root}{dir}")];
    while let Some(folder) = folders.pop() {
        let Ok(rd) = std::fs::read_dir(&folder) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = format!("{folder}/{name}");
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                folders.push(path);
            } else if name.to_ascii_lowercase().ends_with(".efi") {
                found.push(path[root.len()..].to_string());
            }
        }
    }
    found.sort();
    found
}

/// Which of the `wanted` files `sbctl verify --json` did not report as signed: every one it names with an `is_signed` other
/// than 1 and every one it does not name at all. Err when what it printed is not JSON, is empty or is not a list: sbctl exits
/// 0 for unsigned files, and when one of them is not a program (cut to nothing, say) it stops there and prints nothing of any.
pub fn unsigned(json: &str, wanted: &[String]) -> Result<Vec<String>, String> {
    if json.trim().is_empty() {
        return Err(format!("one of these isn't an EFI program: {}", wanted.join(", ")));
    }
    let Ok(parsed) = crate::pyjson::loads(json.trim(), 8) else {
        return Err("sbctl verify didn't return JSON".to_string());
    };
    let Some(list) = parsed.as_list() else {
        return Err("sbctl verify didn't return a list".to_string());
    };
    let signed: Vec<&str> =
        list.iter().filter(|e| e.at("is_signed").whole() == Some(1)).filter_map(|e| e.at("file_name").as_str()).collect();
    Ok(wanted.iter().filter(|w| !signed.contains(&w.as_str())).cloned().collect())
}

/// `sbctl --disable-landlock verify --json FILES`, as `Ctx::inside` runs it (after `env`, so the first word sets a variable): the
/// EFI partition (`esp`, where it is mounted) is named, since sbctl asks lsblk for it, which does not work in a chroot. On the new
/// system itself the caller puts `env` first. Without `--disable-landlock` (sbctl's own switch for its sandbox, sbctl(8)) sbctl
/// 0.18's verify reads only the EFI partition and the files in its list, and leaves any other named file out of its JSON: the
/// unified kernel images on a boot partition beside an EFI partition at /efi, signed without -s, and every snapshot entry's
/// image there (YGG-483). sbctl only reads here; its other runs keep the sandbox.
pub fn verify_argv(esp: &str, files: &[String]) -> Vec<String> {
    let mut argv = vec![format!("ESP_PATH={esp}"), "sbctl".into(), "--disable-landlock".into(), "verify".into(), "--json".into()];
    argv.extend_from_slice(files);
    argv
}

/// `sbctl enroll-keys`: ours and Microsoft's (`--microsoft`: Windows' boot manager and graphics cards' firmware are signed by
/// them; with it, as with `-t`, `-a` or `--yolo`, sbctl skips its check of the firmware's event log for option ROMs, since
/// Microsoft's Option ROM CA is then in db), `--ignore-immutable` (skips only sbctl's check of efivarfs' immutable flag on the keys: sbctl clears it where it writes),
/// and with the firmware's own default keys for db and KEK when `builtin` (its vendor's option ROMs). Never `--yolo` or
/// `--yes-this-might-brick-my-machine`, `-t`/`--tpm-eventlog`, nor `-a`/`--append`.
pub fn enroll_argv(builtin: bool) -> Vec<String> {
    let mut argv: Vec<String> = ["sbctl", "enroll-keys", "--microsoft", "--ignore-immutable"].iter().map(|s| s.to_string()).collect();
    if builtin {
        argv.push("--firmware-builtin=db,KEK".to_string());
    }
    argv
}

/// What the first start's enrollment says when it worked.
pub const ENROLLED: &str = "Secure Boot keys enrolled (ours and Microsoft's, for Windows and graphics cards' firmware); Secure Boot \
checks start at the next start when the firmware's Secure Boot option is on; the install USB stick then starts only with \
Secure Boot off";

/// What a program said, for the end of a WARN: the end of its error output (its output when that is empty), as the install says a
/// failed program.
pub fn said(r: &crate::py::R<crate::sys::Output>) -> String {
    match r {
        Ok(o) => crate::py::tail_chars(pycompat::strip(if o.stderr.is_empty() { &o.stdout } else { &o.stderr }), 400).to_string(),
        Err(crate::py::Fail::Stop(m) | crate::py::Fail::Crash(m)) => m.clone(),
    }
}

/// `what`, then ": " and what the program said when it said anything.
pub fn with_said(what: &str, r: &crate::py::R<crate::sys::Output>) -> String {
    let said = said(r);
    if said.is_empty() {
        what.to_string()
    } else {
        format!("{what}: {said}")
    }
}

/// The files `sbctl verify` must find signed, from sbctl's own list (`/var/lib/sbctl/files.json`, text): an object of each signed
/// file's input path to `{"file", "output_file"}`, where the output is the file that is signed (`sbctl sign -o` makes it another
/// than the input) and the one `sbctl verify` checks. None when the list is not that shape, or an entry has no output. A blank file is
/// an empty list, as for sbctl, which makes one where there is none.
pub fn signed_outputs(text: &str) -> Option<Vec<String>> {
    if text.trim().is_empty() {
        return Some(vec![]);
    }
    let parsed = crate::pyjson::loads(text, 8).ok()?;
    let list = parsed.as_dict()?;
    let mut out: Vec<String> = vec![];
    for (_, entry) in list.iter() {
        let file = entry.at("output_file").as_str().filter(|f| !f.is_empty())?;
        if !out.iter().any(|o| o == file) {
            out.push(file.to_string());
        }
    }
    Some(out)
}

/// `--secure-boot-enroll`, run once by `UNIT` after the new system reached its graphical target (the signed boot loader and
/// kernel started on this computer, still in setup mode). `root` is "" on the new system. One try: the marker is removed, and
/// that made durable, before anything that touches the firmware, and every check is made again, since the computer may have
/// changed since the install. What the marker says (`read_marker`) names the boot loader, for the TPM GRUB needs, and the EFI
/// partition sbctl is told of; an empty one (GRUB's) on a system with `CMDLINE` (one on systemd-boot) stops it. What must be
/// signed is on GRUB everything in sbctl's list; on systemd-boot what a start may start (`systemd_boot_files`), and beside it
/// what that list has (fwupd's program, say), which may be empty or not there. Says INFO or WARN lines; exit code 0 enrolled
/// or nothing to do, 1 not enrolled.
pub fn enroll_main(root: &str, host: &crate::install::Host, sys: &mut dyn crate::sys::System) -> i32 {
    let marker = format!("{root}{MARKER}");
    if !Path::new(&marker).exists() {
        return 0;
    }
    let say = |sys: &mut dyn crate::sys::System, kind: &str, text: &str| {
        let _ = sys.out(&format!("{kind} {text}"));
    };
    let warn = |sys: &mut dyn crate::sys::System, why: &str| {
        say(sys, "WARN", &format!("Secure Boot keys not enrolled: {why}"));
        1
    };
    if sys.euid() != 0 {
        say(sys, "ERROR", "yggdrasil-install-system --secure-boot-enroll needs root");
        return 1;
    }
    // what the install wrote there, read before it goes
    let said = std::fs::read_to_string(&marker).ok();
    // one try: the marker goes first and for good (the folder written out), since the firmware is written right after and
    // a power cut or a crash must never make it a second one; nothing is run when it cannot be done
    match std::fs::remove_file(&marker) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(_) => return warn(sys, "the marker could not be removed"),
    }
    let parent = Path::new(&marker).parent().unwrap_or(Path::new("/"));
    if std::fs::File::open(parent).and_then(|d| d.sync_all()).is_err() {
        return warn(sys, "the marker's removal could not be written out");
    }
    // an empty marker is GRUB's: on a system that starts through systemd-boot (it has /etc/kernel/cmdline, docs/CONTRACTS.md)
    // it is not the install's, and read as GRUB's it would leave the images the menu starts unchecked
    let systemd_boot = crate::py::lexists(&format!("{root}{CMDLINE}"));
    let Some((loader, esp)) = said.as_deref().and_then(read_marker).filter(|(l, _)| *l == Loader::SystemdBoot || !systemd_boot) else {
        return warn(sys, "the marker is not as the install writes it");
    };
    let state = state(Path::new(&format!("{}/efivars", host.efi)));
    if state != State::SetupMode {
        return warn(sys, &format!("the firmware is no longer in setup mode ({})", state.words().to_lowercase()));
    }
    if loader == Loader::Grub && !tpm2(Path::new(&host.tpm)) {
        return warn(sys, "this computer has no TPM 2.0 now, which GRUB needs under Secure Boot");
    }
    // what sbctl signed, read from its own list: the files it checks, which are each entry's output
    let listed = match std::fs::read_to_string(format!("{root}{FILES_DB}")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(vec![]),
        read => read.ok().and_then(|text| signed_outputs(&text)),
    };
    let Some(listed) = listed else {
        return warn(sys, "sbctl's list of signed files is not as sbctl writes it");
    };
    let mut wanted = match loader {
        Loader::Grub if listed.is_empty() => return warn(sys, "sbctl's list of signed files is missing or empty"),
        Loader::Grub => vec![],
        Loader::SystemdBoot => match systemd_boot_files(root, &esp) {
            Ok(files) => files,
            Err(why) => return warn(sys, &why),
        },
    };
    for file in listed {
        if !wanted.contains(&file) {
            wanted.push(file);
        }
    }
    let mut verify = vec!["env".to_string()];
    verify.extend(verify_argv(&esp, &wanted));
    let ran = sys.run(&verify, None);
    let verified = match &ran {
        Ok(r) => unsigned(&r.stdout, &wanted),
        Err(_) => Err("sbctl verify could not be run".to_string()),
    };
    match verified {
        Ok(missing) if missing.is_empty() => {}
        Ok(missing) => return warn(sys, &format!("not signed: {}", missing.join(", "))),
        Err(why) => return warn(sys, &with_said(&why, &ran)),
    }
    // the firmware's own keys too, and once more without them when that fails, for whatever cause (nothing is written before every
    // list is built)
    let mut last = sys.run(&enroll_argv(true), None);
    if matches!(&last, Ok(r) if r.code == 0) {
        say(sys, "INFO", ENROLLED);
        return 0;
    }
    say(sys, "INFO", &with_said("enrolling with the firmware's own keys failed; trying once more without them", &last));
    last = sys.run(&enroll_argv(false), None);
    if matches!(&last, Ok(r) if r.code == 0) {
        say(sys, "INFO", ENROLLED);
        return 0;
    }
    warn(sys, &with_said("sbctl enroll-keys failed; the system starts as before", &last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("install-system-sb-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_tpm_2_is_told_by_the_kernels_version_file() {
        for (name, text, want) in
            [("two", Some("2\n"), true), ("one", Some("1\n"), false), ("empty", Some(""), false), ("none", None, false)]
        {
            let dir = scratch(name);
            if let Some(text) = text {
                std::fs::create_dir_all(dir.join("tpm0")).unwrap();
                std::fs::write(dir.join("tpm0/tpm_version_major"), text).unwrap();
            }
            assert_eq!(tpm2(&dir), want, "{name}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert!(!tpm2(Path::new("/nonexistent/tpm")));
    }

    #[test]
    fn other_systems_boot_loaders_are_the_names_besides_ours_windows_and_the_fallback() {
        let dir = scratch("loaders");
        for n in ["BOOT", "Microsoft", "example", "systemd", "Fedora"] {
            std::fs::create_dir_all(dir.join(n)).unwrap();
        }
        assert_eq!(other_loaders(&dir, "Example"), ["Fedora", "systemd"], "without case, sorted");
        assert_eq!(other_loaders(&dir, "systemd"), ["Fedora", "example"], "ours is ignored");
        assert_eq!(other_loaders(&dir, ""), ["Fedora", "example", "systemd"], "none of ours");
        assert!(other_loaders(Path::new("/nonexistent/EFI"), "x").is_empty());
        // the fallback copy counts when it is a systemd-boot, and Windows' or GRUB's does not
        for (program, there) in [(&b"MZ Windows Boot Manager"[..], false), (OURS, true)] {
            std::fs::write(dir.join("BOOT/BOOTX64.EFI"), program).unwrap();
            assert_eq!(other_loaders(&dir, "").contains(&"BOOT".to_string()), there);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn no(why: &str) -> Decision {
        Decision::Not(why.to_string())
    }

    /// The decision for an unencrypted /.
    fn decide(state: State, loader: Loader, tpm2: bool, sbctl: bool, keys: bool, configured: bool, others: &[String]) -> Decision {
        Here { state, tpm2, sbctl_present: sbctl, keys_in_image: keys, sbctl_configured: configured }.decide(loader, others, None)
    }

    #[test]
    fn an_encrypted_disk_needs_btrfs_on_systemd_boot() {
        let on = |loader, kind| {
            let here = Here { state: State::SetupMode, tpm2: true, sbctl_present: true, keys_in_image: false, sbctl_configured: false };
            here.decide(loader, &[], Some(kind))
        };
        assert_eq!([on(Loader::SystemdBoot, "btrfs"), on(Loader::Grub, "ext4")], [Decision::SetUp, Decision::SetUp]);
        for kind in ["ext4", "xfs"] {
            let why = format!("on an encrypted disk, it needs btrfs, but / is {kind}. To set it up, choose btrfs for /");
            assert_eq!(on(Loader::SystemdBoot, kind), no(&why));
        }
    }

    #[test]
    fn secure_boot_is_set_up_only_from_setup_mode_with_everything_in_place() {
        let none: &[String] = &[];
        assert_eq!(decide(State::SetupMode, Loader::Grub, true, true, false, false, none), Decision::SetUp);
        // on and off: the keys cannot be enrolled, and the way to have it set up is said
        for state in [State::On, State::Off] {
            let Decision::Not(why) = decide(state, Loader::Grub, true, true, false, false, none) else { panic!("{state:?}") };
            assert!(why.starts_with("the firmware isn't in setup mode ("), "{why}");
            assert!(why.ends_with("To set up Secure Boot, clear the firmware's Secure Boot keys before installing"), "{why}");
        }
        // no Secure Boot at all, or a state that could not be read: no advice about clearing keys
        assert_eq!(
            decide(State::Absent, Loader::Grub, true, true, false, false, none),
            no("your computer's firmware doesn't have Secure Boot")
        );
        assert_eq!(decide(State::Unknown, Loader::Grub, true, true, false, false, none), no("couldn't read the state of Secure Boot"));
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, false, true, false, false, none),
            no("your computer doesn't have TPM 2.0, which GRUB needs for Secure Boot")
        );
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, true, false, false, false, none),
            no("the system doesn't have sbctl, which creates and uses the keys")
        );
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, true, true, true, false, none),
            Decision::Refused("the system image came with Secure Boot keys, which are never reused".into())
        );
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, true, true, false, false, &["Fedora".to_string(), "systemd".to_string()]),
            no("another system's boot loader is on the EFI partition (Fedora, systemd), and it may stop working unless Microsoft signed \
                it")
        );
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, true, true, false, true, none),
            Decision::Refused("the system image configures sbctl itself".into())
        );
        // every combination: only the one all-clear row sets it up
        for bits in 0..32u8 {
            let (tpm, sbctl, keys, others, configured) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0, bits & 16 != 0);
            let o: Vec<String> = if others { vec!["x".into()] } else { vec![] };
            for state in [State::On, State::Off, State::SetupMode, State::Absent, State::Unknown] {
                let want = state == State::SetupMode && tpm && sbctl && !keys && !configured && !others;
                assert_eq!(decide(state, Loader::Grub, tpm, sbctl, keys, configured, &o) == Decision::SetUp, want, "{bits} {state:?}");
            }
        }
    }

    #[test]
    fn sbctls_list_of_signed_files_gives_the_outputs_it_checks() {
        let real = r#"{"/boot/vmlinuz-linux": {"file": "/boot/vmlinuz-linux", "output_file": "/boot/vmlinuz-linux"},
                       "/usr/lib/fwupd/efi/fwupdx64.efi": {"file": "/usr/lib/fwupd/efi/fwupdx64.efi", "output_file": "/usr/lib/fwupd/efi/fwupdx64.efi.signed"}}"#;
        assert_eq!(
            signed_outputs(real),
            Some(vec!["/boot/vmlinuz-linux".to_string(), "/usr/lib/fwupd/efi/fwupdx64.efi.signed".to_string()]),
            "the output, not the input"
        );
        let same = r#"{"/a": {"file": "/a", "output_file": "/x"}, "/b": {"file": "/b", "output_file": "/x"}}"#;
        assert_eq!(signed_outputs(same), Some(vec!["/x".to_string()]), "each output once");
        for none in ["{}\n", "", "\n"] {
            assert_eq!(signed_outputs(none), Some(vec![]), "{none:?}: the list of a system that has signed nothing");
        }
        for bad in [
            "[]",
            "not json",
            r#"{"/a": {}}"#,
            r#"{"/a": {"file": "/a"}}"#,
            r#"{"/a": {"output_file": ""}}"#,
            r#"{"/a": "/a"}"#,
            r#"{"/a": {"output_file": 1}}"#,
        ] {
            assert_eq!(signed_outputs(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_files_to_sign_are_ours_only_and_never_windows() {
        let kernels = ["vmlinuz-linux-lts".to_string(), "vmlinuz-linux".to_string()];
        assert_eq!(
            files("Example", true, true, &kernels),
            [
                "/boot/efi/EFI/Example/grubx64.efi",
                "/boot/efi/EFI/BOOT/BOOTX64.EFI",
                "/boot/vmlinuz-linux",
                "/boot/vmlinuz-linux-lts",
                "/boot/memtest86+/memtest86x64.efi"
            ]
        );
        // an EFI partition kept beside Windows: no fallback copy, so nothing of EFI/BOOT or EFI/Microsoft
        let kept = files("Example", false, false, &kernels[1..]);
        assert_eq!(kept, ["/boot/efi/EFI/Example/grubx64.efi", "/boot/vmlinuz-linux"]);
        for f in files("Example", true, true, &kernels).iter().chain(kept.iter()) {
            assert!(!f.contains("Microsoft") && !f.contains("fwupd"), "{f}");
        }
    }

    #[test]
    fn only_json_that_says_every_file_is_signed_counts() {
        let wanted = ["/a".to_string(), "/b".to_string()];
        let ok = r#"[{"file_name": "/a", "is_signed": 1}, {"file_name": "/b", "is_signed": 1}]"#;
        assert_eq!(unsigned(ok, &wanted), Ok(vec![]));
        assert_eq!(unsigned(&format!(" {ok}\n"), &wanted), Ok(vec![]), "whitespace around it");
        let bad = r#"[{"file_name": "/a", "is_signed": 0}, {"file_name": "/b", "is_signed": -1}]"#;
        assert_eq!(unsigned(bad, &wanted), Ok(vec!["/a".to_string(), "/b".to_string()]), "0 and -1 are named");
        // a wanted file missing from the JSON counts as unsigned; a file it was not asked about is ignored
        let some = r#"[{"file_name": "/a", "is_signed": 1}, {"file_name": "/zzz", "is_signed": 0}]"#;
        assert_eq!(unsigned(some, &wanted), Ok(vec!["/b".to_string()]));
        assert_eq!(unsigned("[]", &wanted), Ok(wanted.to_vec()));
        for broken in ["", "   ", "not json", "{\"a\": 1}", "\"a\"", "[{"] {
            let why = unsigned(broken, &wanted).unwrap_err();
            assert_eq!(why == "one of these isn't an EFI program: /a, /b", broken.trim().is_empty(), "{broken:?}: {why}");
        }
    }

    #[test]
    fn enrollment_keeps_microsofts_keys_and_never_skips_sbctls_checks() {
        let with = enroll_argv(true);
        assert_eq!(with, ["sbctl", "enroll-keys", "--microsoft", "--ignore-immutable", "--firmware-builtin=db,KEK"]);
        assert_eq!(enroll_argv(false), ["sbctl", "enroll-keys", "--microsoft", "--ignore-immutable"]);
        for argv in [enroll_argv(true), enroll_argv(false)] {
            for banned in ["--yolo", "--yes-this-might-brick-my-machine", "-t", "--tpm-eventlog", "--append", "-a"] {
                assert!(!argv.iter().any(|a| a == banned), "{banned}");
            }
        }
        assert_eq!(
            verify_argv("/boot/efi", &["/a".to_string()]),
            ["ESP_PATH=/boot/efi", "sbctl", "--disable-landlock", "verify", "--json", "/a"]
        );
    }

    /// The check on each layout (install.rs `Layout`) names where the EFI partition is and turns sbctl's sandbox off; the first
    /// start's enrollment runs the same check, with the EFI partition the marker names.
    #[test]
    fn the_check_names_each_layouts_efi_partition_and_turns_sbctls_sandbox_off() {
        use crate::install::Layout;
        let files = ["/a".to_string(), "/b".to_string()];
        for (loader, boot_partition, want) in [
            (Loader::Grub, false, "ESP_PATH=/boot/efi sbctl --disable-landlock verify --json /a /b"),
            (Loader::Grub, true, "ESP_PATH=/boot/efi sbctl --disable-landlock verify --json /a /b"),
            (Loader::SystemdBoot, false, "ESP_PATH=/boot sbctl --disable-landlock verify --json /a /b"),
            (Loader::SystemdBoot, true, "ESP_PATH=/efi sbctl --disable-landlock verify --json /a /b"),
        ] {
            let esp = Layout::of(loader, boot_partition).esp;
            assert_eq!(verify_argv(esp, &files).join(" "), want, "{loader:?} {boot_partition}");
            let (_, marked) = read_marker(&marker_text(loader, esp)).unwrap();
            assert_eq!(verify_argv(&marked, &files), verify_argv(esp, &files), "{loader:?} {boot_partition}: the first start's");
        }
    }

    /// Whether sbctl 0.18's `verify`, run as `argv` with files named, can read `file`, `listed` being the files in its own list
    /// (files.json: those signed with -s). With its Landlock sandbox on, its default, it reads only the EFI partition it was told
    /// of (`ESP_PATH`) and its list's files (cmd/sbctl/verify.go `RunVerify`, database.go `LandlockFromFileDatabase`), says
    /// "permission denied" for any other and leaves it out of its JSON; `--disable-landlock` turns the sandbox off (main.go).
    fn sbctl_reads(argv: &[String], listed: &[String], file: &str) -> bool {
        let esp = argv.iter().find_map(|a| a.strip_prefix("ESP_PATH=")).expect("the EFI partition is named");
        argv.iter().any(|a| a == "--disable-landlock") || file.starts_with(&format!("{esp}/")) || listed.iter().any(|l| l == file)
    }

    /// A systemd-boot system's files at `dir` ("" inside it), its EFI partition at `esp`: the program, the fallback copy with
    /// `fallback`'s bytes, two main images, a snapshot entry's and memtest.
    fn on_systemd_boot(dir: &Path, esp: &str, fallback: &[u8]) -> String {
        let root = dir.to_string_lossy().into_owned();
        let put = |path: &str, data: &[u8]| {
            let path = format!("{root}{path}");
            std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        };
        put(&format!("{esp}/{ON_ESP}"), OURS);
        put(&format!("{esp}/{FALLBACK}"), fallback);
        for file in ["/boot/EFI/Linux/example-linux.efi", "/boot/EFI/Linux/example-linux-lts.efi", "/boot/snapshots/3/linux.efi", MEMTEST] {
            put(file, b"MZ");
        }
        // what is never one of them: a kernel, an unfinished image, bootctl's backup, another system's loader
        for file in ["/boot/vmlinuz-linux", "/boot/EFI/Linux/.example-linux.efi.0123abcd", "/efi/EFI/Microsoft/Boot/bootmgfw.efi"] {
            put(file, b"MZ");
        }
        put(&format!("{esp}/EFI/systemd/systemd-boot-fallbackx64.efi"), OURS);
        root
    }

    /// The words every systemd-boot has, in the middle of the file.
    const OURS: &[u8] = b"MZ\0\0#### LoaderInfo: systemd-boot 262.3-1-arch ####\0\0";

    /// Every file the check asks about can be read by sbctl, on every layout. With a boot partition the unified kernel images are on
    /// /boot, outside the EFI partition at /efi and outside sbctl's list, so with the sandbox on they were never found signed
    /// and Secure Boot was never set up there (YGG-483).
    #[test]
    fn sbctl_can_read_every_file_the_check_names_on_every_layout() {
        use crate::install::Layout;
        for (loader, boot_partition) in [(Loader::Grub, false), (Loader::SystemdBoot, false), (Loader::SystemdBoot, true)] {
            let esp = Layout::of(loader, boot_partition).esp;
            let dir = scratch(&format!("reads-{loader:?}-{boot_partition}"));
            let (listed, wanted) = match loader {
                Loader::Grub => {
                    let files = files("Example", true, true, &["vmlinuz-linux".to_string()]);
                    (files.clone(), files)
                }
                Loader::SystemdBoot => {
                    (vec![PROGRAM_SIGNED.to_string()], systemd_boot_files(&on_systemd_boot(&dir, esp, OURS), esp).unwrap())
                }
            };
            let argv = verify_argv(esp, &wanted);
            let hidden: Vec<&String> = wanted.iter().filter(|f| !sbctl_reads(&argv, &listed, f)).collect();
            assert!(hidden.is_empty(), "{loader:?} {boot_partition}: sbctl cannot read {hidden:?} with {argv:?}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn on_systemd_boot_secure_boot_needs_no_tpm() {
        let none: &[String] = &[];
        assert_eq!(decide(State::SetupMode, Loader::SystemdBoot, false, true, false, false, none), Decision::SetUp);
        assert_eq!(decide(State::SetupMode, Loader::SystemdBoot, true, true, false, false, none), Decision::SetUp);
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, false, true, false, false, none),
            no("your computer doesn't have TPM 2.0, which GRUB needs for Secure Boot")
        );
        // every other reason holds as on GRUB, whatever the TPM: only the all-clear rows set it up
        for bits in 0..32u8 {
            let (tpm, sbctl, keys, others, configured) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0, bits & 16 != 0);
            let o: Vec<String> = if others { vec!["x".into()] } else { vec![] };
            for state in [State::On, State::Off, State::SetupMode, State::Absent, State::Unknown] {
                let want = state == State::SetupMode && sbctl && !keys && !configured && !others;
                let got = decide(state, Loader::SystemdBoot, tpm, sbctl, keys, configured, &o);
                assert_eq!(got == Decision::SetUp, want, "{bits} {state:?}");
                assert!(!matches!(&got, Decision::Not(why) if why.contains("TPM")), "{got:?}");
            }
        }
    }

    /// What a start on systemd-boot may start: its program, the fallback copy when it is a systemd-boot, the signed copy that bootctl puts
    /// there next, every image of the menu, and memtest when it is there.
    #[test]
    fn what_a_start_on_systemd_boot_may_start_is_all_named_and_nothing_else() {
        for esp in ["/boot", "/efi"] {
            let images = ["/boot/EFI/Linux/example-linux-lts.efi", "/boot/EFI/Linux/example-linux.efi", "/boot/snapshots/3/linux.efi"];
            let (program, fallback) = (format!("{esp}/EFI/systemd/systemd-bootx64.efi"), format!("{esp}/EFI/BOOT/BOOTX64.EFI"));
            let signed = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed";
            let dir = scratch(&format!("starts{}", esp.replace('/', "-")));
            let root = on_systemd_boot(&dir, esp, OURS);
            let mut want = vec![program.as_str(), &fallback, signed];
            want.extend(images);
            want.push("/boot/memtest86+/memtest86x64.efi");
            assert_eq!(systemd_boot_files(&root, esp).unwrap(), want);
            // the fallback copy of Windows (an EFI partition kept as it is) is not one of ours, nor is a cut one, nor none
            for other in [&b"MZ Windows Boot Manager"[..], b"", &OURS[..20]] {
                std::fs::write(format!("{root}{fallback}"), other).unwrap();
                want.retain(|f| *f != fallback);
                assert_eq!(systemd_boot_files(&root, esp).unwrap(), want);
            }
            std::fs::remove_file(format!("{root}{fallback}")).unwrap();
            // no memtest
            std::fs::remove_file(format!("{root}{MEMTEST}")).unwrap();
            assert_eq!(systemd_boot_files(&root, esp).unwrap(), want[..want.len() - 1]);
            // the signed copy is named though it is not there: sbctl then finds it not signed. Without the program nothing starts
            assert!(!Path::new(&format!("{root}{signed}")).exists());
            std::fs::remove_file(format!("{root}{program}")).unwrap();
            assert_eq!(systemd_boot_files(&root, esp), Err(format!("systemd-boot isn't on the EFI partition ({program} is missing)")));
            // no main image: they cannot be read, whatever else is there
            for main in &images[..2] {
                std::fs::remove_file(format!("{root}{main}")).unwrap();
            }
            assert_eq!(systemd_boot_files(&root, esp), Err("there's no unified kernel image in /boot/EFI/Linux".to_string()));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// One signature on systemd-boot, from / to /: nothing that lies on /boot or on the EFI partition is read to be signed.
    #[test]
    fn systemd_boots_program_is_signed_from_the_system_to_the_system() {
        let argv = sign_systemd_boot();
        assert_eq!(
            argv.join(" "),
            "sbctl sign -s -o /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed /usr/lib/systemd/boot/efi/systemd-bootx64.efi"
        );
    }

    #[test]
    fn the_marker_says_the_loader_and_where_the_efi_partition_is() {
        for (loader, esp) in [(Loader::Grub, "/boot/efi"), (Loader::SystemdBoot, "/boot"), (Loader::SystemdBoot, "/efi")] {
            assert_eq!(read_marker(&marker_text(loader, esp)), Some((loader, esp.to_string())), "{loader:?} {esp}");
        }
        assert_eq!(marker_text(Loader::Grub, "/boot/efi"), "", "GRUB's is empty, as it always was");
        assert_eq!(marker_text(Loader::SystemdBoot, "/efi"), "loader=systemd-boot\nesp=/efi\n");
        assert_eq!(read_marker("\n"), Some((Loader::Grub, "/boot/efi".to_string())));
        assert_eq!(read_marker("esp=/boot\n\nloader=systemd-boot"), Some((Loader::SystemdBoot, "/boot".to_string())), "in any order");
        for bad in [
            "loader=systemd-boot\n",
            "esp=/boot\n",
            "loader=grub\nesp=/boot/efi\n",
            "loader=systemd-boot\nesp=boot\n",
            "loader=systemd-boot\nesp=/boot/../etc\n",
            "loader=systemd-boot\nesp=\n",
            "loader=systemd-boot\nesp=/boot\nkeys=/tmp\n",
            "loader systemd-boot\nesp /boot\n",
        ] {
            assert_eq!(read_marker(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn every_efi_program_under_a_folder_at_any_depth() {
        let dir = scratch("programs");
        let root = dir.to_string_lossy().into_owned();
        for f in ["boot/EFI/Linux/b.efi", "boot/EFI/Linux/A.EFI", "boot/EFI/Linux/notes.txt", "boot/snapshots/3/linux.efi", "boot/x.efi"] {
            std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), "MZ").unwrap();
        }
        std::fs::create_dir_all(dir.join("boot/snapshots/4.efi")).unwrap();
        assert_eq!(efi_programs(&root, "/boot/EFI/Linux"), ["/boot/EFI/Linux/A.EFI", "/boot/EFI/Linux/b.efi"]);
        assert_eq!(efi_programs(&root, "/boot/snapshots"), ["/boot/snapshots/3/linux.efi"], "a folder is never one");
        assert!(efi_programs(&root, "/boot/nowhere").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
