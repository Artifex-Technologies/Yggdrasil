//! Windows' partition read and shrunk by the real programs (YGG-309), on image files only: an NTFS file system that mkntfs
//! makes in a regular file, read and shrunk by the code the install runs (ntfs.rs on sys::Real), and a disk image whose
//! partition's end sfdisk moves. Every program here is checked before it starts: one of the NTFS tools or sfdisk, and every
//! path it is given a regular file in the test's own folder, never a device.
//! Needs ntfsprogs and sfdisk (and ntfs-3g.probe for the cross-check of libntfs-3g's own verdict); skipped without them,
//! unless YGGDRASIL_TEST_NTFS_REQUIRED=1 (CI) makes a missing one a failure.

mod fake;

use std::path::{Path, PathBuf};

use install_system::conf::Os;
use install_system::install::{Ctx, Host};
use install_system::ntfs::{Ntfs, Refusal};
use install_system::py::{Fail, R};
use install_system::sys::{Clock, Head, Job, Output, Real, System};

const MIB: i128 = 1024 * 1024;
/// The made-up Windows: a 128 MiB NTFS file system with 24 MiB of files on it.
const VOLUME: i128 = 128 * MIB;
const TOOLS: [&str; 6] = ["mkntfs", "ntfscp", "ntfsresize", "ntfscat", "ntfsls", "sfdisk"];

fn found(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(tool).is_file()))
}

/// Whether the tools are here; without them the test is skipped (said on standard error), or fails when they are required.
fn tools(also: &[&str]) -> bool {
    let missing: Vec<&str> = TOOLS.iter().chain(also).copied().filter(|t| !found(t)).collect();
    if missing.is_empty() {
        return true;
    }
    assert!(std::env::var_os("YGGDRASIL_TEST_NTFS_REQUIRED").is_none(), "missing {missing:?}");
    eprintln!("skipped: {missing:?} not found (ntfsprogs, util-linux)");
    false
}

/// The test's own folder in cargo's folder for test files (never /tmp, which is memory), emptied first.
fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ntfs-images-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// The guard every program passes: a tool these tests may run, and each path among its arguments a regular file in `dir`.
fn guard(dir: &Path, argv: &[String]) {
    assert!(TOOLS.contains(&argv[0].as_str()) || argv[0] == "ntfs-3g.probe", "{argv:?}: not a tool these tests run");
    for a in argv[1..].iter().filter(|a| a.starts_with('/')) {
        let p = Path::new(a);
        assert!(p.starts_with(dir) && !a.contains(".."), "{a}: outside the test's folder");
        let regular = std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file());
        assert!(regular, "{a}: not a regular file");
    }
}

/// The computer, for programs that passed the guard; the lines said are kept.
struct Files {
    dir: PathBuf,
    said: Vec<String>,
}

impl System for Files {
    fn beside(&mut self, _: &[String]) -> R<Box<dyn install_system::sys::Beside>> {
        unreachable!()
    }

    fn run(&mut self, argv: &[String], stdin: Option<&str>) -> R<Output> {
        guard(&self.dir, argv);
        Real.run(argv, stdin)
    }
    fn together(&mut self, _: &[Vec<Vec<String>>]) -> R<Vec<Job>> {
        unreachable!("not asked here")
    }
    fn stream(&mut self, _: &[String], _: Option<u64>, _: &mut dyn FnMut(Option<&str>) -> R<Option<String>>) -> R<(i32, String)> {
        unreachable!("not asked here")
    }
    fn sleep_ms(&mut self, _: u64) {}
    fn lower_priority(&mut self) {}
    fn own_mounts(&mut self) -> std::io::Result<()> {
        unreachable!("not asked here")
    }
    fn node_ready(&mut self, _: &str) -> bool {
        false
    }
    fn clock(&mut self) -> Clock {
        Real.clock()
    }
    fn random(&mut self, n: usize) -> Vec<u8> {
        vec![0; n]
    }
    fn account_exists(&mut self, _: &str) -> bool {
        false
    }
    fn fat_free(&mut self, _: &str) -> Option<i128> {
        None
    }
    fn fat_holds(&mut self, _: &str, _: &str) -> Option<bool> {
        None
    }
    fn held(&mut self, _: &str) -> bool {
        false
    }
    fn first_bytes(&mut self, argv: &[String], n: usize) -> R<Head> {
        guard(&self.dir, argv);
        Real.first_bytes(argv, n)
    }
    fn euid(&mut self) -> u32 {
        0
    }
    fn out(&mut self, line: &str) -> R<()> {
        self.said.push(line.to_string());
        Ok(())
    }
    fn err(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
}

impl Files {
    fn new(dir: &Path) -> Files {
        Files { dir: dir.to_path_buf(), said: vec![] }
    }

