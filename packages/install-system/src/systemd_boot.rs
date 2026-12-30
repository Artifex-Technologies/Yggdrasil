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
                "the kernel options hold {word}, a word of the live medium's: the installed system would look for the medium at every start"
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
            .map(|name| format!("{name} (default): its settings could not be read"))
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
            "the new system's start-up images would not open the encrypted disk, which needs the systemd and sd-encrypt hooks (its /etc/mkinitcpio.conf, the drop-ins in /etc/mkinitcpio.conf.d and its presets choose them): {}",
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
        let none = "the system's start-up presets make no unified kernel image";
        if names.is_empty() {
            return stop(format!("{none}: /etc/mkinitcpio.d has none"));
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
                _ => return stop(format!("{none}: {name} has no default_uki at {folder}<kernel>.efi")),
            };
            if let Some(image) = image {
                let parent = py::dirname(&image);
                if !py::isdir(&self.t(&parent)) {
                    return stop(format!("the start-up preset {name} puts its image in {parent}, which is not there"));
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
            Some((name, uki)) => stop(format!("the start-up preset {name} made no unified kernel image at {uki}")),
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
    /// `sort-key` that starts with `<id>-snapshot-`, docs/CONTRACTS.md) with the files under snapshots/ they name; another
    /// system's files stay, its snapshot entries too. Then systemd-boot's program as bootctl would copy it (`source`; a
    /// temporary file, flushed to the disk, then renamed) and the Boot Loader Specification's marker (loader/entries.srel).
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
        let entries = format!("{esp}/loader/entries");
        let mut names = py::listdir(&entries).unwrap_or_default();
        names.sort();
        for n in names.into_iter().filter(|n| n.starts_with("snapshot-") && n.ends_with(".conf")) {
            let text = std::fs::read_to_string(format!("{entries}/{n}")).unwrap_or_default();
            if !entry_values(&text, "sort-key").any(|k| k.starts_with(&format!("{id}-snapshot-"))) {
                continue;
            }
            py::remove(&format!("{entries}/{n}"))?;
            gone.push(format!("loader/entries/{n}"));
            for file in entry_values(&text, "uki").filter_map(snapshot_file) {
                let path = format!("{esp}/{file}");
                if py::isfile(&path) {
                    py::remove(&path)?;
                    gone.push(file.to_string());
                    // its folder (snapshots/N) once empty
                    let _ = std::fs::remove_dir(py::dirname(&path));
                }
            }
        }
        let _ = std::fs::remove_dir(format!("{esp}/snapshots"));
        if !gone.is_empty() {
            let name = self.os.name.clone();
            self.say(
                "INFO",
                &format!("an earlier {name} install's start-up files are removed from the EFI partition: {}", gone.join(", ")),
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
            return stop(format!("systemd-boot is not on the EFI partition: {ON_ESP} is missing there, or is not the new system's"));
        }
        let id = self.os.id.clone();
        let conf = format!("{esp}/loader/loader.conf");
        let before = format!("{conf}.before-{id}");
        if kept && py::exists(&conf) && !py::exists(&before) {
            std::fs::copy(&conf, &before).map_err(|e| py::oserror(&e, &before))?;
            self.say(
                "INFO",
                &format!("the EFI partition's loader.conf is replaced; the one it had is kept as loader/loader.conf.before-{id}"),
            )?;
        }
        write_synced(&conf, format!("timeout 2\neditor no\ndefault {id}-*.efi\n").as_bytes())?;
        let r = self.inside(&strings(&["systemctl", "enable", UPDATE_UNIT]), None, false)?;
        if r.code != 0 {
            self.say("WARN", &format!("{UPDATE_UNIT} could not be enabled: systemd-boot is not updated with systemd until it is"))?;
        }
        Ok(())
    }
}

/// The kernel version a UKI says it was made for (its `.uname` section), read from the file's headers and that section only.
/// None for a file that is no UKI or does not say.
pub(crate) fn uname_of(path: &std::path::Path) -> Option<String> {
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
    use super::{entry_values, preset_value, snapshot_file};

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
}
