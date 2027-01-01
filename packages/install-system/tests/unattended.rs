//! `--unattended` on a made-up computer: the same plan the window sends, read from a drive of its own, given to the same
//! program; refused (nothing run but systemd-detect-virt) unless the kernel command line asks for it, the firmware says it
//! is a virtual machine, and the plan drive is there and is not the disk to install onto.

mod fake;

use fake::{plain, plan, plan_with, Live};

/// A virtual machine with the boot parameter and the plan on /dev/vdx (serial yggdrasil-plan), padded with zero bytes as a
/// raw drive image made with `truncate` is.
fn vm(plan: &str) -> (Live, fake::Fake) {
    let live = Live::new();
    live.dir.write("cmdline", "BOOT_IMAGE=/arch/boot/x86_64/vmlinuz archisobasedir=arch systemd.wants=yggdrasil-install-unattended.service yggdrasil.install=unattended\n");
    live.dir.write("dmi/sys_vendor", "QEMU\n");
    live.dir.write("dmi/product_name", "Standard PC (Q35 + ICH9, 2009)\n");
    live.dir.write("sys/block/vdx/serial", "yggdrasil-plan\n");
    let mut image = plan.as_bytes().to_vec();
    image.resize(64 * 1024, 0);
    std::fs::create_dir_all(live.dir.path("dev")).unwrap();
    std::fs::write(live.dir.path("dev/vdx"), image).unwrap();
    let mut f = live.fake();
    f.virt = "kvm".into();
    (live, f)
}

#[test]
fn the_plan_from_its_drive_installs_as_the_window_would() {
    let (live, mut f) = vm(&plan().dumps());
    assert_eq!(live.unattended(&mut f), 0, "{:?}", f.out);
    let out = plain(&f.out);
    assert_eq!(out[0], format!("INFO an unattended install for a virtual-machine test, its plan from {}", live.dir.path("dev/vdx")));
    assert_eq!(out[1], "STEP 1 10 Checking your computer");
    assert_eq!(out.last().unwrap(), "DONE");
    assert_eq!(f.calls[0].0, ["systemd-detect-virt", "--vm"]);
    // the same install as from the window: the plan's disk, its account, its timing record
    assert_eq!(f.program_calls("wipefs")[0].0, ["wipefs", "-a", "/dev/vdz"]);
    assert_eq!(live.read("etc/hostname"), "test-pc\n");
    assert!(live.read("var/log/yggdrasil-install-timing.json").contains("\"total_ms\""));
    let window = Live::new();
    let mut w = window.fake();
    assert_eq!(window.run(&mut w, &[], &plan().dumps()), 0);
    let calls = |l: &Live, f: &fake::Fake| -> Vec<String> {
        f.calls.iter().filter(|(a, _)| a[0] != "systemd-detect-virt").map(|(a, _)| a.join(" ").replace(&l.dir.path(""), "LIVE/")).collect()
    };
    assert_eq!(calls(&live, &f), calls(&window, &w), "the same programs with the same arguments as the window's install");
}

