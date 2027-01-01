//! systemd-boot (YGG-443): an OS whose integration file says `boot_loader = systemd-boot` starts through systemd-boot and
//! unified kernel images (UKIs: kernel, start-up image and command line in one EFI program) that mkinitcpio builds from the
//! OS's own presets, or that the OS's own hook after mkinitcpio's image makes, for presets that name none. $BOOT is /boot: the
//! EFI partition itself, or a boot partition (XBOOTLDR) with the EFI partition at /efi (install.rs, `Layout`). What the
//! installer does for it, beside what every install does:
//!
//! - step 1, for an encrypted disk: the medium's start-up images must be built with systemd (`medium_builds_with_systemd`);
//! - step 3, for an encrypted disk: the password's key slot has cryptsetup's own threads and memory (GRUB's limits are for
//!   GRUB), and the install key's slot opens the disk until the end of step 9 (install.rs, `encrypt`);
//! - step 6: the command line every image carries, /etc/kernel/cmdline (`kernel_cmdline`), before anything can build an
//!   image (the OS's clean-up may), so that no image is ever made with the live medium's own line; for an encrypted disk
//!   /etc/crypttab's line for it, which sd-encrypt copies into every image, and no key file (install.rs, `encryption_setup`);
//! - step 7, before the images: the presets must make a UKI where loader.conf's default finds it (`uki_presets`); for an
//!   encrypted disk every image they build must have the systemd and sd-encrypt hooks (`images_open_the_disk`); on an EFI
//!   partition made or formatted now, `bootctl install` (`bootctl`), the check of the program it put there, the menu's settings
//!   and systemd-boot's update unit (`loader_settings`);
//! - step 7, after them: every preset has its UKI (`ukis_made`);
//! - step 9, after the Install click: on an EFI partition kept as it is (Windows', or another system's), what an earlier
//!   install of the same OS left there goes, systemd-boot's program is copied there by hand (`kept_esp`: bootctl would also
//!   replace the firmware's fallback copy, which is the other system's) and `loader_settings` follows. Nothing there changes
//!   before the click, as another system may start from it. Then the firmware's boot entry (install.rs, `boot_entry`). There
//!   is no GRUB menu to write, and Windows needs no entry of ours: systemd-boot lists Windows' boot manager by itself;
//! - step 9, for an OS that asks for Secure Boot on a computer that allows it (secure_boot.rs): the new system's program signed
//!   to `PROGRAM_SIGNED` (which bootctl copies from then on), and that copy put on the EFI partition over the program and its
//!   fallback copy (`signed_program`). Nothing that lies on /boot or on the EFI partition is ever read to be signed. The
//!   images are the OS's own to build and to sign, and memtest too: its last checks do both once the keys are there, and
//!   after them everything a start may start must be found signed (install.rs, `secure_boot_check`). Nothing of it is checked
//!   by the firmware before the keys are enrolled, at the first start;
//! - the end of step 9, for an encrypted disk: the install key's slot is removed and the key forgotten, so the password's is
//!   the disk's only slot (install.rs, `remove_install_key`).

use std::io::Write;
use std::path::Path;

use crate::conf::Loader;
use crate::install::{stop, strings, write_bytes, Ctx};
use crate::py::{self, read_text, R};

/// The command line of every start-up image of the new system: mkinitcpio reads it, and /etc/cmdline.d/*.conf after it.
/// Only the installer writes it; whatever adds words later writes its own file in /etc/cmdline.d.
pub const CMDLINE: &str = "/etc/kernel/cmdline";
/// systemd-boot's program in the new system, as systemd installs it.
pub const PROGRAM: &str = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi";
/// Its signed copy (`sbctl sign -o`, under Secure Boot), which bootctl install and update copy instead whenever it is there
/// (bootctl(1), "SIGNED .EFI FILES").
pub const PROGRAM_SIGNED: &str = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed";
/// Its place on the EFI partition.
pub const ON_ESP: &str = "EFI/systemd/systemd-bootx64.efi";
/// The firmware's fallback copy there, which bootctl install writes too.
pub const FALLBACK: &str = "EFI/BOOT/BOOTX64.EFI";
/// The file the firmware's boot entry starts (efibootmgr -l).
pub const ENTRY_FILE: &str = "\\EFI\\systemd\\systemd-bootx64.efi";
/// The unit that puts a newer systemd-boot on the EFI partition at the start after systemd was updated.
pub const UPDATE_UNIT: &str = "systemd-boot-update.service";
/// Where the main unified kernel images are (`<id>-<kernel>.efi`: the OS's presets' `default_uki`, or its hook's), and where an
/// OS's snapshot entries keep theirs (docs/CONTRACTS.md, "systemd-boot installs").
pub const UKIS: &str = "/boot/EFI/Linux";
pub const SNAPSHOT_UKIS: &str = "/boot/snapshots";
/// What the name of a snapshot entry ends with, after .conf, while the OS keeps it out of the menu: from before the system
/// hibernates until it is back (docs/CONTRACTS.md, "systemd-boot installs").
const HIDDEN: &str = ".hibernated";