    /// A program run for the test itself (making the images), through the same guard: its output, which must be a success.
    fn tool(&mut self, argv: &[&str], stdin: Option<&str>) -> Output {
        let argv: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
        let out = self.run(&argv, stdin).unwrap_or_else(|_| panic!("{argv:?} did not start"));
        assert_eq!(out.code, 0, "{argv:?}: {out:?}");
        out
    }

    /// The whole of a file in the NTFS image: `ntfscat -f ARGS` (-f: past the mark a shrink leaves).
    fn cat(&mut self, args: &[&str]) -> Vec<u8> {
        let argv: Vec<String> = ["ntfscat", "-f"].iter().chain(args).map(|a| a.to_string()).collect();
        let head = self.first_bytes(&argv, 64 << 20).unwrap_or_else(|_| panic!("{argv:?} did not start"));
        assert_eq!(head.code, Some(0), "{argv:?}: {}", head.stderr);
        head.bytes
    }

    /// The `ntfs_state` of an image, as step 1 and --probe read it.
    fn state(&mut self, vol: &str) -> Ntfs {
        let host = host(&self.dir);
        let mut ctx = Ctx::new(Os::default(), host, self);
        ctx.ntfs_state(vol).unwrap_or_else(|_| panic!("ntfs_state did not run"))
    }

