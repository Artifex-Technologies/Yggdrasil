//! Secure Boot for an OS that asks for it (`secure_boot = yes` in its installer integration file; YGG-296 on GRUB, YGG-455 on
//! systemd-boot): what the install does to set it up: its own keys (sbctl), everything the firmware starts signed (on GRUB a
//! GRUB built for it, the kernels and memtest; on systemd-boot its program, the unified kernel images and memtest), and the
//! keys enrolled at the new system's first start.
//!
//! Secure Boot's state itself (UEFI's `SecureBoot` and `SetupMode` variables) is `yggdrasil_conf::secure_boot::state`, read from
//! `Host::efi` + `/efivars` here and in install.rs.
//!
//! What is decided from what was read (`decide`), the files to sign (`files`, `systemd_boot_files`), the marker's text
//! (`marker_text`, `read_marker`), what sbctl said (`unsigned`) and the enrollment's command line (`enroll_argv`) are pure
//! functions. `tpm2` reads the kernel's list of TPMs, `other_loaders` the EFI partition's folders, `efi_programs` a folder's EFI
//! programs and `enroll_main` the new system's files and runs sbctl. The install's steps that use them are in install.rs; the
//! first start's enrollment is `enroll_main` below.

use std::path::Path;

use yggdrasil_conf::secure_boot::{state, State};

use crate::conf::Loader;
use crate::systemd_boot::{CMDLINE, ON_ESP, PROGRAM, PROGRAM_SIGNED, SNAPSHOT_UKIS, UKIS};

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
/// Where sbctl keeps its keys (its own check for "installed" is the first one), and where older sbctl versions did. The folder
/// above them, /var/lib/sbctl, is no sign of keys: sbctl's package hook makes it, with empty lists, in every image that has it.
pub const KEYS_DIRS: [&str; 2] = ["/var/lib/sbctl/keys", "/usr/share/secureboot/keys"];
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
/// loaders, which may stop starting once Secure Boot checks them (nothing of theirs is signed with our keys).
pub fn other_loaders(esp_efi: &Path, ours: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(esp_efi) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let n = n.to_ascii_lowercase();
            n != "boot" && n != "microsoft" && n != ours.to_ascii_lowercase()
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

/// Whether Secure Boot is set up, from what the install found (all of it read once, at the start of step 7, before the boot
/// loader is installed: GRUB's options depend on this), for an OS that asked for it. A TPM 2.0 is needed on GRUB only: its
/// `tpm` module is what verifies the files GRUB loads (`GRUB_OPTIONS`). On systemd-boot the firmware itself checks each
/// unified kernel image's file, with the kernel, start-up image and command line inside it (not what the image's stub takes from
/// outside it, which is the OS's choice of stub in its presets).
pub fn decide(
    state: State,
    loader: Loader,
    tpm2: bool,
    sbctl_present: bool,
    keys_in_image: bool,
    sbctl_configured: bool,
    others: &[String],
) -> Decision {
    let not = |why: &str| Decision::Not(why.to_string());
    match state {
        State::SetupMode => {}
        State::On | State::Off => {
            return Decision::Not(format!(
                "the firmware is not in setup mode ({}); clear its Secure Boot keys before installing to have it set up",
                state.words().to_lowercase()
            ))
        }
        State::Absent => return not("this computer's firmware has no Secure Boot"),
        State::Unknown => return not("Secure Boot's state could not be read"),
    }
    if loader == Loader::Grub && !tpm2 {
        return not("this computer has no TPM 2.0, which GRUB needs under Secure Boot");
    }
    if !sbctl_present {
        return not("the system has no sbctl to make and use the keys");
    }
    if keys_in_image {
        return Decision::Refused("Secure Boot keys came with the system image: they are never reused".to_string());
    }
    if sbctl_configured {
        return Decision::Refused("the system image configures sbctl itself".to_string());
    }
    if !others.is_empty() {
        return Decision::Not(format!(
            "another system's boot loader is on the EFI partition ({}) and may stop starting unless Microsoft signed it",
            others.join(", ")
        ));
    }
    Decision::SetUp
}

/// GRUB's boot files to sign, as paths inside the new system, in the order they are signed (each with `sbctl sign -s`,
/// `Signing::saved`): GRUB's own file (`loader_id`'s folder on the EFI partition), the fallback copy when one was written,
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

/// One `sbctl sign` of the install's: the file, the signed copy's path when it is not the file itself (`-o`), and whether
/// sbctl keeps it in its list of signed files (`-s`), whose every file `sbctl sign-all` signs again (sbctl's package hook runs
/// it after a package changed a boot file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signing {
    pub file: String,
    pub output: Option<String>,
    pub save: bool,
}