/// bash: `hooks FILE...` prints the hooks mkinitcpio takes from FILE..., read as one file as it reads mkinitcpio.conf and its
/// drop-ins (sourced, then a HOOKS string made a list: /usr/bin/mkinitcpio and `arrayize_config`), on one line. What the
/// files print while they are read, and what they set, stay in the function.
const HOOKS_OF: &str = r#"hooks() (
  unset HOOKS
  . /dev/stdin < <(cat -- "$@" 2>/dev/null) >/dev/null 2>&1
  [[ ${HOOKS@a} == *a* ]] || IFS=' ' read -r -a HOOKS <<<"$HOOKS"
  echo "${HOOKS[*]}"
)
"#;

/// bash, after `HOOKS_OF`: for each image every preset of the new system names (PRESETS), a line `<file>.preset TAB <image>
/// TAB <hooks>`, with the settings mkinitcpio builds that image with: the preset's own configuration file (`<image>_config`,
/// or `ALL_config`) alone, or else /etc/mkinitcpio.conf and then its drop-ins in /etc/mkinitcpio.conf.d, in mkinitcpio's
/// order (`find ... | sort -zVu`). `$1` is the new system's root: empty inside it (the tests' made-up computer, which has no
/// chroot, gives its folder).
const PRESET_HOOKS: &str = r#"r=$1
for preset in "$r"/etc/mkinitcpio.d/*.preset; do
  (
    . "$preset" >/dev/null 2>&1
    for p in "${PRESETS[@]}"; do
      c=${p}_config
      c=${!c:-$ALL_config}
      if [[ -n $c ]]; then
        files=("$r$c")
      else
        mapfile -d '' files < <(LC_ALL=C.UTF-8 find "$r/etc/mkinitcpio.conf.d" -maxdepth 1 -xtype f -name '*.conf' -printf '%f\0' 2>/dev/null | LC_ALL=C.UTF-8 sort -zVu)
        files=("$r/etc/mkinitcpio.conf" "${files[@]/#/$r/etc/mkinitcpio.conf.d/}")
      fi
      printf '%s\t%s\t%s\n' "${preset##*/}" "$p" "$(hooks "${files[@]}")"
    done
  )
done
"#;

