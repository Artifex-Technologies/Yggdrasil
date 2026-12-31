//! Making room beside Windows by shrinking its NTFS partition (YGG-309): what the root side finds on the partition before
//! anything changes, the room the shrink can make, and the shrink itself, the file system first, then the partition's end.
//!
//! What is read, as root and reading only (`--probe DISK` while the Disk page is shown, and step 1 again before a plan that
//! shrinks):
//! - `ntfsresize --info`: the space in use, the smallest size the file system can be shrunk to, and its own refusals (a volume
//!   Windows marked to be checked, one in use, not an NTFS it can open);
//! - the first 4 KiB of `hiberfil.sys` (`ntfscat`): Windows hibernated, or shut down with Fast Startup on (the same file);
//! - the start of the journal, `$LogFile` (`ntfscat -i 2`): closed uncleanly, or Windows' metadata kept cached for a fast start;
//! - the root folder (`ntfsls -F`): a `Windows` folder there is the partition Windows runs from, its C:.
//!
//! ntfsresize checks neither hibernation nor the journal: it opens the volume with libntfs-3g's NTFS_MNT_FORENSIC, which skips
//! both of the library's mount checks, and it empties the journal as it resizes (ntfs-3g 2026.11.30's ntfsresize.c,
//! `check_volume` and `prepare_volume_fixup`). Run on an image with a hiberfil.sys that says `HIBR`, or a journal that says
//! unclean or version 2.0, it shrinks the volume. So both are checked here the way libntfs-3g's own mount checks them
//! (volume.c's `ntfs_volume_check_hiberfile`, logfile.c's `ntfs_check_logfile` and `ntfs_is_logfile_clean`): on the same
//! images `ntfs-3g.probe --readwrite` says 14 (hibernated) or 15 (unclean), which is what `hibernated` and `journal` find.

use crate::conf::GIB;
use crate::disks::Disk;
use crate::install::Ctx;
use crate::plan::MIB;
use crate::py::R;
use crate::pyjson::{dict, int, s, Py};
use crate::sys::{Head, Output};

/// What Windows keeps free on its partition after the shrink, at least: 20 GB, about what Windows' feature updates ask for,
/// and a tenth of the partition (`smallest`), so a big Windows keeps room in proportion; whichever is more.
pub const KEEP_FREE: i128 = 20 * GIB;
/// Windows' hibernation file, at the root of its partition (libntfs-3g looks for it under this name).
pub const HIBERFILE: &str = "hiberfil.sys";
/// How much of it libntfs-3g reads: shorter is "hibernated" too.
pub const HIBERFILE_HEADER: usize = 4096;
/// How much of the journal is read: its two restart pages are at the start, the second one system page in (4 KiB on a PC;
/// read so far that both are whole with pages of 64 KiB, the largest that Windows has had).
pub const JOURNAL_READ: usize = 2 * 64 * 1024;

/// What the root side found on an NTFS partition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ntfs {
    /// The bytes in use (ntfsresize's "Space in use", in its MB of 1,000,000).
    pub used: i128,
    /// The smallest size ntfsresize could shrink the file system to ("You might resize at N bytes").
    pub min: i128,
    /// A Windows folder at its root: the partition Windows runs from (C:).
    pub windows: bool,
    /// Why it cannot be shrunk now, in words for the person (None: it can).
    pub refused: Option<String>,
}

impl Ntfs {
    pub(crate) fn refused(r: Refusal) -> Ntfs {
        Ntfs { used: 0, min: 0, windows: false, refused: Some(r.words()) }
    }

    /// The smallest size the partition may be shrunk to (`smallest`).
    pub fn smallest(&self) -> i128 {
        smallest(self.used, self.min)
    }

    /// As `--disks` and `--probe` write it.
    pub fn to_py(&self) -> Py {
        dict(vec![
            ("used", int(self.used)),
            ("min", int(self.min)),
            ("windows", Py::Bool(self.windows)),
            ("refused", self.refused.as_deref().map_or(Py::None, s)),
        ])
    }
}

/// Why Windows' partition cannot be shrunk now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Windows marked the volume to be checked (its dirty flag: chkdsk scheduled, or a shrink chkdsk has not checked yet).
    Dirty,
    /// hiberfil.sys says Windows is hibernated: hibernation, or a shutdown with Fast Startup on.
    Hibernated,
    /// The journal's newest restart page is version 2.0: Windows kept its metadata cached for a fast start.
    FastStart,
    /// The journal says the volume was not closed cleanly (a crash, a power cut, a forced power-off).
    Unclean,
    /// It is in use (mounted) on this computer.
    Mounted,
    /// ntfsresize's own refusal (not an NTFS it can open, inconsistent, bad sectors, ...): its words.
    Ntfsresize(String),
    /// A check could not be made: what failed.
    Unreadable(String),
}

const FAST_STARTUP_OFF: &str = "in Windows, turn off Fast Startup (Control Panel > Power Options > Choose what the power buttons do) \
                                and hibernation (powercfg /h off, as administrator), shut Windows down, then start from this USB \
                                stick again";

impl Refusal {
    /// The reason, as the window shows it after "Windows' partition cannot be shrunk now: ".
    pub fn words(&self) -> String {
        match self {
            Refusal::Dirty => "Windows has marked it to be checked: start Windows, let it check its disk, shut it down, then start \
                               from this USB stick again"
                .into(),
            Refusal::Hibernated => {
                format!("Windows is hibernated or was shut down with Fast Startup on, so its disk is still in use: {FAST_STARTUP_OFF}")
            }
            Refusal::FastStart => format!("Windows kept its disk open for a fast start (Fast Startup): {FAST_STARTUP_OFF}"),
            Refusal::Unclean => {
                "Windows was not shut down properly: start Windows, shut it down, then start from this USB stick again".into()
            }
            Refusal::Mounted => "it is in use (mounted) on this computer".into(),
            Refusal::Ntfsresize(w) => format!("ntfsresize cannot shrink it ({w})"),
            Refusal::Unreadable(w) => format!("it could not be checked ({w})"),
        }
    }
}

