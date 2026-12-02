//! `--unattended`: an install with no one at the window, for timing and testing the install in a virtual machine only
//! (Labyrinth LAB-65). It takes the same plan the window sends (one JSON object, a whole plan) and gives it to the same
//! program path (`main_with`, as if it came on standard input); there is no second install path.
//!
//! It refuses (exit code 2, one `ERROR` line, nothing run) unless all of these hold, so a real computer cannot reach it by
//! accident:
//!
//! - the kernel command line has the word `yggdrasil.install=unattended` (typed at the boot menu, or given by the virtual
//!   machine's firmware);
//! - the firmware says it is a virtual machine (DMI's maker or product name: QEMU/KVM, VirtualBox, VMware, Hyper-V, Xen,
//!   Parallels, Bochs) and, where systemd-detect-virt is on the medium, it says so too;
//! - exactly one virtio drive has the serial `yggdrasil-plan` (QEMU's `-drive ...,if=virtio,serial=yggdrasil-plan`), and it
//!   holds the plan: JSON from its first byte, ended by the first zero byte or the drive's end, within its first MiB;
//! - the plan is a whole plan (no `"stage"`) and does not name that drive as the disk to install onto.
//!
//! Nothing starts it by default: its unit (`units/yggdrasil-install-unattended.service`) is enabled nowhere and starts only
//! when the kernel command line also says `systemd.wants=yggdrasil-install-unattended.service`.

use std::io::Read;

use crate::install::Host;
use crate::sys::System;
use crate::Env;

/// The word on the kernel command line.
pub const PARAMETER: &str = "yggdrasil.install=unattended";
/// The plan drive's serial.
pub const SERIAL: &str = "yggdrasil-plan";
/// The most of the plan drive that is read.
const MAX_PLAN: u64 = 1 << 20;

/// Whether DMI's maker and product name are a virtual machine's.
pub fn dmi_says_vm(vendor: &str, product: &str) -> bool {
    let (v, p) = (vendor.trim(), product.trim());
    matches!(v, "QEMU" | "innotek GmbH" | "VMware, Inc." | "Xen" | "Bochs" | "Parallels Software International Inc.")
        || matches!(p, "KVM" | "VirtualBox" | "VMware Virtual Platform" | "Bochs")
        // QEMU's machine types: "Standard PC (Q35 + ICH9, 2009)", "Standard PC (i440FX + PIIX, 1996)"
        || p.starts_with("Standard PC (")
        || (v == "Microsoft Corporation" && p == "Virtual Machine")
}

fn read_trimmed(path: &str) -> String {
    std::fs::read(path).map(|b| String::from_utf8_lossy(&b).trim().to_string()).unwrap_or_default()
}

/// The plan's bytes from the drive: from the start to the first zero byte, at most MAX_PLAN.
fn plan_bytes(device: &str) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![];
    std::fs::File::open(device)?.take(MAX_PLAN).read_to_end(&mut bytes)?;
    if let Some(end) = bytes.iter().position(|&b| b == 0) {
        bytes.truncate(end);
    }
    Ok(bytes)
}

/// Why this computer may not install unattended, or the plan drive and the plan's bytes.
fn gates(host: &Host, sys: &mut dyn System) -> Result<(String, Vec<u8>), String> {
    let cmdline = read_trimmed(&host.cmdline);
    if !cmdline.split_whitespace().any(|w| w == PARAMETER) {
        return Err(format!("an unattended install is for virtual-machine tests only: the kernel command line needs {PARAMETER}"));
    }
    let vendor = read_trimmed(&format!("{}/sys_vendor", host.dmi));
    let product = read_trimmed(&format!("{}/product_name", host.dmi));
    if !dmi_says_vm(&vendor, &product) {
        return Err("an unattended install is for virtual-machine tests only: this computer's firmware does not say it is one".into());
    }
    // where the medium has systemd-detect-virt it must agree (a program that cannot be started leaves DMI's word)
    if let Ok(r) = sys.run(&["systemd-detect-virt".to_string(), "--vm".into()], None) {
        if r.code != 0 {
            return Err("an unattended install is for virtual-machine tests only: systemd-detect-virt finds no virtual machine".into());
        }
    }
    let mut drives: Vec<String> = std::fs::read_dir(&host.sys_block)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    drives.retain(|d| read_trimmed(&format!("{}/{d}/serial", host.sys_block)) == SERIAL);
    drives.sort();
    let drive = match drives.as_slice() {
        [one] => format!("{}/{one}", host.dev),
        [] => return Err(format!("no plan drive: a virtio drive with the serial {SERIAL} holds the plan")),
        _ => return Err(format!("more than one drive has the serial {SERIAL}")),
    };
    let bytes = plan_bytes(&drive).map_err(|e| format!("the plan drive {drive} could not be read ({e})"))?;
    if bytes.trim_ascii().is_empty() {
        return Err(format!("the plan drive {drive} holds no plan"));
    }
    let plan = crate::read_plan(&bytes).map_err(|_| "the plan on the plan drive is not JSON".to_string())?;
    if plan.get("stage").is_some() {
        return Err("an unattended plan is a whole plan (no \"stage\")".into());
    }
    let disk = plan.at("disk").as_str().unwrap_or("");
    if disk == drive || disk.starts_with(&drive) {
        return Err(format!("the plan names its own drive, {drive}, as the disk to install onto"));
    }
    Ok((drive, bytes))
}

/// The program's `--unattended`: the exit code.
pub fn main(env: &Env, host: Host, sys: &mut dyn System) -> i32 {
    let (drive, bytes) = match gates(&host, sys) {
        Ok(found) => found,
        Err(why) => {
            return match sys.out(&format!("ERROR {why}")) {
                Ok(()) => 2,
                Err(_) => 1,
            }
        }
    };
    if sys.out(&format!("INFO an unattended install for a virtual-machine test, its plan from {drive}")).is_err() {
        return 1;
    }
    crate::main_with(&[], Box::new(std::io::Cursor::new(bytes)), env, host, sys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_machines_by_their_firmware() {
        assert!(dmi_says_vm("QEMU", "Standard PC (Q35 + ICH9, 2009)"));
        assert!(dmi_says_vm("Red Hat", "KVM"));
        assert!(dmi_says_vm("innotek GmbH", "VirtualBox"));
        assert!(dmi_says_vm("Microsoft Corporation", "Virtual Machine\n"));
        assert!(!dmi_says_vm("Microsoft Corporation", "Surface Laptop"), "a real Microsoft computer");
        assert!(!dmi_says_vm("ASUSTeK COMPUTER INC.", "ROG STRIX"));
        assert!(!dmi_says_vm("", ""));
        assert!(!dmi_says_vm("QEMU Example", "Standard"), "the whole name");
    }
}