impl Ctx<'_> {
    /// /etc/kernel/cmdline (one line, 0644): the OS's kernel options, where / is (its file system's UUID, or on an encrypted
    /// disk `root`, the mapper the start-up image opens it as from /etc/crypttab; and btrfs's @ subvolume) and `rw`. No
    /// rd.luks words: /etc/crypttab names the disk. A word of the live medium's (archiso..., copytoram, copytoram=...) stops
    /// the install: every start of the new system would look for the medium.
    pub(crate) fn kernel_cmdline(&mut self, root: &str, btrfs: bool, encrypted: bool) -> R<()> {
        let live = |w: &&String| w.starts_with("archiso") || *w == "copytoram" || w.starts_with("copytoram=");
        if let Some(word) = self.os.kernel_options.iter().find(live) {
            return stop(format!(
                "the kernel options contain {word}, which belongs to the installer. The installed system would look for the USB stick \
                 every time it starts"
            ));
        }
        let mut words = self.os.kernel_options.clone();
        words.push(if encrypted { format!("root={root}") } else { format!("root=UUID={}", self.uuid_of(root)?) });
        if btrfs {
            words.push("rootflags=subvol=@".into());
        }
        words.push("rw".into());
        let path = self.t(CMDLINE);
        py::makedirs(&py::dirname(&path))?;
        write_bytes(&path, format!("{}\n", words.join(" ")).as_bytes())?;
        py::chmod(&path, 0o644)
    }

    /// Step 1, an encrypted disk: whether the medium's mkinitcpio.conf (the live system's: the new system's is a copy of it)
    /// names the systemd hook, as mkinitcpio reads it (`HOOKS_OF`, run by bash). Not its drop-ins: the live medium's own build
    /// its image with busybox (archiso's), and the OS's clean-up removes them. Step 7 reads the new system's own settings
    /// (`images_open_the_disk`).
    pub(crate) fn medium_builds_with_systemd(&mut self) -> R<bool> {
        let conf = self.host.mkinitcpio_conf.clone();
        let r = self.run(&strings(&["bash", "-c", &format!("{HOOKS_OF}hooks \"$1\"\n"), "bash", &conf]), None, false)?;
        Ok(r.code == 0 && r.stdout.split_whitespace().any(|w| w == "systemd"))
    }

    /// Step 7, an encrypted disk, before the images (`presets`: the new system's, by name): every image the presets build has
    /// the systemd and sd-encrypt hooks, with which the image asks for the password (`PRESET_HOOKS`, run by bash inside the new
    /// system, where mkinitcpio reads them: the OS's drop-ins may decide by what they find there). The OS's clean-up and its
    /// drop-ins may have changed what step 1 read, and once the install key's slot is gone (step 9) an image without them
    /// could open the disk no more. A preset's default image whose settings could not be read counts as one without them.
    pub(crate) fn images_open_the_disk(&mut self, presets: &[String]) -> R<()> {
        let r = self.inside(&strings(&["bash", "-c", &format!("{HOOKS_OF}{PRESET_HOOKS}"), "bash", ""]), None, false)?;
        let read: Vec<Vec<&str>> = if r.code == 0 {
            r.stdout.lines().map(|l| l.splitn(3, '\t').collect::<Vec<_>>()).filter(|l| l.len() == 3).collect()
        } else {
            vec![]
        };
        let mut wrong: Vec<String> = presets
            .iter()
            .map(|p| format!("{p}.preset"))
            .filter(|name| !read.iter().any(|l| l[0] == name && l[1] == "default"))
            .map(|name| format!("{name} (default): couldn't read its settings"))
            .collect();
        for l in &read {
            let hooks: Vec<&str> = l[2].split_whitespace().collect();
            if !hooks.contains(&"systemd") || !hooks.contains(&"sd-encrypt") {
                wrong.push(format!("{} ({}): HOOKS=({})", l[0], l[1], l[2]));
            }
        }
        if wrong.is_empty() {
            return Ok(());
        }
        wrong.sort();
        stop(format!(
            "the new system's startup images wouldn't unlock the encrypted disk, which needs the systemd and sd-encrypt hooks (set in \
             its /etc/mkinitcpio.conf, the drop-ins in /etc/mkinitcpio.conf.d, and its presets): {}",
            wrong.join("; ")
        ))
    }

    /// Before the images are built: every preset of the new system (/etc/mkinitcpio.d/*.preset, which the OS's clean-up
    /// writes; the installer never does) makes a UKI at /boot/EFI/Linux/<id>-*.efi, where loader.conf's default finds it,
    /// or names only a start-up image, from which the OS's own hook after mkinitcpio's image makes the UKI
    /// <id>-<the preset's name>.efi there; and the folder of its start-up image is there (mkinitcpio refuses an image whose
    /// folder is missing). Each preset's name and UKI, for `ukis_made`.
    pub(crate) fn uki_presets(&mut self) -> R<Vec<(String, String)>> {
        let dir = self.t("/etc/mkinitcpio.d");
        let mut names: Vec<String> =
            py::listdir(&dir).unwrap_or_default().into_iter().filter(|n| n.len() > ".preset".len() && n.ends_with(".preset")).collect();
        names.sort();
        let none = "the system's startup presets don't create a unified kernel image";
        if names.is_empty() {
            return stop(format!("{none}: /etc/mkinitcpio.d doesn't have any"));
        }
        let folder = format!("{UKIS}/{}-", self.os.id);
        let mut ukis = vec![];
        for name in names {
            let text = read_text(&py::join(&dir, &name))?;
            let named = |u: &String| u.strip_prefix(&folder).and_then(|k| k.strip_suffix(".efi")).is_some_and(|k| !k.contains('/'));
            let image = preset_value(&text, "default_image");
            let uki = match preset_value(&text, "default_uki") {
                Some(uki) if named(&uki) => uki,
                None if image.is_some() => format!("{folder}{}.efi", &name[..name.len() - ".preset".len()]),
                _ => return stop(format!("{none}: {name} doesn't have a default_uki at {folder}<kernel>.efi")),
            };
            if let Some(image) = image {
                let parent = py::dirname(&image);
                if !py::isdir(&self.t(&parent)) {
                    return stop(format!("the startup preset {name} puts its image in {parent}, which doesn't exist"));
                }
            }
            ukis.push((name, uki));
        }
        Ok(ukis)
    }

    /// The start-up image of kernel BASE as its preset names it: the UKI, or on GRUB the initramfs.
    pub(crate) fn image_of(&self, base: &str) -> String {
        let preset = read_text(&self.t(&format!("/etc/mkinitcpio.d/{base}.preset"))).unwrap_or_default();
        match self.os.boot_loader {
            Loader::SystemdBoot => preset_value(&preset, "default_uki").unwrap_or_else(|| format!("{UKIS}/{}-{base}.efi", self.os.id)),
            Loader::Grub => preset_value(&preset, "default_image").unwrap_or_else(|| format!("/boot/initramfs-{base}.img")),
        }
    }

    /// Whether systemd-boot's program on the EFI partition is the new system's.
    pub(crate) fn loader_is_the_packages(&self) -> bool {
        let on_esp = std::fs::read(format!("{}/{ON_ESP}", self.t(self.layout.esp))).ok();
        on_esp.is_some() && on_esp == std::fs::read(self.t(self.source())).ok()
    }

    /// After the builds: every preset has its UKI. One whose PRESETS leaves out `default` builds none, and mkinitcpio still
    /// exits 0, as it does for one that names none on an OS without a hook that makes it: the new system would not be in the
    /// menu.
    pub(crate) fn ukis_made(&self, ukis: &[(String, String)]) -> R<()> {
        match ukis.iter().find(|(_, uki)| !py::isfile(&self.t(uki))) {
            Some((name, uki)) => stop(format!("the startup preset {name} didn't create a unified kernel image at {uki}")),
            None => Ok(()),
        }
    }

    /// The file the images of kernel BASE are built from, as its preset names it (`default_kver`, else `ALL_kver`): a copy the
    /// OS keeps in /boot, or on /, which is encrypted when the disk is. /boot/vmlinuz-BASE for a preset that names no file, or
    /// the package's own.
    pub(crate) fn kernel_copy(&self, base: &str) -> String {
        let preset = read_text(&self.t(&format!("/etc/mkinitcpio.d/{base}.preset"))).unwrap_or_default();
        preset_value(&preset, "default_kver")
            .or_else(|| preset_value(&preset, "ALL_kver"))
            .filter(|k| k.starts_with('/') && !k.starts_with("/usr/lib/modules/") && !k.split('/').any(|c| c == ".."))
            .unwrap_or_else(|| format!("/boot/vmlinuz-{base}"))
    }

    /// `bootctl install` for an EFI partition made or formatted now, before the images and not beside them: an OS's hook that
    /// makes the UKIs may ask the file system of /boot whether it is sound, which it cannot say while another program writes
    /// there. No firmware variable (the boot entry waits for the Install click), no random seed
    /// (systemd-boot-random-seed.service writes it at the first start) and no entry folder (UKIs need none). It also writes the
    /// firmware's fallback copy (EFI/BOOT/BOOTX64.EFI).
    pub(crate) fn bootctl(&mut self) -> R<()> {
        let mut argv = vec!["bootctl".to_string(), "install".into(), format!("--esp-path={}", self.layout.esp)];
        if let Some(boot) = self.layout.xbootldr {
            argv.push(format!("--boot-path={boot}"));
        }
        argv.extend(strings(&["--variables=no", "--random-seed=no", "--make-entry-directory=no"]));
        self.inside(&argv, None, true)?;
        Ok(())
    }

    /// What bootctl copies onto the EFI partition, so what systemd-boot's program there is to be: the new system's signed copy
    /// when it has one (`PROGRAM_SIGNED`), else the program itself (a path inside the new system).
    fn source(&self) -> &'static str {
        if py::isfile(&self.t(PROGRAM_SIGNED)) {
            PROGRAM_SIGNED
        } else {
            PROGRAM
        }
    }

    /// An EFI partition kept as it is, after the Install click. What an earlier install of this OS left on it goes, said in one
    /// INFO line: its UKIs (a newer one would sort first and start a / that is no longer there), and its snapshot entries (a
    /// `sort-key` that starts with `<id>-snapshot-`, docs/CONTRACTS.md) with the files under snapshots/ they name
    /// (`remove_snapshots`); another system's files stay, its snapshot entries too. Then systemd-boot's program as bootctl
    /// would copy it (`source`; a temporary file, flushed to the disk, then renamed) and the Boot Loader Specification's marker
    /// (loader/entries.srel).
    pub(crate) fn kept_esp(&mut self) -> R<()> {
        let source = self.source();
        let program = std::fs::read(self.t(source)).map_err(|e| py::oserror(&e, source))?;
        let esp = self.t(self.layout.esp);
        let id = self.os.id.clone();
        let mut gone = vec![];
        let mut names = py::listdir(&format!("{esp}/EFI/Linux")).unwrap_or_default();
        names.sort();
        for n in names.into_iter().filter(|n| n.starts_with(&format!("{id}-")) && n.ends_with(".efi")) {
            py::remove(&format!("{esp}/EFI/Linux/{n}"))?;
            gone.push(format!("EFI/Linux/{n}"));
        }
        gone.extend(remove_snapshots(&esp, &id)?);
        if !gone.is_empty() {
            let name = self.os.name.clone();
            self.say(
                "INFO",
                &format!("removing an earlier {name} installation's startup files from the EFI partition: {}", gone.join(", ")),
            )?;
        }
        write_synced(&format!("{esp}/{ON_ESP}"), &program)?;
        write_synced(&format!("{esp}/loader/entries.srel"), b"type1\n")
    }

    /// Under Secure Boot (step 9), once the new system's program is signed (`PROGRAM_SIGNED`): that copy in the program's place on the
    /// EFI partition, as bootctl puts it there at every later update, and in the fallback copy's when bootctl wrote one (`fallback`).
    pub(crate) fn signed_program(&self, fallback: bool) -> R<()> {
        let program = std::fs::read(self.t(PROGRAM_SIGNED)).map_err(|e| py::oserror(&e, PROGRAM_SIGNED))?;
        let esp = self.t(self.layout.esp);
        if fallback {
            write_synced(&format!("{esp}/{FALLBACK}"), &program)?;
        }
        write_synced(&format!("{esp}/{ON_ESP}"), &program)
    }

    /// After bootctl (step 7), or after `kept_esp` (step 9), and before Secure Boot's signatures (also step 9): systemd-boot's
    /// program on the EFI partition, the same as what bootctl copies (`source`: in a chroot bootctl may exit 0 having done
    /// nothing, or leave an older program); the menu's settings (loader/loader.conf: shown for 2 s, no editor, this OS's UKI
    /// first); and the unit that keeps the program up to date. On a kept EFI partition another system's loader.conf is kept
    /// once, as loader/loader.conf.before-<id>.
    pub(crate) fn loader_settings(&mut self, kept: bool) -> R<()> {
        let esp = self.t(self.layout.esp);
        if !self.loader_is_the_packages() {
            return stop(format!("systemd-boot isn't on the EFI partition ({ON_ESP} is missing or isn't the new system's)"));
        }
        let id = self.os.id.clone();
        let conf = format!("{esp}/loader/loader.conf");
        let before = format!("{conf}.before-{id}");
        if kept && py::exists(&conf) && !py::exists(&before) {
            std::fs::copy(&conf, &before).map_err(|e| py::oserror(&e, &before))?;
            self.say(
                "INFO",
                &format!("the EFI partition's loader.conf is replaced. The old one is kept as loader/loader.conf.before-{id}"),
            )?;
        }
        write_synced(&conf, format!("timeout 2\neditor no\ndefault {id}-*.efi\n").as_bytes())?;
        let r = self.inside(&strings(&["systemctl", "enable", UPDATE_UNIT]), None, false)?;
        if r.code != 0 {
            self.say("WARN", &format!("couldn't turn on {UPDATE_UNIT}. Until it's on, systemd-boot isn't updated along with systemd"))?;
        }
        Ok(())
    }
}

