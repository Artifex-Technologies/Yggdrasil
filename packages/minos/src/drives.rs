//! The cloud drives that rclone mounts as folders, and what is each one's own: Proton Drive, whose unit comes with Minos, and those that
//! Settings > Cloud storage adds. What is done around their mounts is the same for all of them (held.rs, `minos-cloud`).
//!
//! **Whose files are in the folder.** What is in the folder of a drive that is off goes into the cloud with the next start.
//! ~/ProtonDrive is always the drive's own. For any other drive a person may have chosen a folder that has files of theirs in it, and
//! those are for no cloud. So what is in it is taken only when it was empty under this drive before, which every start notes, or when
//! the drive's unit made it. In every other case nothing is touched, the drive stays off, and the person is told why.
//!
//! **Where rclone keeps its files.** Under the name of the remote, in one cache for all mounts. An alias stands for a folder of another
//! remote, and rclone takes that one's name for it. So its files would be among those of the other drive, and two rclones must not be at
//! work on the same files. An alias therefore gets a cache of its own ([`CloudDrive::own_cache`]), and every other drive stays where it
//! is. What an alias still has in the other place goes along at its start, when no rclone is at work there ([`CloudDrive::take_over`]).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, io};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use yggdrasil_clouddrives::{self as cd, Drive, Kind};

use crate::held::{self, short, Stay, Traits};
use crate::{cloud, fileops, inuse, places};

pub struct CloudDrive {
    /// Its name, its folder, and what a person calls it.
    pub drive: Drive,
    /// As rclone calls it.
    pub remote: String,
    /// The control connection of its mount, which only this account can open.
    pub socket: PathBuf,
    /// Where files wait for it.
    pub places: Vec<PathBuf>,
}

/// In rclone's cache: the caches of the drives that have one of their own, each with the drive's name.
const CACHES: &str = "minos-cloud-caches";

/// The line by which a drive's rclone gets its own cache ([`CloudDrive::set_env`]).
const CACHE_DIR: &str = "RCLONE_CACHE_DIR=";

/// The cache that the drives share, when `dir` is one of a drive alone: the steps of its unit get that one from its environment, too.
pub fn shared_cache(dir: &Path) -> &Path {
    dir.parent().filter(|all| all.ends_with(CACHES)).and_then(Path::parent).unwrap_or(dir)
}

/// The files and their records in the cache `root`.
fn parts(root: &Path, name: &Path) -> (PathBuf, PathBuf) {
    (root.join("vfs").join(name), root.join("vfsMeta").join(name))
}

/// Whether files of the one are among those of the other.
fn meet(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Waits until no drive takes files over, and keeps the others from it. Every start of a drive passes here before its rclone starts: who
/// has the turn and sees that the unit of another drive is off knows that its rclone does not start before the turn ends.
pub fn turn() -> io::Result<fs::File> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
    let file = fs::File::create(Path::new(&run).join("minos-cloud.lock"))?;
    file.lock()?;
    Ok(file)
}

/// What is known of a drive that Settings added, from one start to the next.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Note {
    /// Its folder, and which ones were empty there under it: the one of the last start, and the one that this start took and brings
    /// back when it fails.
    folder: PathBuf,
    empty: Vec<Id>,
    /// The name that rclone's cache has for its files, when that is not the drive's own: an alias stands for a folder of another remote.
    cache: Option<PathBuf>,
    /// Whether "Notes.txt" and "notes.txt" are one file in its cloud.
    fold: bool,
}

/// A folder's number, and the nanosecond it was made in: a new folder may get the number of one that was deleted. The number of its disk
/// says nothing, btrfs gets another one each time it is mounted.
type Id = (u64, u64);

fn id(folder: &Path) -> Option<Id> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(folder).ok()?;
    Some((m.ino(), m.created().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos() as u64))
}

/// The folder a path leads to. One with a drive on it is no link, and that drive may not answer.
fn real(mountinfo: &str, folder: &Path) -> PathBuf {
    if places::mounts(mountinfo).any(|m| m.point == folder) {
        return folder.into();
    }
    folder.canonicalize().unwrap_or_else(|_| folder.into())
}

/// Whether rclone has the drive mounted at its folder.
pub fn mounted(mountinfo: &str, drive: &Drive) -> bool {
    let is = |m: places::Mount| if drive.is_proton() { m.is_proton() } else { m.fstype == "fuse.rclone" };
    places::mounted_at(mountinfo, drive.path()).is_some_and(is)
}