fn round_up_mib(b: i128) -> i128 {
    (b + MIB - 1).div_euclid(MIB) * MIB
}

/// The smallest size Windows' partition is shrunk to: what ntfsresize can shrink its file system to (`min`), and at least its
/// used space plus what Windows keeps free (`KEEP_FREE`, and a tenth of the new size: used × 10 / 9); in whole MiB.
pub fn smallest(used: i128, min: i128) -> i128 {
    let used = used.max(0);
    let keep = (used + KEEP_FREE).max((used * 10 + 8) / 9);
    round_up_mib(min.max(keep))
}

/// The room shrinking a partition can make after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// The partition's start and size now (bytes).
    pub start: i128,
    pub size: i128,
    /// Where the space after it ends: the next partition's start or the disk's last MiB, on a MiB boundary.
    pub end: i128,
    /// The most a new partition after it can get (0: none), the partition shrunk to its smallest.
    pub most: i128,
}

impl Room {
    /// The partition's new size when `wanted` bytes (whole MiB, at most `most`) follow it: it ends on a MiB boundary.
    pub fn shrunk(&self, wanted: i128) -> i128 {
        self.end - wanted - self.start
    }

    /// Where the new partition of `wanted` bytes starts.
    pub fn new_start(&self, wanted: i128) -> i128 {
        self.end - wanted
    }
}

/// The room shrinking the partition (`start`, `size`) to `smallest` bytes makes on a disk of `disk_size` bytes whose partitions
/// are `used` (start, size): up to the next partition's start, or to the last MiB of the disk as `free_space` counts it.
pub fn room(used: &[(i128, i128)], disk_size: i128, (start, size): (i128, i128), smallest: i128) -> Room {
    let last = disk_size - MIB;
    let next = used.iter().map(|u| u.0).filter(|s| *s > start).min().unwrap_or(last).min(last);
    let end = next.div_euclid(MIB) * MIB;
    let first = round_up_mib(start + smallest);
    Room { start, size, end, most: (end - first).max(0) }
}

/// ntfsresize's --info: (used, min), or why it refused. Its standard error goes to its standard output (it says so itself).
pub fn parse_info(code: i32, said: &str) -> Result<(i128, i128), Refusal> {
    let number = |prefix: &str, unit: &str| -> Option<i128> {
        said.lines().find_map(|l| {
            let rest = l.trim().strip_prefix(prefix)?.trim_start_matches([' ', ':']).trim_start();
            rest.split_whitespace().next().filter(|_| rest.split_whitespace().nth(1) == Some(unit))?.parse().ok()
        })
    };
    if code == 0 {
        if let (Some(used_mb), Some(min)) = (number("Space in use", "MB"), number("You might resize at", "bytes")) {
            return Ok((used_mb * 1_000_000, min));
        }
    }
    Err(ntfsresize_refusal(said))
}

/// What ntfsresize's words mean, when it did not do what it was asked.
pub fn ntfsresize_refusal(said: &str) -> Refusal {
    if said.contains("Volume is scheduled for check") {
        Refusal::Dirty
    } else if said.contains("is mounted") {
        Refusal::Mounted
    } else if said.contains("The NTFS partition is hibernated") {
        Refusal::Hibernated
    } else if said.contains("journal file is unclean") {
        Refusal::Unclean
    } else {
        Refusal::Ntfsresize(ntfsresize_words(said))
    }
}

/// ntfsresize's own words for a failure, on one line: its error lines (ERROR, then what it says after them), else its last
/// line; its first 400 characters.
pub fn ntfsresize_words(said: &str) -> String {
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let first_error = lines.iter().position(|l| l.starts_with("ERROR"));
    let words = match first_error {
        Some(i) => lines[i..].join(" "),
        None => lines.last().map(|l| l.to_string()).unwrap_or_else(|| "it said nothing".into()),
    };
    words.chars().take(400).collect()
}

/// Whether hiberfil.sys says Windows is hibernated, as libntfs-3g decides it: None, no such file; a file shorter than 4 KiB
/// (a hibernated partition other than Windows' own), or one that starts with "hibr" or "HIBR".
pub fn hibernated(file: Option<&[u8]>) -> bool {
    match file {
        None => false,
        Some(b) => b.len() < HIBERFILE_HEADER || b.starts_with(b"hibr") || b.starts_with(b"HIBR"),
    }
}

/// What the start of the journal says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Journal {
    /// Its newest restart page says it was closed cleanly (or no program had it open).
    Clean,
    /// Emptied (all 0xFF, as ntfsresize and ntfsfix leave it): clean.
    Empty,
    /// Its newest restart page is version 2.0: Windows' metadata cached for a fast start.
    FastStart,
    /// Open and not marked clean.
    Unclean,
    /// Neither empty nor a restart page found.
    Unknown,
}

/// libntfs-3g's NTFS_BLOCK_SIZE: a restart page's fixed fields lie in its first block, before the block's last word.
const BLOCK: usize = 512;
/// sizeof(RESTART_AREA) and sizeof(LOG_CLIENT_RECORD) (libntfs-3g's logfile.h).
const RESTART_AREA: usize = 0x30;
const CLIENT: usize = 0xA0;
/// LOGFILE_NO_CLIENT: the end of a client list.
const NO_CLIENT: u16 = 0xFFFF;

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    b.get(o..o + 2).map(|x| u16::from_le_bytes([x[0], x[1]]))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

fn i64_at(b: &[u8], o: usize) -> Option<i64> {
    b.get(o..o + 8).map(|x| i64::from_le_bytes(x.try_into().unwrap()))
}