/// The kernel version a UKI says it was made for (its `.uname` section), read from the file's headers and that section only.
/// None for a file that is no UKI or does not say.
pub(crate) fn uname_of(path: &Path) -> Option<String> {
    use std::os::unix::fs::FileExt;
    let file = std::fs::File::open(path).ok()?;
    let mut head = vec![0; 4096];
    let n = file.read_at(&mut head, 0).ok()?;
    head.truncate(n);
    let u16_at = |at: usize| Some(usize::from(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?)));
    let u32_at = |at: usize| usize::try_from(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?)).ok();
    let pe = u32_at(0x3c)?;
    if head.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let (sections, table) = (u16_at(pe + 6)?, pe + 24 + u16_at(pe + 20)?);
    let at = (0..sections).map(|i| table + 40 * i).find(|at| head.get(*at..at + 8) == Some(b".uname\0\0".as_slice()))?;
    // the text's length, which the file pads to a whole block
    let mut text = vec![0; u32_at(at + 8)?.min(u32_at(at + 16)?).min(256)];
    file.read_exact_at(&mut text, u32_at(at + 20)? as u64).ok()?;
    let text = String::from_utf8(text).ok()?;
    Some(text.trim_end_matches(['\0', '\n']).to_string())
}

/// A preset's `key=value` (the last one, as bash leaves it), without its quotes; None when it has none or it is empty.
fn preset_value(text: &str, key: &str) -> Option<String> {
    let v = text.lines().filter_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=')).next_back()?;
    let v = match v.chars().next() {
        Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or(""),
        _ => v.split_whitespace().next().unwrap_or(""),
    };
    (!v.is_empty()).then(|| v.to_string())
}