    /// ntfs-3g.probe --readwrite's exit code: libntfs-3g's own verdict (0 it would mount, 14 hibernated or kept for a fast
    /// start, 15 unclean). It resets the journal of an image it mounts, so it comes after everything else read it.
    fn probe(&mut self, vol: &str) -> i32 {
        let argv: Vec<String> = ["ntfs-3g.probe", "--readwrite", vol].iter().map(|a| a.to_string()).collect();
        self.run(&argv, Some("")).unwrap_or_else(|_| panic!("ntfs-3g.probe did not start")).code
    }
}

/// The live system's places, all in the test's folder (none is read here).
fn host(dir: &Path) -> Host {
    let at = |name: &str| dir.join("host").join(name).to_string_lossy().into_owned();
    Host {
        integration_dirs: vec![],
        os_release: at("os-release"),
        zoneinfo: at("zoneinfo"),
        efi: at("efi"),
        resolv_conf: at("resolv.conf"),
        nm_connections: at("nm"),
        prefetch: at("prefetch"),
        updates: at("updates"),
        pacman_db: at("pacman"),
        pacman_conf: at("pacman.conf"),
        copytoram: at("copytoram"),
        cmdline: at("cmdline"),
        pacman_gnupg: at("gnupg"),
        keys: at("keys"),
        mkinitcpio_conf: at("mkinitcpio.conf"),
        dmi: at("dmi"),
        sys_block: at("sys-block"),
        dev: at("dev"),
        meminfo: at("meminfo"),
        medium_check: at("medium"),
        boot_medium: at("bootmnt"),
        install_lock: at("install.lock"),
        tpm: at("tpm"),
    }
}

/// Bytes that do not repeat (a file system cannot fold them away).
fn data(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A file in `dir`, sparse at first.
fn sparse(dir: &Path, name: &str, len: i128) -> String {
    let path = dir.join(name);
    std::fs::File::create(&path).unwrap().set_len(len as u64).unwrap();
    path.to_string_lossy().into_owned()
}

/// A made-up Windows partition in `dir`: a VOLUME-sized NTFS file system (mkntfs -Q, as Windows formats it: no zeroing),
/// with three files of 8 MiB on it. Its path, and the files' names and contents.
fn windows(f: &mut Files, name: &str) -> (String, Vec<(String, Vec<u8>)>) {
    let vol = sparse(&f.dir, name, VOLUME);
    f.tool(&["mkntfs", "-F", "-Q", "-L", "Windows", &vol], None);
    let mut files = vec![];
    for i in 0..3u64 {
        let (file, bytes) = (format!("data{i}.bin"), data(i + 1, 8 << 20));
        let from = f.dir.join(format!("{file}.src"));
        std::fs::write(&from, &bytes).unwrap();
        f.tool(&["ntfscp", &vol, &from.to_string_lossy(), &file], None);
        std::fs::remove_file(&from).unwrap();
        files.push((file, bytes));
    }
    (vol, files)
}

/// A file's bytes put in the image in place of what is there (ntfscp; `inode`: written into that inode, such as 2, the
/// journal).
fn put(f: &mut Files, vol: &str, bytes: &[u8], to: &str, inode: bool) {
    let from = f.dir.join("put.src");
    std::fs::write(&from, bytes).unwrap();
    let from = from.to_string_lossy().into_owned();
    if inode {
        f.tool(&["ntfscp", "-i", vol, &from, to], None);
    } else {
        f.tool(&["ntfscp", vol, &from, to], None);
    }
    std::fs::remove_file(&from).unwrap();
}

fn refusal(n: &Ntfs) -> &str {
    n.refused.as_deref().unwrap_or("")
}

/// What ntfs_state reads in an image Windows left each way, and libntfs-3g's own verdict on the same image: a shut-down
/// Windows can be shrunk; one hibernated (or shut down with Fast Startup on), its journal kept for a fast start, or its journal
/// unclean is refused with the reason.
#[test]
fn the_states_windows_leaves_read_as_libntfs_3g_reads_them() {
    if !tools(&["ntfs-3g.probe"]) {
        return;
    }
    let dir = folder("states");
    let mut f = Files::new(&dir);
    let (clean, _) = windows(&mut f, "clean.img");
    let journal_len = f.cat(&["-i", "2", &clean]).len();
    assert!(journal_len >= 128 * 1024, "mkntfs's journal is {journal_len} bytes");

    // shut down: what --probe gives the window
    let n = f.state(&clean);
    assert_eq!(n.refused, None, "{n:?}");
    assert!(n.min > 24 * 1_000_000 && n.min < 40 * MIB, "ntfsresize's smallest size {}", n.min);
    assert!(n.used >= 24 * 1_000_000 && n.used < 40 * 1_000_000, "used {}", n.used);
    assert!(!n.windows, "no Windows folder in a made-up file system");

    // each state in an image of its own: what ntfs_state says, then libntfs-3g's verdict
    let hibr = {
        let mut b = b"HIBR".to_vec();
        b.resize(64 * 1024, 0);
        b
    };
    // the same, an incomplete write in each restart page's fourth 512 bytes (the sector's last word not the update sequence's)
    let torn = {
        let mut j = fake::journal(journal_len, (1, 1), true);
        j[4 * 512 - 2] = 7;
        j[4096 + 4 * 512 - 2] = 7;
        j
    };
    let second_unclean = {
        let size = 64 * 1024;
        let mut j = fake::journal_of_pages(size, journal_len, (1, 1), true);
        j[size..2 * size].copy_from_slice(&fake::journal_of_pages(size, journal_len, (1, 1), false)[size..2 * size]);
        let area = usize::from(u16::from_le_bytes([j[24], j[25]]));
        j[size + area..size + area + 8].copy_from_slice(&0x2000i64.to_le_bytes());
        j
    };
    // what Windows left, how it is made in an image, what ntfs_state says, ntfs-3g.probe's exit code
    type Case = (&'static str, Box<dyn Fn(&mut Files, &str)>, Option<String>, i32);
    let cases: [Case; 8] = [
        (
            "shut down, its journal as Windows leaves it",
            Box::new(move |f, v| put(f, v, &fake::journal(journal_len, (1, 1), true), "2", true)),
            None,
            0,
        ),
        ("hibernated", Box::new(move |f, v| put(f, v, &hibr, "hiberfil.sys", false)), Some(Refusal::Hibernated.words()), 14),
        ("hiberfil.sys cut short", Box::new(|f, v| put(f, v, &[0; 100], "hiberfil.sys", false)), Some(Refusal::Hibernated.words()), 14),
        (
            "kept for a fast start",
            Box::new(move |f, v| put(f, v, &fake::journal(journal_len, (2, 0), true), "2", true)),
            Some(Refusal::FastStart.words()),
            14,
        ),
        (
            "not shut down properly",
            Box::new(move |f, v| put(f, v, &fake::journal(journal_len, (1, 1), false), "2", true)),
            Some(Refusal::Unclean.words()),
            15,
        ),
        (
            "shut down, by a Windows of 64 KiB memory pages",
            Box::new(move |f, v| put(f, v, &fake::journal_of_pages(64 * 1024, journal_len, (1, 1), true), "2", true)),
            None,
            0,
        ),
        (
            "not shut down properly by such a one: its second restart page, the newer, says so",
            Box::new(move |f, v| put(f, v, &second_unclean, "2", true)),
            Some(Refusal::Unclean.words()),
            15,
        ),
        ("its restart pages half written", Box::new(move |f, v| put(f, v, &torn, "2", true)), Some(Refusal::Unclean.words()), 15),
    ];
    for (i, (what, make, refused, probe)) in cases.into_iter().enumerate() {
        let vol = dir.join(format!("state{i}.img")).to_string_lossy().into_owned();
        std::fs::copy(&clean, &vol).unwrap();
        make(&mut f, &vol);
        let n = f.state(&vol);
        assert_eq!(n.refused, refused, "{what}: {n:?}");
        assert_eq!(f.probe(&vol), probe, "{what}: libntfs-3g's verdict");
        std::fs::remove_file(&vol).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// sfdisk -J's partition 1 of a disk image, and the disk's own id.
fn table(f: &mut Files, disk: &str) -> (install_system::pyjson::Py, String) {
    let out = f.tool(&["sfdisk", "-J", disk], None);
    let t = install_system::pyjson::loads(&out.stdout, 20).unwrap();
    let t = t.at("partitiontable");
    (t.at("partitions").as_list().unwrap()[0].clone(), t.at("id").as_str().unwrap().to_string())
}

/// A copy of a file beside it, to compare with later (`same`).
fn copy(path: &str) -> String {
    let to = format!("{path}.before");
    std::fs::copy(path, &to).unwrap();
    to
}

/// Whether two files hold the same bytes (read a MiB at a time).
fn same(a: &str, b: &str) -> bool {
    use std::io::Read;
    let (mut a, mut b) = (std::fs::File::open(a).unwrap(), std::fs::File::open(b).unwrap());
    let (mut x, mut y) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let n = a.read(&mut x).unwrap();
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return false;
        }
        if n == 0 {
            return b.read(&mut y).unwrap() == 0;
        }
    }
}

/// The shrink as step 2 runs it (shrink_dry_run, shrink_ntfs), on files: ntfsresize's dry run refusing a size below the files leaves both
/// images as they were; a size it allows shrinks the file system (its files intact, marked to be checked, so Windows runs
/// chkdsk at its next start), then moves the partition's end in the disk image, its start, type, UUID and name kept.
#[test]
fn windows_shrunk_on_image_files_file_system_first_then_its_partition() {
    if !tools(&[]) {
        return;
    }
    let dir = folder("shrink");
    let mut f = Files::new(&dir);
    let (vol, files) = windows(&mut f, "windows.img");
    // the disk around it: GPT, Windows' partition as Windows makes it at 1 MiB, the volume's size
    let disk = sparse(&dir, "disk.img", VOLUME + 4 * MIB);
    let layout = format!(
        "label: gpt\nstart=2048, size={}, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name=\"Basic data partition\"\n",
        VOLUME / 512
    );
    f.tool(&["sfdisk", "--wipe", "always", &disk], Some(&layout));
    let (before, label) = table(&mut f, &disk);
    let state = f.state(&vol);
    assert_eq!(state.refused, None, "{state:?}");
    let host = host(&dir);

    // below the files: the dry run says no, and nothing changed
    let (vol_before, disk_before) = (copy(&vol), copy(&disk));
    let too_small = 8 * MIB;
    assert!(too_small < state.min);
    let mut ctx = Ctx::new(Os::default(), host.clone(), &mut f);
    let Err(Fail::Stop(why)) = ctx.shrink_dry_run(&vol, too_small, 512) else { panic!("a dry run below the files passed") };
    assert!(
        why.starts_with(&format!(
            "can't shrink Windows' partition {vol}. Nothing on the disk was changed. ntfsresize's dry run said: ERROR"
        )),
        "{why}"
    );
    assert!(same(&vol, &vol_before) && same(&disk, &disk_before), "both images as they were");
    std::fs::remove_file(&vol_before).unwrap();
    std::fs::remove_file(&disk_before).unwrap();
    assert!(!f.said.iter().any(|l| l.contains("shrank")), "{:?}", f.said);

    // to 64 MiB: the file system, then the partition
    let size = 64 * MIB;
    assert!(size >= state.min);
    f.said.clear();
    let mut ctx = Ctx::new(Os::default(), host, &mut f);
    assert!(ctx.shrink_dry_run(&vol, size, 512).is_ok());
    assert!(ctx.shrink_ntfs(&disk, 1, &vol, size, 512).is_ok());
    assert_eq!(
        f.said.last().unwrap(),
        &format!(
            "INFO Windows' partition {vol} is now 64 MB. Windows checks its disk the next time it \
                                                 starts"
        )
    );
    // the file system ends within the new size (its boot sector's sector count, the last sector kept for its backup)
    let boot = std::fs::read(&vol).unwrap();
    let sectors = i128::from(u64::from_le_bytes(boot[0x28..0x30].try_into().unwrap()));
    assert!(sectors * 512 < size && sectors * 512 >= size - 4096, "{sectors} sectors");
    // its files intact
    for (file, bytes) in &files {
        assert!(f.cat(&[&vol, file]) == *bytes, "{file} changed");
    }
    // marked to be checked: ntfsresize itself now refuses it (Windows' chkdsk clears the mark)
    assert_eq!(refusal(&f.state(&vol)), Refusal::Dirty.words());
    // the partition: its end moved, everything else kept
    let (after, label_after) = table(&mut f, &disk);
    assert_eq!(label_after, label, "the disk's id");
    assert_eq!(after.at("size").whole(), Some(size / 512));
    for key in ["start", "type", "uuid", "name", "node"] {
        assert_eq!(after.at(key), before.at(key), "{key}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