/// libntfs-3g's ntfs_mst_post_read_fixup on a copy of a page: Some(true) fixed up, Some(false) an incomplete write found (its
/// magic then reads "BAAD"), None not a record it can fix up (left as it is).
fn fixup(page: &mut [u8]) -> Option<bool> {
    let (usa_ofs, usa_count) = (usize::from(u16_at(page, 4)?), usize::from(u16_at(page, 6)?));
    let size = page.len();
    let valid = size.is_multiple_of(BLOCK)
        && usa_ofs.is_multiple_of(2)
        && usa_ofs >= 8
        && usa_count == 1 + size / BLOCK
        && usa_ofs + usa_count * 2 <= BLOCK - 2;
    if !valid {
        return None;
    }
    let usn = [page[usa_ofs], page[usa_ofs + 1]];
    if (1..usa_count).any(|i| page[i * BLOCK - 2..i * BLOCK] != usn) {
        page[..4].copy_from_slice(b"BAAD");
        return Some(false);
    }
    for i in 1..usa_count {
        let kept = [page[usa_ofs + 2 * i], page[usa_ofs + 2 * i + 1]];
        page[i * BLOCK - 2..i * BLOCK].copy_from_slice(&kept);
    }
    Some(true)
}

/// libntfs-3g's ntfs_check_log_client_array on a fixed-up restart page: both client lists (free, then in use) within the
/// array and the page, no loop (one count for both), the first of each with no previous client.
fn client_array_ok(page: &[u8], ra: usize) -> bool {
    let system_page = page.len();
    let (Some(ca), Some(clients), Some(free), Some(in_use)) =
        (u16_at(page, ra + 22), u16_at(page, ra + 8), u16_at(page, ra + 10), u16_at(page, ra + 12))
    else {
        return false;
    };
    let clients_at = ra + usize::from(ca);
    if ra + RESTART_AREA > system_page || clients_at >= system_page {
        return false;
    }
    let mut left = clients;
    for first in [free, in_use] {
        let (mut idx, mut is_first) = (first, true);
        while idx != NO_CLIENT {
            if left == 0 || idx >= clients || clients_at + (usize::from(idx) + 1) * CLIENT > system_page {
                return false;
            }
            let record = clients_at + usize::from(idx) * CLIENT;
            if is_first && u16_at(page, record + 16) != Some(NO_CLIENT) {
                return false;
            }
            is_first = false;
            left -= 1;
            idx = u16_at(page, record + 18).unwrap_or(NO_CLIENT);
        }
    }
    true
}

/// A restart page at `pos` of the journal `log`, as libntfs-3g's ntfs_check_and_load_restart_page takes it: (its LSN, its
/// version 2.0, clean as ntfs_is_logfile_clean decides it), or None when it is not one or not consistent (libntfs-3g passes
/// over such a page and looks further).
fn restart_page(log: &[u8], pos: usize) -> Option<(i64, bool, bool)> {
    let rp = log.get(pos..pos + BLOCK)?;
    let chkd = rp.starts_with(b"CHKD");
    if !chkd && !rp.starts_with(b"RSTR") {
        return None;
    }
    // ntfs_check_restart_page_header
    let (system_page, log_page) = (u32_at(rp, 16)?, u32_at(rp, 20)?);
    if system_page < 512 || log_page < 512 || !system_page.is_power_of_two() || !log_page.is_power_of_two() {
        return None;
    }
    let system_page = system_page as usize;
    if pos != 0 && pos != system_page {
        return None;
    }
    let (minor, major) = (u16_at(rp, 26)?, u16_at(rp, 28)?);
    if (major, minor) != (1, 1) && (major, minor) != (2, 0) {
        return None;
    }
    let (usa_ofs, usa_count) = (usize::from(u16_at(rp, 4)?), u16_at(rp, 6)?);
    // after chkdsk a restart page may have no update sequence array; 0x1E is where the header's ends (its usn)
    let have_usa = !(chkd && usa_count == 0);
    let mut usa_end = 0;
    if have_usa {
        if usize::from(usa_count) != 1 + system_page / BLOCK {
            return None;
        }
        usa_end = usa_ofs + usize::from(usa_count) * 2;
        if usa_ofs < 0x1E || usa_end > BLOCK - 2 {
            return None;
        }
    }
    let ra = usize::from(u16_at(rp, 24)?);
    if ra % 8 != 0 || ra < if have_usa { usa_end } else { 0x1E } || ra > system_page {
        return None;
    }
    if !chkd && i64_at(rp, 8)? != 0 {
        return None;
    }
    // ntfs_check_restart_area
    if ra + RESTART_AREA > BLOCK - 2 {
        return None;
    }
    let ca = usize::from(u16_at(rp, ra + 22)?);
    if ca % 8 != 0 || ra + ca > BLOCK - 2 {
        return None;
    }
    let clients = u16_at(rp, ra + 8)?;
    // a u16 in libntfs-3g, so it wraps as there
    let ra_len = usize::from((ca + usize::from(clients) * CLIENT) as u16);
    let ra_length = usize::from(u16_at(rp, ra + 20)?);
    if ra + ra_len > system_page || ra + ra_length > system_page || ra_len > ra_length {
        return None;
    }
    let (free, in_use) = (u16_at(rp, ra + 10)?, u16_at(rp, ra + 12)?);
    if (free != NO_CLIENT && free >= clients) || (in_use != NO_CLIENT && in_use >= clients) {
        return None;
    }
    let file_size = i64_at(rp, ra + 24)? as u64;
    if u32_at(rp, ra + 16)? != 67 - (64 - file_size.leading_zeros()) {
        return None;
    }
    if u16_at(rp, ra + 36)? % 8 != 0 || u16_at(rp, ra + 38)? % 8 != 0 {
        return None;
    }
    // ntfs_check_and_load_restart_page: the whole page, as many blocks as its update sequence protects, within the journal
    if system_page > (u32::from(usa_count).wrapping_sub(1)).wrapping_mul(BLOCK as u32) as usize {
        return None;
    }
    let mut page = log.get(pos..pos + system_page)?.to_vec();
    if (!chkd || usa_count != 0) && fixup(&mut page) != Some(true) && ra + ra_length > BLOCK - 2 {
        // an incomplete write (or no fixing up) that reaches past the first block
        return None;
    }
    if !chkd && in_use != NO_CLIENT && !client_array_ok(&page, ra) {
        return None;
    }
    let lsn = if chkd { i64_at(rp, 8)? } else { i64_at(rp, ra)? };
    // ntfs_is_logfile_clean, on the fixed-up page: one an incomplete write left ("BAAD") is not clean; nor one open (a client
    // in use) and not marked clean (RESTART_VOLUME_IS_CLEAN)
    let flags = u16_at(&page, ra + 14)?;
    let in_use_now = u16_at(&page, ra + 12)?;
    let readable = page.starts_with(b"RSTR") || page.starts_with(b"CHKD");
    let clean = readable && (in_use_now == NO_CLIENT || flags & 0x0002 != 0);
    Some((lsn, (major, minor) == (2, 0), clean))
}