/// The snapshot entries that an earlier install of the OS ID left on the EFI partition at ESP go, also those out of the menu
/// (`HIDDEN`), then the files under snapshots/ that they name. A file stays when an entry that stays names it too, and all of
/// them stay when an entry cannot be read. What is a link, or is reached through one, is none of the OS's. Returns what went,
/// as paths on the partition.
fn remove_snapshots(esp: &str, id: &str) -> R<Vec<String>> {
    let key = format!("{id}-snapshot-");
    let top = std::fs::canonicalize(esp).map_err(|e| py::oserror(&e, esp))?;
    let no_link = |path: &Path| std::fs::canonicalize(path).is_ok_and(|p| p == path);
    let listed = std::fs::read_dir(top.join("loader/entries"));
    let listed = listed.and_then(|dir| dir.map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>());
    let mut paths = listed.unwrap_or_default();
    paths.sort();
    let (mut gone, mut files, mut staying, mut all_read) = (vec![], vec![], vec![], true);
    for path in paths.into_iter().filter(|p| !p.is_dir()) {
        let Ok(text) = std::fs::read(&path) else {
            all_read = false;
            continue;
        };
        let text = String::from_utf8_lossy(&text);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let named = name.starts_with("snapshot-") && name.strip_suffix(HIDDEN).unwrap_or(&name).ends_with(".conf");
        let own = entry_values(&text, "sort-key").any(|k| k.starts_with(&key));
        if !own || !named || !no_link(&path) {
            // (under a hidden name the OS's own text is what a write that was cut short left: no entry)
            if !own || !name.starts_with('.') {
                staying.push(plain_paths(&text));
            }
            continue;
        }
        std::fs::remove_file(&path).map_err(|e| py::oserror(&e, &path.to_string_lossy()))?;
        gone.push(format!("loader/entries/{name}"));
        files.extend(entry_values(&text, "uki").filter_map(snapshot_file).map(str::to_string));
    }
    if !all_read {
        return Ok(gone);
    }
    for file in files {
        let path = top.join(&file);
        if !path.is_file() || !no_link(&path) || staying.iter().any(|text| text.contains(&plain_paths(&file))) {
            continue;
        }
        std::fs::remove_file(&path).map_err(|e| py::oserror(&e, &path.to_string_lossy()))?;
        // its folder (snapshots/N) once empty
        let _ = path.parent().map(std::fs::remove_dir);
        gone.push(file);
    }
    let _ = std::fs::remove_dir(top.join("snapshots"));
    Ok(gone)
}