impl Signing {
    /// Signed where it is and kept in sbctl's list.
    pub fn saved(file: String) -> Signing {
        Signing { file, output: None, save: true }
    }

    /// `sbctl sign [-s] [-o OUTPUT] FILE`.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = vec!["sbctl".to_string(), "sign".into()];
        if self.save {
            argv.push("-s".into());
        }
        if let Some(output) = &self.output {
            argv.extend(["-o".to_string(), output.clone()]);
        }
        argv.push(self.file.clone());
        argv
    }

    /// The file that is signed afterwards: the one `sbctl verify` checks.
    pub fn signed(&self) -> &str {
        self.output.as_deref().unwrap_or(&self.file)
    }
}

/// systemd-boot's boot files to sign, as paths inside the new system, in the order they are signed (`esp`: where the EFI
/// partition is mounted, install.rs `Layout`):
/// - systemd-boot's program on the EFI partition, and the fallback copy when one was written, each kept in sbctl's list;
/// - the new system's own program, signed to `PROGRAM_SIGNED` and kept in the list: bootctl copies that file whenever it is
///   there (bootctl(1), "SIGNED .EFI FILES"), so `systemd-boot-update.service` puts a signed program on the EFI partition
///   after systemd was updated (sbctl's package hook signs the new one to it first);
/// - the unified kernel images (`ukis`, names in `UKIS`), not kept in the list: mkinitcpio's sbctl hook signs every image it
///   builds, and a listed one that its kernel's removal deletes would make every later `sbctl sign-all` fail;
/// - memtest when it is there, kept in the list.
///
/// Never a /boot/vmlinuz-*: a signed kernel would start with any start-up image and command line. Never anything of Windows'
/// or of another system's. Never bootctl's backup of the program its update replaced (EFI/systemd/systemd-boot-fallbackx64.efi):
/// it is not there yet, and nothing starts it (docs/INSTALLER.md, "Secure Boot").
pub fn systemd_boot_files(esp: &str, fallback: bool, memtest: bool, ukis: &[String]) -> Vec<Signing> {
    let mut list = vec![Signing::saved(format!("{esp}/{ON_ESP}"))];
    if fallback {
        list.push(Signing::saved(format!("{esp}/EFI/BOOT/BOOTX64.EFI")));
    }
    list.push(Signing { file: PROGRAM.to_string(), output: Some(PROGRAM_SIGNED.to_string()), save: true });
    let mut ukis: Vec<&String> = ukis.iter().collect();
    ukis.sort();
    list.extend(ukis.into_iter().map(|u| Signing { file: format!("{UKIS}/{u}"), output: None, save: false }));
    if memtest {
        list.push(Signing::saved(MEMTEST.to_string()));
    }
    list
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
/// 0 for unsigned files and prints nothing for a file that is not a program, so only what parses counts.
pub fn unsigned(json: &str, wanted: &[String]) -> Result<Vec<String>, String> {
    let Ok(parsed) = crate::pyjson::loads(json.trim(), 8) else {
        return Err("sbctl verify did not print JSON".to_string());
    };
    let Some(list) = parsed.as_list() else {
        return Err("sbctl verify did not print a list".to_string());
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
/// than the input) and the one `sbctl verify` checks. None when the list is not that shape, is empty, or an entry has no output.
pub fn signed_outputs(text: &str) -> Option<Vec<String>> {
    let parsed = crate::pyjson::loads(text, 8).ok()?;
    let list = parsed.as_dict().filter(|d| !d.is_empty())?;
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
/// partition sbctl is told of; an empty one (GRUB's) on a system with `CMDLINE` (one on systemd-boot) stops it. On systemd-boot
/// every unified kernel image the menu may start is checked too, besides sbctl's list: the main ones (`UKIS`, signed without
/// -s; none there stops it) and an OS's snapshot entries' (`SNAPSHOT_UKIS`). Says INFO or WARN lines; exit code 0 enrolled or
/// nothing to do, 1 not enrolled.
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
    let Some(mut wanted) = std::fs::read_to_string(format!("{root}{FILES_DB}")).ok().and_then(|t| signed_outputs(&t)) else {
        return warn(sys, "sbctl's list of signed files is missing or not as sbctl writes it");
    };
    // systemd-boot starts every image in these folders, and none of them is in sbctl's list; the system started from one of the
    // main ones, so none there means they cannot be read (a boot partition not mounted, say), and nothing is checked blind
    if loader == Loader::SystemdBoot {
        let main = efi_programs(root, UKIS);
        if main.is_empty() {
            return warn(sys, &format!("no unified kernel image is in {UKIS}"));
        }
        for file in main.into_iter().chain(efi_programs(root, SNAPSHOT_UKIS)) {
            if !wanted.contains(&file) {
                wanted.push(file);
            }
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
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn no(why: &str) -> Decision {
        Decision::Not(why.to_string())
    }

    #[test]
    fn secure_boot_is_set_up_only_from_setup_mode_with_everything_in_place() {
        let none: &[String] = &[];
        assert_eq!(decide(State::SetupMode, Loader::Grub, true, true, false, false, none), Decision::SetUp);
        // on and off: the keys cannot be enrolled, and the way to have it set up is said
        for state in [State::On, State::Off] {
            let Decision::Not(why) = decide(state, Loader::Grub, true, true, false, false, none) else { panic!("{state:?}") };
            assert!(why.starts_with("the firmware is not in setup mode ("), "{why}");
            assert!(why.ends_with("clear its Secure Boot keys before installing to have it set up"), "{why}");
        }
        // no Secure Boot at all, or a state that could not be read: no advice about clearing keys
        assert_eq!(decide(State::Absent, Loader::Grub, true, true, false, false, none), no("this computer's firmware has no Secure Boot"));
        assert_eq!(decide(State::Unknown, Loader::Grub, true, true, false, false, none), no("Secure Boot's state could not be read"));
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, false, true, false, false, none),
            no("this computer has no TPM 2.0, which GRUB needs under Secure Boot")
        );
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, true, false, false, false, none),
            no("the system has no sbctl to make and use the keys")
        );
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, true, true, true, false, none),
            Decision::Refused("Secure Boot keys came with the system image: they are never reused".into())
        );
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, true, true, false, false, &["Fedora".to_string(), "systemd".to_string()]),
            no("another system's boot loader is on the EFI partition (Fedora, systemd) and may stop starting unless Microsoft signed it")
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
        for bad in [
            "",
            "{}",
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
            assert!(unsigned(broken, &wanted).is_err(), "{broken:?}");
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

    /// Every file the check asks about can be read by sbctl, on every layout: the install's (`files`, `systemd_boot_files`) and,
    /// at the first start, a snapshot entry's image. With a boot partition the unified kernel images are on /boot, outside the
    /// EFI partition at /efi and outside sbctl's list (signed without -s), so with the sandbox on they were never found signed
    /// and Secure Boot was never set up there (YGG-483).
    #[test]
    fn sbctl_can_read_every_file_the_check_names_on_every_layout() {
        use crate::install::Layout;
        let ukis = ["example-linux.efi".to_string(), "example-linux-lts.efi".to_string()];
        for (loader, boot_partition) in [(Loader::Grub, false), (Loader::SystemdBoot, false), (Loader::SystemdBoot, true)] {
            let esp = Layout::of(loader, boot_partition).esp;
            let signings: Vec<Signing> = match loader {
                Loader::Grub => files("Example", true, true, &["vmlinuz-linux".to_string()]).into_iter().map(Signing::saved).collect(),
                Loader::SystemdBoot => systemd_boot_files(esp, true, true, &ukis),
            };
            let listed: Vec<String> = signings.iter().filter(|s| s.save).map(|s| s.signed().to_string()).collect();
            let mut wanted: Vec<String> = signings.iter().map(|s| s.signed().to_string()).collect();
            if loader == Loader::SystemdBoot {
                wanted.push(format!("{SNAPSHOT_UKIS}/1/linux.efi"));
            }
            let argv = verify_argv(esp, &wanted);
            let hidden: Vec<&String> = wanted.iter().filter(|f| !sbctl_reads(&argv, &listed, f)).collect();
            assert!(hidden.is_empty(), "{loader:?} {boot_partition}: sbctl cannot read {hidden:?} with {argv:?}");
        }
    }

    #[test]
    fn on_systemd_boot_secure_boot_needs_no_tpm() {
        let none: &[String] = &[];
        assert_eq!(decide(State::SetupMode, Loader::SystemdBoot, false, true, false, false, none), Decision::SetUp);
        assert_eq!(decide(State::SetupMode, Loader::SystemdBoot, true, true, false, false, none), Decision::SetUp);
        assert_eq!(
            decide(State::SetupMode, Loader::Grub, false, true, false, false, none),
            no("this computer has no TPM 2.0, which GRUB needs under Secure Boot")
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

    fn argvs(list: &[Signing]) -> Vec<String> {
        list.iter().map(|s| s.argv().join(" ")).collect()
    }

    #[test]
    fn systemd_boots_files_are_its_program_the_unified_kernel_images_and_memtest_never_a_kernel() {
        let ukis = ["example-linux.efi".to_string(), "example-linux-lts.efi".to_string()];
        // an EFI partition made now, which is /boot: the fallback copy too, and memtest
        let erased = systemd_boot_files("/boot", true, true, &ukis);
        assert_eq!(
            argvs(&erased),
            [
                "sbctl sign -s /boot/EFI/systemd/systemd-bootx64.efi",
                "sbctl sign -s /boot/EFI/BOOT/BOOTX64.EFI",
                "sbctl sign -s -o /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed /usr/lib/systemd/boot/efi/systemd-bootx64.efi",
                "sbctl sign /boot/EFI/Linux/example-linux-lts.efi",
                "sbctl sign /boot/EFI/Linux/example-linux.efi",
                "sbctl sign -s /boot/memtest86+/memtest86x64.efi",
            ]
        );
        // what sbctl verify checks: each signed file, the program's signed copy rather than the program
        let checked: Vec<&str> = erased.iter().map(Signing::signed).collect();
        assert_eq!(
            checked,
            [
                "/boot/EFI/systemd/systemd-bootx64.efi",
                "/boot/EFI/BOOT/BOOTX64.EFI",
                "/usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed",
                "/boot/EFI/Linux/example-linux-lts.efi",
                "/boot/EFI/Linux/example-linux.efi",
                "/boot/memtest86+/memtest86x64.efi",
            ]
        );
        // an EFI partition kept as it is (Windows'), at /efi beside a boot partition: no fallback copy, no memtest
        let kept = systemd_boot_files("/efi", false, false, &ukis[..1]);
        assert_eq!(
            argvs(&kept),
            [
                "sbctl sign -s /efi/EFI/systemd/systemd-bootx64.efi",
                "sbctl sign -s -o /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed /usr/lib/systemd/boot/efi/systemd-bootx64.efi",
                "sbctl sign /boot/EFI/Linux/example-linux.efi",
            ]
        );
        // an EFI partition made now beside a boot partition, with memtest
        let both = systemd_boot_files("/efi", true, true, &ukis);
        assert_eq!(both[1].argv().join(" "), "sbctl sign -s /efi/EFI/BOOT/BOOTX64.EFI");
        assert_eq!(both.last().unwrap().argv().join(" "), "sbctl sign -s /boot/memtest86+/memtest86x64.efi");
        for list in [&erased, &kept, &both, &systemd_boot_files("/boot", false, false, &[])] {
            assert_eq!(list.iter().filter(|s| s.output.is_some()).count(), 1, "one -o: the program's signed copy");
            for s in list.iter() {
                assert!(!s.file.contains("vmlinuz") && !s.signed().contains("vmlinuz"), "{s:?}");
                assert!(!s.file.contains("Microsoft") && !s.file.contains("fwupd"), "{s:?}");
                // the images are signed without -s, everything else with it
                assert_eq!(s.save, !s.file.starts_with("/boot/EFI/Linux/"), "{s:?}");
            }
        }
        // GRUB's are each signed where they are and kept in sbctl's list, as `files` gives them
        assert_eq!(Signing::saved("/boot/vmlinuz-linux".into()).argv(), ["sbctl", "sign", "-s", "/boot/vmlinuz-linux"]);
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