/// The start of the journal ($LogFile, its first `JOURNAL_READ` bytes, or all of it when it is shorter), as libntfs-3g's
/// ntfs_check_logfile reads it: restart pages looked for at 0, 512, 1024, ... (the second one a system page in), the newer of
/// two by its LSN, version 2.0 before cleanliness. A journal of pages up to 64 KiB has both restart pages in what is read, so it
/// is read as libntfs-3g reads it; positions past `JOURNAL_READ` (128 KiB and on) are not looked at, where libntfs-3g goes on to
/// the journal's end while every position so far was empty.
pub fn journal(log: &[u8]) -> Journal {
    // shorter than what is read: smaller than two restart pages and 48 log pages of 4 KiB, "$LogFile is too small"
    if log.len() < JOURNAL_READ {
        return Journal::Unknown;
    }
    let mut pages: Vec<(i64, bool, bool)> = vec![];
    let mut empty = true;
    let mut pos = 0usize;
    while pos + BLOCK <= log.len() {
        let block = &log[pos..pos + BLOCK];
        if block[..4] != [0xFF; 4] {
            empty = false;
        } else if !empty {
            break;
        }
        if block.starts_with(b"RCRD") {
            break;
        }
        if let Some(p) = restart_page(log, pos) {
            pages.push(p);
            if pos != 0 {
                break;
            }
        }
        pos = if pos == 0 { BLOCK } else { pos * 2 };
    }
    if empty {
        return Journal::Empty;
    }
    let newest = match pages.as_slice() {
        [] => return Journal::Unknown,
        [one] => *one,
        [first, second, ..] => {
            if second.0 > first.0 {
                *second
            } else {
                *first
            }
        }
    };
    match newest {
        (_, true, _) => Journal::FastStart,
        (_, false, true) => Journal::Clean,
        (_, false, false) => Journal::Unclean,
    }
}

/// Whether `ntfsls -F`'s listing of the root folder has a folder called Windows (any case: NTFS compares names so).
pub fn windows_folder(listing: &str) -> bool {
    listing.lines().any(|l| l.trim_end().eq_ignore_ascii_case("Windows/"))
}

/// A program's output on one line for a message.
fn said(o: &Output) -> String {
    let all = format!("{}\n{}", o.stdout, o.stderr);
    ntfsresize_words(&all)
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|x| x.to_string()).collect()
}

/// The first bytes of a file on the volume (`ntfscat`), None when there is no such file, or why it could not be read.
fn file_start(head: &Head) -> Result<Option<&[u8]>, String> {
    match head.code {
        // stopped: as much as was asked for came
        None | Some(0) => Ok(Some(&head.bytes)),
        Some(_) if head.bytes.is_empty() && head.stderr.contains("No such file or directory") => Ok(None),
        Some(c) => Err(format!("ntfscat exited with {c}: {}", ntfsresize_words(&head.stderr))),
    }
}