/// TEXT with each path in it written in one way, to look for one: FAT finds a name in any case, and systemd-boot takes both
/// slashes, and several of them, for one.
fn plain_paths(text: &str) -> String {
    text.to_lowercase().split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".").collect::<Vec<_>>().join("/")
}

/// The values of a Boot Loader Specification entry's `key` lines (`key value`).
fn entry_values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    text.lines().filter_map(move |l| l.trim().split_once(char::is_whitespace).filter(|(k, _)| *k == key).map(|(_, v)| v.trim()))
}

/// A snapshot entry's file as a path on its partition under snapshots/ (an entry's paths start at the partition's top), or
/// None for anything else.
fn snapshot_file(path: &str) -> Option<&str> {
    let path = path.trim_start_matches('/');
    let plain = path.split('/').all(|c| !c.is_empty() && c != "." && c != "..");
    (plain && path.starts_with("snapshots/")).then_some(path)
}

/// A file written whole or not at all: a temporary file beside it, flushed to the disk, then renamed over it.
fn write_synced(path: &str, data: &[u8]) -> R<()> {
    py::makedirs(&py::dirname(path))?;
    let part = format!("{path}.part");
    let written = std::fs::File::create(&part).and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all()));
    written.and_then(|()| std::fs::rename(&part, path)).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        py::oserror(&e, path)
    })
}