/// Whether the folder `dir` is in a drive whose cloud has one file for "Notes.txt" and "notes.txt", while rclone's mount shows two.
/// What is known of the drives is in `state`.
pub fn fold(state: &Path, mountinfo: &str, dir: &Path) -> bool {
    let dir = real(mountinfo, dir);
    let Some(mount) = places::mount_of(mountinfo, &dir).filter(|m| m.fstype == "fuse.rclone") else { return false };
    if mount.source.split_once(':').is_some_and(|(name, _)| read_note(&note_file(state, name)).fold) {
        return true;
    }
    // rclone calls the mount of an alias by the remote that it stands for
    let notes = fs::read_dir(state).into_iter().flatten().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("minos-drive-"));
    notes.map(|f| read_note(&f.path())).any(|n| n.fold && places::mounted_at(mountinfo, &n.folder).is_some_and(|m| m.point == mount.point))
}

fn note_file(state: &Path, name: &str) -> PathBuf {
    state.join(format!("minos-drive-{name}.json"))
}

fn read_note(file: &Path) -> Note {
    fs::read(file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

/// All cloud drives of this account.
fn all() -> Vec<Drive> {
    let paths = cd::Paths::user();
    let mut drives = cd::load(&paths);
    if cloud::proton_added() {
        drives.push(cd::proton_drive(&paths.home));
    }
    drives
}

/// Whether some rclone of this account has files of this name, or of a folder in it or around it, at work in the cache that the drives
/// share.
fn shared_in_use(name: &Path) -> bool {
    // SAFETY: a plain call
    let (info, me) = (places::mountinfo(), unsafe { libc::geteuid() });
    let apart = all().into_iter().filter_map(CloudDrive::new).filter(CloudDrive::apart);
    let apart: Vec<PathBuf> = apart.filter_map(|d| Some(places::mounted_at(&info, d.folder())?.point)).collect();
    let ours = |m: &places::Mount| m.user.is_none_or(|u| u == me) && !apart.contains(&m.point);
    let all: Vec<PathBuf> = places::mounts(&info).filter(ours).filter_map(|m| m.cached_at()).collect();
    all.iter().any(|at| meet(at, name))
}

/// Whether systemd says of the units of all these drives that they are off. Without an answer they may be on.
fn off(drives: &[Drive]) -> bool {
    let units = cd::units(&cd::Real, drives);
    drives.iter().all(|d| d.unit().and_then(|u| units.get(&u)).is_some_and(|u| ["inactive", "failed"].contains(&&*u.active)))
}

impl CloudDrive {
    pub fn new(drive: Drive) -> Option<CloudDrive> {
        let remote = format!("{}:", drive.name);
        let (socket, places) = if drive.is_proton() {
            (cloud::rc_socket()?, held::waiting_places(drive.path()))
        } else {
            // the last two for what is on another disk. rclone's cache can be a disk of its own, or a link to one
            let places = [
                dirs::data_dir()?.join(cd::WAITING).join(&drive.name),
                real(&places::mountinfo(), drive.path()).with_file_name(format!(".waiting for {}", drive.name)),
                cloud::cache_root()?.join("minos-cloud-waiting").join(&drive.name),
            ];
            (cd::Paths::user().run.join(drive.unit()?).with_extension("sock"), places.to_vec())
        };
        Some(CloudDrive { drive, remote, socket, places })
    }

    pub fn proton() -> Option<CloudDrive> {
        CloudDrive::new(cd::proton_drive(&dirs::home_dir()?))
    }

    /// The drive that a unit mounts, by the unit's name without ".service". None when the list has none, and when the unit is another one
    /// than Settings writes: nobody knows what that one mounts.
    pub fn of_unit(unit: &str) -> Option<CloudDrive> {
        let (paths, unit) = (cd::Paths::user(), format!("{unit}.service"));
        let drive = cd::load(&paths).into_iter().find(|d| !d.is_proton() && d.unit().as_ref() == Some(&unit))?;
        cd::own_unit(&paths, &drive).then(|| CloudDrive::new(drive))?
    }

    pub fn folder(&self) -> &Path {
        self.drive.path()
    }

    /// What its cloud can, when that is known.
    pub fn traits(&self) -> Option<Traits> {
        self.drive.is_proton().then(Traits::proton)
    }

    /// How long systemd gives each step of its unit. Only Proton Drive's sets a time.
    pub fn step(&self) -> Duration {
        Duration::from_secs(if self.drive.is_proton() { 600 } else { 90 })
    }

    /// The control connection of the rclone that asks the cloud before the mount.
    pub fn ahead_socket(&self) -> PathBuf {
        if self.drive.is_proton() {
            self.socket.with_file_name("rclone-proton-ahead.sock")
        } else {
            self.socket.with_extension("ahead.sock")
        }
    }

    /// Settings for the mount's rclone, read by the unit.
    pub fn env_file(&self) -> PathBuf {
        if self.drive.is_proton() {
            self.socket.with_file_name("proton-drive.env")
        } else {
            self.socket.with_extension("env")
        }
    }

    /// Which uploads stayed with the mount's rclone from its last run: `park-uploads` notes them for the steps after it.
    pub fn stay_file(&self) -> PathBuf {
        self.env_file().with_extension("stay")
    }

    pub fn stay(&self) -> Vec<Stay> {
        fs::read(self.stay_file()).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    /// Where `resume-uploads` hears which files the person wants to be sent now ([`crate::uploads::retry`]).
    pub fn wanted_socket(&self) -> PathBuf {
        self.env_file().with_extension("wanted")
    }

    /// Writes them: `more`, and for a drive that Settings added rclone's flags --rc, --rc-addr and --rc-no-auth (a control connection that
    /// only this account can open) and --vfs-handle-caching. Proton Drive's unit has those itself.
    pub fn set_env(&self, more: &str) -> io::Result<()> {
        let addr = self.socket.display();
        let own = format!("RCLONE_RC=true\nRCLONE_RC_ADDR=unix://{addr}\nRCLONE_RC_NO_AUTH=true\nRCLONE_VFS_HANDLE_CACHING=0\n");
        let text = if self.drive.is_proton() { more.into() } else { own + more };
        if text.is_empty() {
            let _ = fs::remove_file(self.env_file());
            return Ok(());
        }
        fs::write(self.env_file(), text)
    }

    pub fn mounted(&self) -> bool {
        mounted(&places::mountinfo(), &self.drive)
    }

    /// Whether some rclone of this account has its files in use: a person may have mounted it elsewhere too.
    fn in_use(&self) -> bool {
        self.mounted() || shared_in_use(Path::new(&self.drive.name))
    }

    /// Whether there is nothing to do before the mount: when it is there already, nothing is in the way, and rclone has its cache in use.
    /// Without Proton Drive's remote the folder is somebody's synced copy, which another program keeps.
    pub fn left_alone(&self) -> bool {
        if self.drive.is_proton() {
            places::mounted_at(&places::mountinfo(), self.folder()).is_some() || !cloud::proton_configured()
        } else {
            self.in_use()
        }
    }

    /// Shows a notification of the drive; false while there is no desktop to show it.
    pub fn tell(&self, text: &str) -> bool {
        // the text can start with a file's name, and that with a "-"
        let args = ["-a", "Minos", "-i", "minos", "--", self.drive.label(), text];
        Command::new("notify-send").args(args).stdin(Stdio::null()).status().is_ok_and(|s| s.success())
    }

    // ---------------------------------------------------------------- what is known of it

    /// None for Proton Drive, of which nothing has to be noted.
    fn note_file(&self) -> Option<PathBuf> {
        (!self.drive.is_proton()).then(|| note_file(&yggdrasil_conf::dirs::state(), &self.drive.name))
    }

    fn note(&self) -> Note {
        self.note_file().map(|f| read_note(&f)).unwrap_or_default()
    }

    fn set_note(&self, note: &Note) {
        if let Some(file) = self.note_file().filter(|_| *note != self.note()) {
            // without it the folder is not known at the next start, and left alone
            let _ = fs::create_dir_all(file.parent().unwrap_or(&file));
            let _ = fs::write(file, serde_json::to_vec(note).unwrap_or_default());
        }
    }

    /// The cache of its own that the drive has when it is an alias. It is kept when the remote is no alias any more: its files are there.
    fn own_cache(&self) -> Option<PathBuf> {
        let own = cloud::cache_root()?.join(CACHES).join(&self.drive.name);
        let apart = || self.drive.provider() == Some("alias") || self.note().cache.is_some() || own.is_dir();
        // as a unit's environment can hold it
        (!self.drive.is_proton() && apart() && own.to_str().is_some() && cd::valid_path(&own)).then_some(own)
    }

    /// The setting for the unit's rclone that gives it this cache.
    pub fn cache_env(&self) -> String {
        self.own_cache().map(|own| format!("{CACHE_DIR}{}\n", own.display())).unwrap_or_default()
    }

    /// Whether the unit's rclone was started with it. An earlier version of this program did not do that, and a unit that somebody changed
    /// does not. The file goes when the unit ends.
    fn apart(&self) -> bool {
        fs::read_to_string(self.env_file()).is_ok_and(|env| env.lines().any(|l| l.starts_with(CACHE_DIR)))
    }

    /// The name that rclone has for its files.
    fn cached_as(&self) -> PathBuf {
        self.note().cache.unwrap_or_else(|| self.drive.name.clone().into())
    }

    /// Where its rclone has its files, and where their records.
    pub fn cache(&self) -> Option<(PathBuf, PathBuf)> {
        let own = self.own_cache().filter(|_| self.apart() || !self.mounted());
        Some(parts(&own.or_else(cloud::cache_root)?, &self.cached_as()))
    }

    /// Where its files were before it got a cache of its own, when it has one: among those of another drive.
    pub(crate) fn before(&self) -> Option<(PathBuf, PathBuf)> {
        self.own_cache()?;
        Some(parts(&cloud::cache_root()?, &self.cached_as()))
    }

    /// The uploads that are still there and that no rclone has at work.
    pub fn left_behind(&self) -> Vec<PathBuf> {
        let free = self.before().filter(|_| !shared_in_use(&self.cached_as()));
        free.map_or(vec![], |(_, records)| held::waiting(&records))
    }

    /// Whether it is not known yet where that is. Its rclone can say it ([`Self::note_cache`]).
    pub fn unknown(&self) -> bool {
        self.own_cache().is_some() && self.note().cache.is_none()
    }

    /// Before the mount: takes the uploads that are still there into the drive's own cache, unless another rclone is at work on them or
    /// about to be. That one sends them to the same place in the cloud. Returns how many stay, and why.
    pub fn take_over(&self) -> (usize, Option<io::Error>) {
        let Some(((data, meta), (own, own_meta))) = self.before().filter(|_| !self.unknown()).zip(self.cache()) else { return (0, None) };
        // without a turn nobody knows what the others do
        let _turn = match turn() {
            Ok(turn) => turn,
            Err(e) => return (self.left_behind().len(), Some(e)),
        };
        let (others, paths) = (self.same_cache(), cd::Paths::user());
        // another alias that Minos starts has a cache of its own, too
        let shares = others.iter().filter(|o| o.own_cache().is_none() || !cd::own_unit(&paths, &o.drive)).map(|o| o.drive.clone());
        let shares: Vec<Drive> = shares.collect();
        if shared_in_use(&self.cached_as()) || !off(&shares) {
            return (0, None);
        }
        let first = !own.exists();
        let stay = held::take_over((&data, &meta), (&own, &own_meta), &self.places);
        // nobody else would ever delete what the drive had there of files that the cloud has
        if first && others.is_empty() && inuse::look(std::slice::from_ref(&data), &[]).users.is_empty() {
            held::forget_copies(&data, &meta);
        }
        stay
    }

    /// Notes what rclone calls its files and what its cloud makes of capitals, once an rclone with the control connection `socket` can say
    /// it. Returns whether it did.
    pub fn note_cache(&self, socket: &Path) -> bool {
        let ask = |fs: &str| cloud::rc_at(socket, "operations/fsinfo", &[("fs", fs.as_ref())], Duration::from_secs(10)).ok();
        let info = self.note_file().and_then(|_| serde_json::from_str::<Value>(&ask(&self.remote)?).ok()).unwrap_or_default();
        let (Some(name), Some(root)) = (info["Name"].as_str(), info["Root"].as_str()) else { return false };
        let cache = Path::new(name).join(root.trim_start_matches('/'));
        let fold = info["Features"]["CaseInsensitive"] == true;
        // (noted for every drive with a cache of its own: then it is known)
        let other = cache != Path::new(&self.drive.name) || self.own_cache().is_some();
        self.set_note(&Note { cache: other.then_some(cache), fold, ..self.note() });
        true
    }

    // ---------------------------------------------------------------- its folder

    /// Notes that the folder is the drive's own, and so is one that a start took from there: it comes back when that one fails, or when
    /// it was cut off and the next one fails.
    fn own_folder(&self) {
        let note = self.note();
        let taken = self.places.iter().filter_map(|p| id(&p.join(held::SAVED))).filter(|id| note.empty.contains(id));
        let empty = taken.chain(id(self.folder())).collect();
        self.set_note(&Note { folder: self.folder().into(), empty, ..note });
    }

    /// Another drive that has the same folder, or one in it or around it.
    fn clash(&self) -> Option<Drive> {
        // ~/ProtonDrive is nobody else's
        if self.drive.is_proton() {
            return None;
        }
        cd::clash(&places::mountinfo(), &all(), &self.drive).cloned()
    }

    /// Why nobody can say that what is in the folder was saved for this drive, and what helps, as the person reads it. None when it was.
    pub fn stranger(&self) -> Option<String> {
        let folder = short(self.folder());
        if let Some(other) = self.clash() {
            return Some(format!(
                "{folder} is also the folder of {}, or one of the two is inside the other. The files in it weren't changed. Remove one of \
                 the two drives and add it again with its own folder.",
                other.label()
            ));
        }
        let info = places::mountinfo();
        let at = real(&info, self.folder());
        if let Some(m) = places::mounts(&info).find(|m| m.point.starts_with(&at)) {
            return Some(format!(
                "The drive's folder has another disk in it, mounted at {}. The files in it weren't changed. Unmount that disk, then \
                 connect the drive again.",
                short(&m.point)
            ));
        }
        if self.drive.is_proton() {
            return None;
        }
        let note = self.note();
        let known = if note.folder == self.folder() {
            id(self.folder()).is_some_and(|id| note.empty.contains(&id))
        } else {
            self.made_by_unit() == Some(true)
        };
        // what a unit that somebody changed by hand mounts there nobody knows
        let own = known && cd::own_unit(&cd::Paths::user(), &self.drive);
        (!own).then(|| {
            format!(
                "{folder} isn't empty, and Minos can't tell if its files are for this drive. They weren't changed. Move them to another \
                 folder, then connect the drive again."
            )
        })
    }

    /// Whether the folder is the standard one, and there only since the unit is. That counts until the first start that notes it: a drive
    /// may be older than this program.
    fn made_by_unit(&self) -> Option<bool> {
        let paths = cd::Paths::user();
        let unit = fs::metadata(paths.units.join(self.drive.unit()?)).ok()?.modified().ok()?;
        // not a link, which leads to somebody else's folder
        let folder = fs::symlink_metadata(self.folder()).ok().filter(fs::Metadata::is_dir)?.created().ok()?;
        Some(self.folder() == cd::default_mount(&paths.home, &self.drive.name) && folder >= unit)
    }

    /// Before the mount: whether what is in the folder may be taken. When not, the person is told why.
    pub fn check_folder(&self) -> io::Result<()> {
        if fs::read_dir(self.folder())?.next().is_some() {
            if let Some(why) = self.stranger() {
                self.stays_off(&why);
                return Err(io::Error::other(why));
            }
        } else if self.clash().is_some() {
            return Ok(());
        }
        if !self.drive.is_proton() {
            self.own_folder();
        }
        Ok(())
    }

    /// Sets aside what was saved in the folder while the drive was off. Returns whether there was anything.
    pub fn take_folder(&self) -> io::Result<bool> {
        // once more: asking the cloud took its time
        self.check_folder()?;
        let taken = held::take_folder(self.folder(), &self.places).inspect_err(|e| {
            self.stays_off(&format!(
                "The files saved in {} while the drive was disconnected can't be set aside: {}. Move them to another folder, then connect \
                 the drive again.",
                short(self.folder()),
                fileops::reason(e)
            ))
        })?;
        if taken {
            self.own_folder();
        }
        self.folder_is_fine();
        Ok(taken)
    }

    /// Where [`cd::why`] finds it.
    fn why_file(&self) -> PathBuf {
        self.env_file().with_extension("why")
    }

    /// How many files were saved in the folder for the drive while it was off.
    pub fn saved_here(&self) -> usize {
        // in this order: a count would walk through what somebody mounted there
        if self.stranger().is_none() {
            held::count(self.folder())
        } else {
            0
        }
    }

    /// It is not for its folder that the drive stays off.
    pub fn folder_is_fine(&self) {
        let _ = fs::remove_file(self.why_file());
    }

    /// The uploads that wait in `data` keep the drive off. When the cloud gave no answer the next try may get one. When this computer
    /// does not let them be set aside only the person can help.
    pub fn uploads_in_the_way(&self, data: &Path, e: &io::Error) {
        if e.raw_os_error().is_none() {
            return self.folder_is_fine();
        }
        self.stays_off(&format!(
            "Files that aren't uploaded yet can't be set aside: {}. They're in {}. The drive stays off so they don't replace anything \
             newer in it.",
            fileops::reason(e),
            short(data)
        ));
    }

    // ---------------------------------------------------------------- a file that is not to be uploaded any more

    /// Moves a file that was set aside for the drive to where the person finds it ([`Self::out`]). Returns where it is.
    pub fn keep_aside(&self, file: &Path) -> io::Result<PathBuf> {
        held::keep_aside(&self.places, file, &self.out())
    }

    /// The same of an upload in rclone's cache. A running rclone can neither be told to let go of it nor be sure to notice that it is gone,
    /// so it is moved only when no rclone has the cache at work, and none can begin to before it is done.
    pub fn keep_cached(&self, rel: &Path) -> io::Result<PathBuf> {
        let _turn = turn()?;
        if self.in_use() || !off(std::slice::from_ref(&self.drive)) {
            return Err(io::Error::other(format!("{} is connected, or about to be", self.drive.label())));
        }
        if shared_in_use(&self.cached_as()) || !off(&self.same_cache().into_iter().map(|o| o.drive).collect::<Vec<_>>()) {
            return Err(io::Error::other("another drive that may have the same files is connected, or about to be"));
        }
        let (data, meta) = self.cache().ok_or(io::ErrorKind::NotFound)?;
        held::keep_cached(&data, &meta, rel, &self.out())
    }

    // ---------------------------------------------------------------- when it is removed

    /// What of [`Self::saved_here`] goes with it.
    fn taken_along(&self) -> usize {
        if self.left_alone() {
            0
        } else {
            self.saved_here()
        }
    }

    /// Where what waits goes when the drive is removed, and what is not to be uploaded any more: a folder in the usual place, or one on
    /// its own disk. None of them is in the folder of a drive, that would send it into its cloud.
    pub fn out(&self) -> Vec<PathBuf> {
        // as the drive's own folder on the disk is named, except Proton Drive's
        let own = if self.drive.is_proton() { self.drive.label() } else { &self.drive.name };
        let name = format!("{own} (not uploaded)");
        let info = places::mountinfo();
        let mut to = vec![cd::default_mount(&cd::Paths::user().home, &name), real(&info, self.folder()).with_file_name(&name)];
        to.extend(cloud::cache_root().map(|c| c.join(&name)));
        let mut drives = all();
        drives.push(self.drive.clone());
        to.retain(|to| cd::clash(&info, &drives, &Drive { name: String::new(), kind: Kind::Folder { path: to.clone() } }).is_none());
        to
    }

    /// How many files are not in the cloud yet, and where they go when the drive is removed.
    pub fn not_in(&self) -> Option<(usize, Vec<PathBuf>)> {
        let (caches, here, out) = (self.caches()?, self.taken_along(), self.out());
        let mut names = held::waiting_names(&self.places);
        let (aside, mut from) = (names.len(), vec![]);
        for (data, meta) in &caches {
            let before = names.len();
            names.extend(held::pending(data, meta).into_iter().map(|p| p.rel));
            from.extend((names.len() > before).then_some(&**data));
        }
        let cached = names.len() - aside;
        let waits = self.places.iter().filter(|p| !held::waiting_names(std::slice::from_ref(*p)).is_empty()).map(PathBuf::as_path);
        let from = waits.chain(from).chain((here > 0).then_some(self.folder()));
        let mut to: Vec<PathBuf> = vec![];
        for dir in from.filter_map(|from| held::out_to(from, &out)) {
            if !to.contains(dir) {
                to.push(dir.clone());
            }
        }
        Some((aside + here + cached, to))
    }

    /// The other drives that have files where this one's are in the cache that all share, or had: one of the two is an alias into the
    /// other. Of an alias that was never on that is not known, and it counts.
    fn same_cache(&self) -> Vec<CloudDrive> {
        let (mine, others) = (self.cached_as(), all().into_iter().filter(|d| d.name != self.drive.name).filter_map(CloudDrive::new));
        others.filter(|o| o.unknown() || meet(&o.cached_as(), &mine)).collect()
    }

    /// The caches whose uploads go with the drive. Those that it has among the files of another drive stay, and go up with that one.
    fn caches(&self) -> Option<Vec<(PathBuf, PathBuf)>> {
        let alone = || self.same_cache().is_empty() && !shared_in_use(&self.cached_as());
        Some([self.cache()?].into_iter().chain(self.before().filter(|_| alone())).collect())
    }

    /// Moves them there, and forgets what is known of the drive: rclone, and this program, would send them into the next one that gets
    /// its name. The copies of what the cloud has are deleted.
    pub fn move_out(&self) -> io::Result<()> {
        if self.in_use() {
            return Err(io::Error::other("it's still connected"));
        }
        let _turn = turn();
        let caches = self.caches().ok_or(io::ErrorKind::NotFound)?;
        if self.taken_along() > 0 {
            held::take_folder(self.folder(), &self.places)?;
        }
        for (data, meta) in &caches {
            held::move_out(data, meta, &self.places, &self.out())?;
        }
        let (data, meta) = &caches[0];
        // (an rclone that somebody started by hand)
        if inuse::look(std::slice::from_ref(data), &[]).users.is_empty() {
            held::forget_copies(data, meta);
        }
        if let Some(own) = self.own_cache() {
            for dir in [data, meta].into_iter().flat_map(|part| part.ancestors().take_while(|d| d.starts_with(&own))) {
                let _ = fs::remove_dir(dir);
            }
        }
        for file in self.note_file().into_iter().chain([self.why_file()]) {
            let _ = fs::remove_file(file);
        }
        Ok(())
    }

    /// Leaves word for Minos and Settings of why the drive stays off ([`cd::why`]), and shows it once, however often systemd tries.
    fn stays_off(&self, why: &str) {
        let (file, shown) = (self.why_file(), format!("{why}\n"));
        // the line has its end once it was shown: right after a login there may be no desktop yet
        if fs::read_to_string(&file).is_ok_and(|text| text == shown) {
            return;
        }
        let _ = fs::write(&file, why);
        if self.tell(why) {
            let _ = fs::write(&file, shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `park-uploads` keeps to it. With a longer one than its unit gives, systemd ends it in the middle at every start.
    #[test]
    fn a_step_has_the_time_that_its_unit_gives() {
        let other = Drive { name: "work".into(), kind: Kind::Remote { provider: "drive".into(), mount: "/nowhere".into() } };
        for (drive, unit) in [
            (cd::proton_drive(Path::new("/nowhere")), include_str!("../data/proton-drive.service")),
            (other, include_str!("../data/yggdrasil-cloud-.service.d/50-minos.conf")),
        ] {
            let time = unit.lines().find_map(|l| l.strip_prefix("TimeoutStartSec=")?.strip_suffix("min")?.parse::<u64>().ok());
            let drive = CloudDrive { drive, remote: String::new(), socket: PathBuf::new(), places: vec![] };
            // what systemd gives when nothing is set
            assert_eq!(drive.step(), Duration::from_secs(time.map_or(90, |min| min * 60)), "{}", drive.drive.label());
        }
    }

    /// Its drive may not answer, and Minos looks after all of them one after the other.
    #[test]
    fn a_folder_with_a_drive_on_it_is_not_asked_where_it_leads() {
        let dir = std::env::temp_dir().join(format!("minos-drives-{}", std::process::id()));
        let (link, there) = (dir.join("work"), dir.join("there"));
        fs::create_dir_all(&there).unwrap();
        std::os::unix::fs::symlink(&there, &link).unwrap();
        assert_eq!(real("", &link), there);
        assert_eq!(real(&format!("40 22 0:98 / {} rw - fuse.rclone work: rw\n", link.display()), &link), link);
        let _ = fs::remove_dir_all(&dir);
    }
}