#[test]
fn refused_unless_everything_says_a_virtual_machine_test() {
    let good = plan().dumps();
    type Change = fn(&Live, &mut fake::Fake);
    let cases: Vec<(&str, Change, &str)> = vec![
        (
            "no boot parameter",
            |l, _| l.dir.write("cmdline", "BOOT_IMAGE=x quiet\n"),
            "the kernel command line needs yggdrasil.install=unattended",
        ),
        ("a longer word", |l, _| l.dir.write("cmdline", "yggdrasil.install=unattended-not\n"), "the kernel command line needs"),
        (
            "a real computer",
            |l, _| {
                l.dir.write("dmi/sys_vendor", "Example Computers\n");
                l.dir.write("dmi/product_name", "Example Desktop\n");
            },
            "firmware does not say it is one",
        ),
        (
            "no firmware word",
            |l, _| {
                std::fs::remove_file(l.dir.path("dmi/sys_vendor")).unwrap();
                std::fs::remove_file(l.dir.path("dmi/product_name")).unwrap();
            },
            "firmware does not say it is one",
        ),
        ("systemd-detect-virt disagrees", |_, f| f.virt = "none".into(), "systemd-detect-virt finds no virtual machine"),
        ("no plan drive", |l, _| std::fs::remove_file(l.dir.path("sys/block/vdx/serial")).unwrap(), "no plan drive"),
        ("two plan drives", |l, _| l.dir.write("sys/block/vdw/serial", "yggdrasil-plan\n"), "more than one drive"),
        ("an empty drive", |l, _| std::fs::write(l.dir.path("dev/vdx"), b"\x00\x00plan").unwrap(), "holds no plan"),
        ("not JSON", |l, _| std::fs::write(l.dir.path("dev/vdx"), b"plan\x00").unwrap(), "is not JSON"),
    ];
    for (what, change, said) in cases {
        let (live, mut f) = vm(&good);
        change(&live, &mut f);
        assert_eq!(live.unattended(&mut f), 2, "{what}: {:?}", f.out);
        assert_eq!(f.out.len(), 1, "{what}: {:?}", f.out);
        assert!(f.out[0].starts_with("ERROR ") && f.out[0].contains(said), "{what}: {}", f.out[0]);
        assert!(f.calls.iter().all(|(a, _)| a[0] == "systemd-detect-virt"), "{what}: {:?}", f.calls);
        assert!(!std::path::Path::new(&live.dir.path("target/etc")).exists(), "{what}: nothing copied");
    }
    // the plan itself: its own drive as the disk, or a two-part plan
    for (what, p, said) in [
        ("its own drive", plan_with(&[("disk", "\"DRIVE\"")]), "names its own drive"),
        ("its own drive as another disk", fake::two_disks(&[("more_disks", r#"[{"disk": "DRIVE"}]"#)]), "names its own drive"),
        ("two parts", plan_with(&[("stage", "\"disk\"")]), "a whole plan"),
    ] {
        let (live, mut f) = vm("{}");
        let p = p.replace("DRIVE", &live.dir.path("dev/vdx"));
        let mut image = p.into_bytes();
        image.resize(4096, 0);
        std::fs::write(live.dir.path("dev/vdx"), image).unwrap();
        assert_eq!(live.unattended(&mut f), 2, "{what}: {:?}", f.out);
        assert!(f.out[0].contains(said), "{what}: {:?}", f.out);
        assert!(f.calls.iter().all(|(a, _)| a[0] == "systemd-detect-virt"), "{what}");
    }
}

/// A medium without systemd-detect-virt (another system's) leaves the firmware's word; a refused plan is refused as from the
/// window (the same checks).
#[test]
fn the_plan_is_checked_as_the_windows_is() {
    let (live, mut f) = vm(&plan_with(&[("hostname", "\"-x\"")]));
    assert_eq!(live.unattended(&mut f), 2);
    assert_eq!(f.out.last().unwrap(), "ERROR the computer name can only use letters, numbers, and - (not at the start or end)");
    assert!(f.calls.iter().all(|(a, _)| a[0] == "systemd-detect-virt"));
}

/// Nothing enables the unit: it starts only when the kernel command line pulls it in, and only with the boot parameter in a
/// virtual machine.
#[test]
fn the_unit_is_never_on_by_default() {
    let unit = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/units/yggdrasil-install-unattended.service")).unwrap();
    assert!(unit.contains("\nConditionKernelCommandLine=yggdrasil.install=unattended\n"));
    assert!(unit.contains("\nConditionVirtualization=vm\n"));
    assert!(unit.contains("\nExecStart=/usr/bin/yggdrasil-install-system --unattended\n"));
    assert!(!unit.contains("[Install]") && !unit.contains("WantedBy"), "no way to enable it");
}