#[cfg(test)]
mod tests {
    use super::{entry_values, preset_value, remove_snapshots, snapshot_file};
    use crate::conf::tempdir;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    fn put(esp: &Path, path: impl AsRef<Path>, text: &[u8]) {
        let path = esp.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// An entry as Labyrinth OS's keeper writes it.
    fn entry(id: &str, uki: &str) -> Vec<u8> {
        format!("title Older version: today (linux)\nsort-key {id}-snapshot-older\nversion 3\nuki {uki}\n").into_bytes()
    }

    #[test]
    fn a_preset_s_values_as_bash_leaves_them() {
        let preset = "PRESETS=('default')\n#default_uki=\"/boot/EFI/Linux/old.efi\"\ndefault_uki=\"/boot/EFI/Linux/a-linux.efi\"\n  \
                      default_image='/var/lib/a/boot/initramfs-linux.img' # its image\ndefault_options=\ndefault_uki=/boot/EFI/Linux/a-lts.efi\n";
        assert_eq!(preset_value(preset, "default_uki").as_deref(), Some("/boot/EFI/Linux/a-lts.efi"), "the last one");
        assert_eq!(preset_value(preset, "default_image").as_deref(), Some("/var/lib/a/boot/initramfs-linux.img"));
        assert_eq!(preset_value(preset, "default_options"), None, "empty");
        assert_eq!(preset_value(preset, "fallback_uki"), None);
        assert_eq!(preset_value("default_uki_x=/y\n", "default_uki"), None, "another key that starts the same");
    }

    #[test]
    fn a_snapshot_entry_s_lines_and_files() {
        let entry = "title Snapshot 7\nsort-key  labyrinth-snapshot-7\n  uki /snapshots/7/linux.efi\nukiX /x\nuki\n";
        assert_eq!(entry_values(entry, "sort-key").collect::<Vec<_>>(), ["labyrinth-snapshot-7"]);
        assert_eq!(entry_values(entry, "uki").collect::<Vec<_>>(), ["/snapshots/7/linux.efi"], "a key alone has no value");
        assert_eq!(snapshot_file("/snapshots/7/linux.efi"), Some("snapshots/7/linux.efi"));
        assert_eq!(snapshot_file("snapshots/7/linux.efi"), Some("snapshots/7/linux.efi"));
        for elsewhere in ["/EFI/Microsoft/Boot/bootmgfw.efi", "/snapshots/../EFI/BOOT/BOOTX64.EFI", "/snapshots//x.efi", "/snapshots"] {
            assert_eq!(snapshot_file(elsewhere), None, "{elsewhere}");
        }
    }

    /// Entries that a hibernation took out of the menu go like those in it, and both may be there for one version. Another
    /// system's stay, and so does what has only a similar name.
    #[test]
    fn entries_out_of_the_menu_go_with_their_images() {
        let d = tempdir::Dir::new();
        let esp = d.path();
        put(esp, "loader/entries/snapshot-3-linux.conf", &entry("example", "/snapshots/3-linux.efi"));
        put(esp, "loader/entries/snapshot-3-linux.conf.hibernated", &entry("example", "/snapshots/3-linux.efi"));
        put(esp, "loader/entries/snapshot-4-linux.conf.hibernated", &entry("example", "/snapshots/4/linux.efi"));
        let stay = [
            ("snapshot-5-linux.conf.hibernated", "otheros", "/snapshots/5-linux.efi"),
            ("snapshot-6-linux.conf.hibernated", "example-two", "/snapshots/6-linux.efi"),
            ("snapshot-7-linux.hibernated", "example", "/snapshots/7-linux.efi"),
            ("snapshot-8-linux.conf.hibernated.old", "example", "/snapshots/8-linux.efi"),
            ("my-snapshot-9.conf.hibernated", "example", "/snapshots/9-linux.efi"),
        ];
        for (name, id, uki) in stay {
            put(esp, format!("loader/entries/{name}"), &entry(id, uki));
            put(esp, &uki[1..], b"MZ");
        }
        for image in ["3-linux.efi", "4/linux.efi", "nobodys.efi"] {
            put(esp, format!("snapshots/{image}"), b"MZ");
        }
        assert_eq!(
            remove_snapshots(esp.to_str().unwrap(), "example").unwrap(),
            [
                "loader/entries/snapshot-3-linux.conf",
                "loader/entries/snapshot-3-linux.conf.hibernated",
                "loader/entries/snapshot-4-linux.conf.hibernated",
                "snapshots/3-linux.efi",
                "snapshots/4/linux.efi",
            ]
        );
        for (name, _, uki) in stay {
            assert!(esp.join("loader/entries").join(name).exists() && esp.join(&uki[1..]).exists(), "{name}");
        }
        assert!(esp.join("snapshots/nobodys.efi").exists(), "an image that no entry names");
        assert!(!esp.join("loader/entries/snapshot-4-linux.conf.hibernated").exists() && !esp.join("snapshots/4").exists());
    }

    /// A power cut while the keeper wrote an entry leaves that text under a hidden name, which no menu shows: it keeps none of the
    /// earlier install's images.
    #[test]
    fn a_write_that_was_cut_short_keeps_no_image() {
        let d = tempdir::Dir::new();
        let esp = d.path();
        put(esp, "loader/entries/snapshot-3-linux.conf", &entry("example", "/snapshots/3-linux.efi"));
        put(esp, "loader/entries/snapshot-3-linux.conf.hibernated", b"");
        put(esp, "loader/entries/.snapshot-3-linux.conf.hibernated.0a1b2c3d", &entry("example", "/snapshots/3-linux.efi"));
        put(esp, "snapshots/3-linux.efi", b"MZ");
        // another system's may be about to name its image
        put(esp, "loader/entries/snapshot-4-linux.conf", &entry("example", "/snapshots/4-linux.efi"));
        put(esp, "loader/entries/.snapshot-4-linux.conf.0a1b2c3d", &entry("otheros", "/snapshots/4-linux.efi"));
        put(esp, "snapshots/4-linux.efi", b"MZ");
        assert_eq!(
            remove_snapshots(esp.to_str().unwrap(), "example").unwrap(),
            ["loader/entries/snapshot-3-linux.conf", "loader/entries/snapshot-4-linux.conf", "snapshots/3-linux.efi"]
        );
        assert!(esp.join("snapshots/4-linux.efi").exists());
    }

    /// An image that an entry which stays names is kept, by whatever key and however that one writes the path.
    #[test]
    fn an_image_that_another_entry_names_stays() {
        for line in [
            "uki /snapshots/3-linux.efi",
            "efi \\SNAPSHOTS\\3-Linux.EFI",
            "initrd\t\"//snapshots/./3-linux.efi\"",
            "devicetree-overlay /a.dtbo /snapshots/3-linux.efi",
        ] {
            let d = tempdir::Dir::new();
            let esp = d.path();
            put(esp, "loader/entries/snapshot-3-linux.conf.hibernated", &entry("example", "/snapshots/3-linux.efi"));
            put(esp, "loader/entries/snapshot-4-linux.conf.hibernated", &entry("example", "/snapshots/4-linux.efi"));
            // (its title is no UTF-8, and neither is its name)
            put(esp, Path::new("loader/entries").join(OsStr::from_bytes(b"autre-\xe9.conf")), &[b"title \xe9\n", line.as_bytes()].concat());
            put(esp, "snapshots/3-linux.efi", b"MZ");
            put(esp, "snapshots/4-linux.efi", b"MZ");
            let gone = remove_snapshots(esp.to_str().unwrap(), "example").unwrap();
            assert_eq!(gone[2..], ["snapshots/4-linux.efi"], "{line}: {gone:?}");
            assert!(esp.join("snapshots/3-linux.efi").exists(), "{line}");
        }
    }

    #[test]
    fn names_with_odd_letters() {
        let d = tempdir::Dir::new();
        let esp = d.path();
        for name in ["3-linux é+~$(x) 'a'", "4-linux;*"] {
            put(esp, format!("loader/entries/snapshot-{name}.conf.hibernated"), &entry("example", &format!("/snapshots/{name}.efi")));
            put(esp, format!("snapshots/{name}.efi"), b"MZ");
        }
        // a name and a title that are no UTF-8: the sort-key says whose it is
        let odd = Path::new("loader/entries").join(OsStr::from_bytes(b"snapshot-5-\xe9.conf.hibernated"));
        put(esp, &odd, &[b"title \xe9\n".as_slice(), &entry("example", "/snapshots/5.efi")].concat());
        put(esp, "snapshots/5.efi", b"MZ");
        put(esp, "snapshots/4-linux;x.efi", b"MZ");
        // paths that lead out of snapshots/
        put(esp, "loader/entries/snapshot-6.conf.hibernated", &entry("example", "/snapshots/../EFI/BOOT/BOOTX64.EFI"));
        put(esp, "EFI/BOOT/BOOTX64.EFI", b"MZ");
        let gone = remove_snapshots(esp.to_str().unwrap(), "example").unwrap();
        assert_eq!(gone.len(), 7, "{gone:?}");
        assert_eq!(gone[4..], ["snapshots/3-linux é+~$(x) 'a'.efi", "snapshots/4-linux;*.efi", "snapshots/5.efi"]);
        assert!(!esp.join(odd).exists());
        assert!(esp.join("snapshots/4-linux;x.efi").exists() && esp.join("EFI/BOOT/BOOTX64.EFI").exists());
    }

    /// FAT has no links. Where there is one all the same, neither it nor what it leads to is taken for the earlier install's.
    #[test]
    fn nothing_goes_through_a_link() {
        use std::os::unix::fs::symlink;
        let d = tempdir::Dir::new();
        let (esp, elsewhere) = (d.path().join("esp"), d.path().join("elsewhere"));
        put(&elsewhere, "linux.efi", b"MZ");
        put(&elsewhere, "entry", &entry("example", "/snapshots/6-linux.efi"));
        put(&esp, "snapshots/6-linux.efi", b"MZ");
        symlink(&elsewhere, esp.join("snapshots/3")).unwrap();
        symlink(elsewhere.join("linux.efi"), esp.join("snapshots/4-linux.efi")).unwrap();
        put(&esp, "loader/entries/snapshot-3-linux.conf.hibernated", &entry("example", "/snapshots/3/linux.efi"));
        put(&esp, "loader/entries/snapshot-4-linux.conf.hibernated", &entry("example", "/snapshots/4-linux.efi"));
        symlink(elsewhere.join("entry"), esp.join("loader/entries/snapshot-6-linux.conf.hibernated")).unwrap();
        // (the partition itself may be reached through one)
        symlink(&esp, d.path().join("efi")).unwrap();
        put(&esp, "loader/entries/snapshot-7-linux.conf.hibernated", &entry("example", "/snapshots/7-linux.efi"));
        put(&esp, "snapshots/7-linux.efi", b"MZ");
        let gone = remove_snapshots(d.path().join("efi").to_str().unwrap(), "example").unwrap();
        let entries = [3, 4, 7].map(|n| format!("loader/entries/snapshot-{n}-linux.conf.hibernated"));
        assert_eq!(gone, [&entries[..], &["snapshots/7-linux.efi".to_string()]].concat());
        assert!(elsewhere.join("linux.efi").exists() && elsewhere.join("entry").exists());
        assert!(esp.join("snapshots/4-linux.efi").is_symlink() && esp.join("snapshots/6-linux.efi").exists());
        assert!(esp.join("loader/entries/snapshot-6-linux.conf.hibernated").is_symlink());
        // the entries' folder is one
        let linked = d.path().join("linked");
        put(&elsewhere, "entries/snapshot-3-linux.conf.hibernated", &entry("example", "/snapshots/3-linux.efi"));
        put(&linked, "snapshots/3-linux.efi", b"MZ");
        symlink(&elsewhere, linked.join("loader")).unwrap();
        assert!(remove_snapshots(linked.to_str().unwrap(), "example").unwrap().is_empty());
    }

    /// An entry that cannot be read may be anybody's and may name any image: it stays, and all the images do.
    #[test]
    fn beside_an_entry_that_cannot_be_read_the_images_stay() {
        let d = tempdir::Dir::new();
        let esp = d.path();
        put(esp, "loader/entries/snapshot-3-linux.conf.hibernated", &entry("example", "/snapshots/3-linux.efi"));
        put(esp, "snapshots/3-linux.efi", b"MZ");
        // (a folder is no entry; a link to nothing cannot be read by root either)
        std::fs::create_dir(esp.join("loader/entries/snapshot-4-linux.conf.hibernated")).unwrap();
        let unreadable = esp.join("loader/entries/snapshot-5-linux.conf.hibernated");
        std::os::unix::fs::symlink("nothing", &unreadable).unwrap();
        let esp_text = esp.to_str().unwrap();
        assert_eq!(remove_snapshots(esp_text, "example").unwrap(), ["loader/entries/snapshot-3-linux.conf.hibernated"]);
        assert!(unreadable.is_symlink() && esp.join("snapshots/3-linux.efi").exists());
        std::fs::remove_file(&unreadable).unwrap();
        put(esp, "loader/entries/snapshot-3-linux.conf.hibernated", &entry("example", "/snapshots/3-linux.efi"));
        assert_eq!(remove_snapshots(esp_text, "example").unwrap().len(), 2, "the folder alone keeps nothing");
        assert!(!esp.join("snapshots").exists(), "emptied");
        assert!(remove_snapshots(esp_text, "example").unwrap().is_empty(), "nothing left");
    }
}