impl Ctx<'_> {
    /// What an NTFS partition says about being shrunk (reading only).
    pub fn ntfs_state(&mut self, dev: &str) -> R<Ntfs> {
        // never --force: ntfsresize then refuses a volume Windows marked to be checked, or one in use
        let info = self.sys.run(&argv(&["ntfsresize", "--info", "--no-progress-bar", dev]), Some(""))?;
        let (used, min) = match parse_info(info.code, &format!("{}\n{}", info.stdout, info.stderr)) {
            Ok(found) => found,
            Err(r) => return Ok(Ntfs::refused(r)),
        };
        let hiber = self.sys.first_bytes(&argv(&["ntfscat", dev, HIBERFILE]), HIBERFILE_HEADER)?;
        match file_start(&hiber) {
            Ok(file) if hibernated(file) => return Ok(Ntfs::refused(Refusal::Hibernated)),
            Ok(_) => {}
            Err(why) => return Ok(Ntfs::refused(Refusal::Unreadable(format!("{HIBERFILE}: {why}")))),
        }
        // inode 2 is the journal, $LogFile
        let log = self.sys.first_bytes(&argv(&["ntfscat", "-i", "2", dev]), JOURNAL_READ)?;
        match file_start(&log) {
            Ok(Some(start)) => match journal(start) {
                Journal::Clean | Journal::Empty => {}
                Journal::FastStart => return Ok(Ntfs::refused(Refusal::FastStart)),
                Journal::Unclean => return Ok(Ntfs::refused(Refusal::Unclean)),
                Journal::Unknown => {
                    return Ok(Ntfs::refused(Refusal::Unreadable("its journal is too small or has no consistent restart page".into())))
                }
            },
            Ok(None) => return Ok(Ntfs::refused(Refusal::Unreadable("it has no journal".into()))),
            Err(why) => return Ok(Ntfs::refused(Refusal::Unreadable(format!("its journal: {why}")))),
        }
        let listing = self.sys.run(&argv(&["ntfsls", "-F", dev]), Some(""))?;
        let windows = listing.code == 0 && windows_folder(&listing.stdout);
        Ok(Ntfs { used, min, windows, refused: None })
    }

    /// `--probe DISK`: the disk as `--disks` lists it, read as root: a FAT's free space and whether Windows' boot manager is
    /// on the EFI partition (esp.rs), and each NTFS partition's `ntfs_state`. None when it is not a disk it could install onto.
    pub fn probe(&mut self, disk: &str) -> R<Option<Disk>> {
        let Some(mut d) = self.disks()?.into_iter().find(|d| d.path.as_str() == Some(disk)) else {
            return Ok(None);
        };
        if d.table.as_str() == Some("dos") {
            // (a table that sfdisk cannot read is no reason to say nothing of Windows)
            let end = self.mbr(&d, |_| false).ok().and_then(|mbr| mbr.extended_end);
            let extended = d.partitions.iter_mut().find(|q| crate::disks::is_extended(q.number.value, q.size.value));
            if let Some(q) = extended {
                q.extended_end = end;
            }
        }
        for q in d.partitions.iter_mut() {
            if let (true, Some("vfat"), Some(dev)) = (q.efi, q.fstype.as_str(), q.path.as_str()) {
                q.windows_boot = self.sys.fat_holds(dev, crate::beside::BOOT_MANAGER);
            }
            let dev = match (q.fstype.as_str(), q.path.as_str()) {
                (Some("ntfs"), Some(dev)) => dev.to_string(),
                _ => continue,
            };
            q.ntfs = Some(if q.mounted { Ntfs::refused(Refusal::Mounted) } else { self.ntfs_state(&dev)? });
        }
        Ok(Some(d))
    }

    /// Step 2 of a plan that shrinks Windows' partition `dev` to `size` bytes begins with ntfsresize's dry run, which changes nothing.
    pub fn shrink_dry_run(&mut self, dev: &str, size: i128, sector: i128) -> R<()> {
        if size % sector != 0 {
            return crate::install::stop(format!("{size} bytes is not a whole number of the disk's {sector}-byte sectors"));
        }
        let bytes = size.to_string();
        self.say("INFO", &format!("shrinking Windows' partition {dev} to {} MB: ntfsresize's dry run first", size / MIB))?;
        let dry = self.sys.run(&argv(&["ntfsresize", "--no-action", "--no-progress-bar", "--size", &bytes, dev]), Some(""))?;
        if dry.code != 0 {
            return crate::install::stop(format!(
                "Windows' partition {dev} cannot be shrunk; nothing on the disk was changed. ntfsresize's dry run said: {}",
                said(&dry)
            ));
        }
        Ok(())
    }

    /// Then `dev`, partition `n` of `disk`, is shrunk: the file system, then the partition's end (sfdisk keeps its start, type, UUID, name
    /// and attributes). A failure stops the install before the partition table is touched, with ntfsresize's own words.
    pub fn shrink_ntfs(&mut self, disk: &str, n: u32, dev: &str, size: i128, sector: i128) -> R<()> {
        let bytes = size.to_string();
        // its question answered (never --force, which would also let it past a volume Windows marked to be checked)
        let real = self.sys.run(&argv(&["ntfsresize", "--no-progress-bar", "--size", &bytes, dev]), Some("y\n"))?;
        if real.code != 0 {
            return crate::install::stop(format!(
                "Windows' partition {dev} could not be shrunk; the partition table was not changed. ntfsresize said: {}",
                said(&real)
            ));
        }
        self.say("INFO", &format!("ntfsresize shrank Windows' file system on {dev}; now its partition"))?;
        let r = self.sys.run(
            &argv(&["sfdisk", "--wipe", "never", "--wipe-partitions", "never", "-N", &n.to_string(), disk]),
            Some(&format!(", {}\n", size / sector)),
        )?;
        if r.code != 0 {
            return crate::install::stop(format!(
                "Windows' file system on {dev} was shrunk, but its partition could not be (sfdisk said: {}); Windows still starts",
                said(&r)
            ));
        }
        self.say("INFO", &format!("Windows' partition {dev} is {} MB now; Windows checks its disk at its next start", size / MIB))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ntfsresize --info --no-progress-bar` on a 256 MiB image made with `mkntfs -F -Q` and 65 MB of files put in with
    /// ntfscp (ntfs-3g 2026.11.30).
    pub const INFO: &str = "ntfsresize v2026.11.30 (libntfs-3g)
Device name        : vol.img
NTFS volume version: 3.1
Cluster size       : 4096 bytes
Current volume size: 268431872 bytes (269 MB)
Current device size: 268435456 bytes (269 MB)
Checking filesystem consistency ...
Accounting clusters ...
Space in use       : 67 MB (24.9%)
Collecting resizing constraints ...
You might resize at 66863104 bytes or 67 MB (freeing 202 MB).
Please make a test run using both the -n and -s options before real resizing!
";
    /// The same image once shrunk (ntfsresize leaves it marked to be checked, so chkdsk runs at Windows' next start), exit 1.
    pub const DIRTY: &str = "ntfsresize v2026.11.30 (libntfs-3g)
ERROR: Volume is scheduled for check.
Run chkdsk /f and please try again, or see option -f.
";
    /// A 64 MiB file of zeros, exit 1.
    const NOT_NTFS: &str = "ntfsresize v2026.11.30 (libntfs-3g)
NTFS signature is missing.
ERROR(22): Opening 'zero.img' as NTFS failed: Invalid argument
The device 'zero.img' doesn't have a valid NTFS.
Maybe you selected the wrong partition? Or the whole disk instead of a
partition (e.g. /dev/hda, not /dev/hda1)? This error might also occur
if the disk was incorrectly repartitioned (see the ntfsresize FAQ).
";
    /// `--no-action --size 60000000` on the first image, exit 1.
    const TOO_SMALL: &str = "ntfsresize v2026.11.30 (libntfs-3g)
Device name        : vol.img
NTFS volume version: 3.1
Cluster size       : 4096 bytes
Current volume size: 268431872 bytes (269 MB)
Current device size: 268435456 bytes (269 MB)
New volume size    : 59998720 bytes (60 MB)
Checking filesystem consistency ...
Accounting clusters ...
Space in use       : 67 MB (24.9%)
Collecting resizing constraints ...
ERROR: New size can't be less than the space already occupied by data.
You either need to delete unused files or see the -i option.
";

    #[test]
    fn the_smallest_size_and_the_refusals_in_ntfsresizes_words() {
        assert_eq!(parse_info(0, INFO), Ok((67_000_000, 66_863_104)));
        assert_eq!(parse_info(1, DIRTY), Err(Refusal::Dirty));
        // as err_exit words it for a mounted volume (ntfsresize.c's mount_volume)
        let mounted =
            "ntfsresize v2026.11.30 (libntfs-3g)\nERROR: Device '/dev/nvme0n1p3' is mounted read-write. You must 'umount' it first.\n";
        assert_eq!(parse_info(1, mounted), Err(Refusal::Mounted));
        assert_eq!(
            parse_info(1, NOT_NTFS),
            Err(Refusal::Ntfsresize(
                "ERROR(22): Opening 'zero.img' as NTFS failed: Invalid argument The device 'zero.img' doesn't have a valid NTFS. \
                 Maybe you selected the wrong partition? Or the whole disk instead of a partition (e.g. /dev/hda, not /dev/hda1)? \
                 This error might also occur if the disk was incorrectly repartitioned (see the ntfsresize FAQ)."
                    .into()
            ))
        );
        assert_eq!(
            ntfsresize_words(TOO_SMALL),
            "ERROR: New size can't be less than the space already occupied by data. You either need to delete unused files or see the -i option."
        );
        // its older (or later) messages for what this version no longer checks
        assert_eq!(ntfsresize_refusal("The NTFS partition is hibernated. Windows must be resumed and turned off\n"), Refusal::Hibernated);
        assert_eq!(ntfsresize_refusal("The NTFS journal file is unclean. Please shutdown Windows properly before\n"), Refusal::Unclean);
        // a success with words missing is not taken for one
        assert_eq!(
            parse_info(0, "ntfsresize v2026.11.30 (libntfs-3g)\n"),
            Err(Refusal::Ntfsresize("ntfsresize v2026.11.30 (libntfs-3g)".into()))
        );
        assert_eq!(
            parse_info(1, INFO),
            Err(Refusal::Ntfsresize("Please make a test run using both the -n and -s options before real resizing!".into()))
        );
        assert_eq!(ntfsresize_words(""), "it said nothing");
    }

    /// What Windows keeps: 20 GB free, or a tenth of its new size, whichever is more; never below ntfsresize's own minimum.
    #[test]
    fn windows_keeps_its_used_space_and_twenty_gb_or_a_tenth_free() {
        // 100 GB used: 20 GB free is more than a tenth
        assert_eq!(smallest(100 * GIB, 90 * GIB), 120 * GIB);
        // 400 GB used: a tenth of 444.4 GB is 44.4 GB, more than 20
        let s = smallest(400 * GIB, 300 * GIB);
        assert_eq!(s, round_up_mib((400 * GIB * 10 + 8) / 9));
        assert!(s - 400 * GIB >= s / 10 && s - 400 * GIB < s / 10 + MIB, "a tenth of the new size free");
        // ntfsresize's minimum above both (files at the end of the volume)
        assert_eq!(smallest(10 * GIB, 300 * GIB), 300 * GIB);
        // where the two rules meet: 180 GB used, 20 GB is a tenth of 200
        assert_eq!(smallest(180 * GIB, 0), 200 * GIB);
        assert_eq!(smallest(0, 0), KEEP_FREE);
        assert_eq!(smallest(10 * GIB + 1, 0) % MIB, 0, "whole MiB");
    }

    /// The room a shrink makes: up to the next partition (or the disk's last MiB), and the partition's new end on a MiB.
    #[test]
    fn the_room_ends_at_the_next_partition_or_the_disks_end() {
        let disk = 1000 * GIB;
        // EFI, reserved, Windows (900 GiB) and its recovery partition right after it
        let c = (117 * MIB, 900 * GIB);
        let recovery = (117 * MIB + 900 * GIB, 750 * MIB);
        let parts = [(MIB, 100 * MIB), (101 * MIB, 16 * MIB), c, recovery];
        let r = room(&parts, disk, c, 200 * GIB);
        assert_eq!(r.end, recovery.0, "up to the recovery partition");
        assert_eq!(r.most, recovery.0 - (117 * MIB + 200 * GIB));
        let size = r.shrunk(300 * GIB);
        assert_eq!(c.0 + size + 300 * GIB, recovery.0, "the new partition fills the room");
        assert_eq!((c.0 + size) % MIB, 0, "Windows ends on a MiB");
        assert_eq!(r.new_start(300 * GIB), c.0 + size);
        // nothing after it: to the last MiB of the disk, as the free space is counted
        let r = room(&parts[..3], disk, c, 200 * GIB);
        assert_eq!(r.end, disk - MIB);
        // a start off a MiB boundary, and a disk whose end is not on one
        let odd = (117 * MIB + 4096, 900 * GIB);
        let r = room(&[odd], disk + 3000, odd, 200 * GIB);
        assert_eq!(r.end % MIB, 0);
        assert_eq!((odd.0 + r.shrunk(r.most)) % MIB, 0);
        assert!(r.shrunk(r.most) >= 200 * GIB);
        // already at its smallest: no room
        assert_eq!(room(&parts, disk, c, 900 * GIB + 100 * MIB).most, 0);
    }

    #[test]
    fn hibernated_as_libntfs_3g_decides() {
        let mut header = vec![0u8; HIBERFILE_HEADER];
        assert!(!hibernated(None), "no hiberfil.sys");
        assert!(!hibernated(Some(&header)), "resumed: zeros");
        header[..4].copy_from_slice(b"HIBR");
        assert!(hibernated(Some(&header)), "Fast Startup or hibernation (Windows 8 and later)");
        header[..4].copy_from_slice(b"hibr");
        assert!(hibernated(Some(&header)));
        header[..4].copy_from_slice(b"wake");
        assert!(!hibernated(Some(&header)));
        assert!(hibernated(Some(&header[..100])), "shorter than 4 KiB");
        assert!(hibernated(Some(b"")));
    }

    /// A restart page as Windows (and the crafted test images, which `ntfs-3g.probe --readwrite` accepts) writes it: 4 KiB
    /// pages, the restart area at 0x30, one client ("NTFS"), the update sequence in place.
    pub fn restart_page_bytes(lsn: i64, (major, minor): (u16, u16), in_use: u16, clean: bool) -> Vec<u8> {
        let mut b = vec![0u8; 4096];
        b[..4].copy_from_slice(b"RSTR");
        b[4..6].copy_from_slice(&0x1Eu16.to_le_bytes());
        b[6..8].copy_from_slice(&9u16.to_le_bytes());
        b[16..20].copy_from_slice(&4096u32.to_le_bytes());
        b[20..24].copy_from_slice(&4096u32.to_le_bytes());
        b[24..26].copy_from_slice(&0x30u16.to_le_bytes());
        b[26..28].copy_from_slice(&minor.to_le_bytes());
        b[28..30].copy_from_slice(&major.to_le_bytes());
        let ra = 0x30;
        b[ra..ra + 8].copy_from_slice(&lsn.to_le_bytes());
        b[ra + 8..ra + 10].copy_from_slice(&1u16.to_le_bytes());
        b[ra + 10..ra + 12].copy_from_slice(&(if in_use == 0xFFFF { 0u16 } else { 0xFFFF }).to_le_bytes());
        b[ra + 12..ra + 14].copy_from_slice(&in_use.to_le_bytes());
        b[ra + 14..ra + 16].copy_from_slice(&(if clean { 2u16 } else { 0 }).to_le_bytes());
        b[ra + 16..ra + 20].copy_from_slice(&(67u32 - 21).to_le_bytes());
        b[ra + 20..ra + 22].copy_from_slice(&0xD0u16.to_le_bytes());
        b[ra + 22..ra + 24].copy_from_slice(&0x30u16.to_le_bytes());
        b[ra + 24..ra + 32].copy_from_slice(&1_339_392i64.to_le_bytes());
        b[ra + 36..ra + 38].copy_from_slice(&0x30u16.to_le_bytes());
        b[ra + 38..ra + 40].copy_from_slice(&0x40u16.to_le_bytes());
        b[ra + 40..ra + 44].copy_from_slice(&1u32.to_le_bytes());
        let c = ra + 0x30;
        b[c..c + 8].copy_from_slice(&lsn.to_le_bytes());
        b[c + 8..c + 16].copy_from_slice(&lsn.to_le_bytes());
        b[c + 16..c + 18].copy_from_slice(&0xFFFFu16.to_le_bytes());
        b[c + 18..c + 20].copy_from_slice(&0xFFFFu16.to_le_bytes());
        b[c + 20..c + 22].copy_from_slice(&1u16.to_le_bytes());
        b[c + 28..c + 32].copy_from_slice(&8u32.to_le_bytes());
        for (i, ch) in "NTFS".encode_utf16().enumerate() {
            b[c + 32 + 2 * i..c + 34 + 2 * i].copy_from_slice(&ch.to_le_bytes());
        }
        b[0x1E..0x20].copy_from_slice(&1u16.to_le_bytes());
        for i in 0..8 {
            b[(i + 1) * 512 - 2..(i + 1) * 512].copy_from_slice(&1u16.to_le_bytes());
        }
        b
    }

    /// A journal's start: two restart pages, then the rest of what is read emptied (0xFF).
    pub fn journal_bytes(first: Vec<u8>, second: Vec<u8>) -> Vec<u8> {
        let mut log = first;
        log.extend(second);
        log.resize(JOURNAL_READ, 0xFF);
        log
    }

    /// Each state written into an image's $LogFile with ntfscp and read back with ntfscat; what ntfs-3g.probe --readwrite said
    /// of that image is in the comment (0 mounts, 14 hibernated or cached, 15 unclean). ntfsresize --info passed every one.
    #[test]
    fn the_journal_as_libntfs_3g_reads_it() {
        let page = restart_page_bytes;
        // 0
        assert_eq!(journal(&journal_bytes(page(0x1000, (1, 1), 0, true), page(0x1000, (1, 1), 0, true))), Journal::Clean);
        // 15: "The disk contains an unclean file system (0, 0)."
        assert_eq!(journal(&journal_bytes(page(0x1000, (1, 1), 0, false), page(0x1000, (1, 1), 0, false))), Journal::Unclean);
        // 14: "Metadata kept in Windows cache, refused to mount."; marked clean or not
        assert_eq!(journal(&journal_bytes(page(0x1000, (2, 0), 0, true), page(0x1000, (2, 0), 0, true))), Journal::FastStart);
        assert_eq!(journal(&journal_bytes(page(0x1000, (2, 0), 0, false), page(0x1000, (2, 0), 0, false))), Journal::FastStart);
        // 0: no client has it open
        assert_eq!(journal(&journal_bytes(page(0x1000, (1, 1), 0xFFFF, false), page(0x1000, (1, 1), 0xFFFF, false))), Journal::Clean);
        // the newer page counts: 15 when the newer is unclean (first or second), 0 when the newer is clean
        assert_eq!(journal(&journal_bytes(page(8192, (1, 1), 0, false), page(4096, (1, 1), 0, true))), Journal::Unclean);
        assert_eq!(journal(&journal_bytes(page(4096, (1, 1), 0, false), page(8192, (1, 1), 0, true))), Journal::Clean);
        assert_eq!(journal(&journal_bytes(page(4096, (1, 1), 0, true), page(8192, (1, 1), 0, false))), Journal::Unclean);
        // as mkntfs makes it, and as ntfsresize leaves it after a shrink: all 0xFF
        assert_eq!(journal(&vec![0xFF; JOURNAL_READ]), Journal::Empty);
        // one restart page only (the second damaged): it alone counts
        let mut damaged = page(9000, (1, 1), 0, true);
        damaged[28] = 7;
        assert_eq!(journal(&journal_bytes(page(4096, (1, 1), 0, false), damaged)), Journal::Unclean);
        // neither empty nor a restart page (zeros), or a version it does not know: no restart page
        assert_eq!(journal(&vec![0; JOURNAL_READ]), Journal::Unknown);
        let mut v3 = page(4096, (1, 1), 0, true);
        v3[28] = 3;
        assert_eq!(journal(&journal_bytes(v3.clone(), v3)), Journal::Unknown);
        // too short to hold two restart pages, or shorter than libntfs-3g's smallest journal (200 KiB) even when emptied
        assert_eq!(journal(&page(4096, (1, 1), 0, true)), Journal::Unknown);
        assert_eq!(journal(&[0xFF; 100]), Journal::Unknown);
        assert_eq!(journal(&vec![0xFF; JOURNAL_READ - 1]), Journal::Unknown);
    }

    /// A restart page libntfs-3g finds inconsistent is passed over as there (so both such pages: no restart page); a page an
    /// incomplete write left is not clean.
    #[test]
    fn a_restart_page_is_checked_as_libntfs_3g_checks_it() {
        let page = || restart_page_bytes(0x1000, (1, 1), 0, true);
        let both = |p: Vec<u8>| journal(&journal_bytes(p.clone(), p));
        assert_eq!(both(page()), Journal::Clean);
        let changed = |at: usize, v: &[u8]| {
            let mut p = page();
            p[at..at + v.len()].copy_from_slice(v);
            p
        };
        // the sequence numbers' bits not matching the journal's size
        assert_eq!(both(changed(0x30 + 16, &47u32.to_le_bytes())), Journal::Unknown);
        // a client list past the clients, or one that loops (client 0 is followed by itself)
        assert_eq!(both(changed(0x30 + 12, &1u16.to_le_bytes())), Journal::Unknown);
        assert_eq!(both(changed(0x60 + 18, &0u16.to_le_bytes())), Journal::Unknown);
        // the first client with one before it
        assert_eq!(both(changed(0x60 + 16, &0u16.to_le_bytes())), Journal::Unknown);
        // a chkdsk LSN on a page chkdsk did not write; the restart area inside the update sequence array
        assert_eq!(both(changed(8, &1i64.to_le_bytes())), Journal::Unknown);
        assert_eq!(both(changed(24, &0x28u16.to_le_bytes())), Journal::Unknown);
        // an incomplete write in the page's fourth block: read, but not clean (ntfs-3g.probe: 15)
        assert_eq!(both(changed(4 * 512 - 2, &7u16.to_le_bytes())), Journal::Unclean);
        // the same with the restart area reaching past the first block: passed over
        let mut long = changed(4 * 512 - 2, &7u16.to_le_bytes());
        long[0x30 + 20..0x30 + 22].copy_from_slice(&0x1F0u16.to_le_bytes());
        assert_eq!(both(long), Journal::Unknown);
        // a page chkdsk wrote, without an update sequence: its chkdsk LSN counts
        let mut chkd = changed(0, b"CHKD");
        chkd[6..8].copy_from_slice(&0u16.to_le_bytes());
        chkd[8..16].copy_from_slice(&0x5000i64.to_le_bytes());
        assert_eq!(both(chkd.clone()), Journal::Clean);
        assert_eq!(journal(&journal_bytes(chkd, restart_page_bytes(0x6000, (1, 1), 0, false))), Journal::Unclean);
    }

    #[test]
    fn windows_folder_at_the_root() {
        assert!(windows_folder("$Recycle.Bin/\nDocuments and Settings/\npagefile.sys\nProgram Files/\nWindows/\n"));
        assert!(windows_folder("WINDOWS/\n"));
        assert!(!windows_folder("data.bin\nWindows.bin\n"), "as ntfsls -F lists the test image: files, no folder");
        assert!(!windows_folder("Windows\n"), "a file called Windows");
        assert!(!windows_folder(""));
    }

    #[test]
    fn every_refusal_says_what_to_do() {
        for r in [Refusal::Dirty, Refusal::Hibernated, Refusal::FastStart, Refusal::Unclean, Refusal::Mounted] {
            assert!(!r.words().is_empty());
        }
        assert!(Refusal::Hibernated.words().contains("powercfg /h off"));
        assert!(Refusal::FastStart.words().contains("Fast Startup"));
        assert!(Refusal::Dirty.words().contains("check its disk"));
        assert_eq!(Refusal::Unreadable("x".into()).words(), "it could not be checked (x)");
    }
}
