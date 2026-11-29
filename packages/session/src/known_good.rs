//! The kept copy: the desktop's core programs as they last worked, for Safe Mode (yggdrasil-safe, `safe.rs`).
//!
//! A session notes which installed program files it started with, and when the desktop has run ten minutes with them it marks
//! them good: one line for each program in the person's `~/.local/state/yggdrasil/desktop-proven` (the name, the file's
//! inode, size and time: an update writes new files, so the line no longer fits). Right before the package manager replaces
//! one of the programs, its hook runs `yggdrasil-safe keep --if-proven` as root: when the installed files are the ones somebody
//! marked, they are copied to `/var/lib/yggdrasil/known-good/usr/bin` (root's; written beside it and swapped in, so a copy is
//! whole or not there). So the copy is always the last set a person really used, never an update nobody has run.
//!
//! What a session writes is only compared: nothing is run or copied from it. A mark that lies can only make root keep the
//! installed package files a little early.

use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The desktop's core programs: what Safe Mode runs from the kept copy.
pub const CORE: [&str; 11] = [
    "yggdrasil-compositor",
    "yggdrasil-compositor-session",
    "yggdrasil-panel",
    "yggdrasil-panelctl",
    "yggdrasil-idle",
    "yggdrasil-lock",
    "yggdrasil-polkit",
    "yggdrasil-settings",
    "yggdrasil-greeter",
    "yggdrasil-logout",
    "yggdrasil-safe",
];
/// Without it there is no desktop to keep.
pub const COMPOSITOR: &str = "yggdrasil-compositor";
/// Where the packages put the programs.
pub const INSTALLED: &str = "/usr/bin";
/// The kept copy (root's).
pub const KEPT: &str = "/var/lib/yggdrasil/known-good";
/// A person's mark, under their home folder.
pub const MARK: &str = ".local/state/yggdrasil/desktop-proven";
/// A mark is a few hundred bytes; anything longer is not one.
const MARK_MAX: u64 = 16 * 1024;

/// One program file as it is on the disk now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id {
    pub name: String,
    pub ino: u64,
    pub size: u64,
    pub secs: i64,
    pub nanos: i64,
}

/// The core programs in `dir` (plain files only), in `CORE`'s order.
pub fn identities(dir: &Path) -> Vec<Id> {
    CORE.iter()
        .filter_map(|name| {
            let m = std::fs::symlink_metadata(dir.join(name)).ok().filter(|m| m.is_file())?;
            Some(Id { name: name.to_string(), ino: m.ino(), size: m.size(), secs: m.mtime(), nanos: m.mtime_nsec() })
        })
        .collect()
}

pub fn mark_text(ids: &[Id]) -> String {
    ids.iter().map(|i| format!("{} {} {} {} {}\n", i.name, i.ino, i.size, i.secs, i.nanos)).collect()
}

/// A mark's lines; anything that is not `NAME INODE SIZE SECONDS NANOSECONDS` for a core program is skipped.
pub fn parse_mark(text: &str) -> Vec<Id> {
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split(' ').collect();
            if w.len() != 5 || !CORE.contains(&w[0]) {
                return None;
            }
            Some(Id {
                name: w[0].into(),
                ino: w[1].parse().ok()?,
                size: w[2].parse().ok()?,
                secs: w[3].parse().ok()?,
                nanos: w[4].parse().ok()?,
            })
        })
        .collect()
}

/// The installed programs are the ones marked: the compositor is there and every one of them is in the mark as it is now.
pub fn proven(installed: &[Id], mark: &[Id]) -> bool {
    installed.iter().any(|i| i.name == COMPOSITOR) && installed.iter().all(|i| mark.contains(i))
}

/// A session marks the programs it ran with (written beside and renamed, so a mark is whole or the old one).
pub fn write_mark(home: &Path, ids: &[Id]) -> io::Result<()> {
    let path = home.join(MARK);
    let dir = path.parent().unwrap_or(home);
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".desktop-proven.{}", std::process::id()));
    std::fs::write(&tmp, mark_text(ids))?;
    std::fs::rename(&tmp, &path)
}

/// The mark of the account `uid` whose home folder is `home`, read as root may read it: a plain file of that account, never a
/// link, a pipe or another account's file, and no longer than a mark is.
pub fn read_mark(home: &Path, uid: u32) -> Option<Vec<Id>> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(home.join(MARK)).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.uid() != uid || m.len() > MARK_MAX {
        return None;
    }
    let mut text = String::new();
    f.take(MARK_MAX).read_to_string(&mut text).ok()?;
    Some(parse_mark(&text))
}

/// The people's accounts of a passwd file (ids 1000 to 59999, as the system gives them out) and their home folders.
pub fn users_in(passwd: &str) -> Vec<(u32, PathBuf)> {
    passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            let home = PathBuf::from(f.get(5)?);
            ((1000..60000).contains(&uid) && home.is_absolute()).then_some((uid, home))
        })
        .collect()
}

/// Somebody marked the installed programs.
pub fn proven_by_someone(installed: &[Id], users: &[(u32, PathBuf)]) -> bool {
    users.iter().any(|(uid, home)| read_mark(home, *uid).is_some_and(|mark| proven(installed, &mark)))
}

/// The kept copy's programs.
pub fn bin(kept: &Path) -> PathBuf {
    kept.join("usr/bin")
}

/// How a copy came to be kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// A session marked the programs good and the package manager's hook kept them.
    Proven,
    /// An administrator kept the installed programs (`yggdrasil-safe keep`).
    ByHand,
}

/// The kept copy, as its note describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// Seconds since 1970.
    pub when: u64,
    pub how: How,
    pub programs: Vec<String>,
}

/// The kept copy already holds the programs installed in `installed` (the same names, sizes and times): nothing to copy.
pub fn same(installed: &Path, kept: &Path) -> bool {
    let key = |ids: Vec<Id>| ids.into_iter().map(|i| (i.name, i.size, i.secs, i.nanos)).collect::<Vec<_>>();
    let have = key(identities(&bin(kept)));
    !have.is_empty() && have == key(identities(installed))
}

/// Copy the core programs installed in `installed` to the kept copy `kept`: written whole beside it, then swapped in. The
/// number of programs kept.
pub fn keep(installed: &Path, kept: &Path, how: How, now: u64) -> io::Result<usize> {
    let ids = identities(installed);
    if !ids.iter().any(|i| i.name == COMPOSITOR) {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no {COMPOSITOR} in {}", installed.display())));
    }
    let beside = |end: &str| {
        let mut name = kept.file_name().unwrap_or_default().to_os_string();
        name.push(end);
        kept.with_file_name(name)
    };
    let (new, old) = (beside(".new"), beside(".old"));
    for leftover in [&new, &old] {
        if leftover.symlink_metadata().is_ok() {
            std::fs::remove_dir_all(leftover)?;
        }
    }
    let dirs = |p: &Path| std::fs::DirBuilder::new().recursive(true).mode(0o755).create(p);
    dirs(&bin(&new))?;
    for id in &ids {
        let (from, to) = (installed.join(&id.name), bin(&new).join(&id.name));
        std::fs::copy(&from, &to)?;
        let f = std::fs::OpenOptions::new().write(true).open(&to)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        f.set_modified(std::fs::metadata(&from)?.modified()?)?;
        f.sync_all()?;
    }
    let how = match how {
        How::Proven => "proven",
        How::ByHand => "by hand",
    };
    let mut note = std::fs::File::create(new.join("kept"))?;
    write!(note, "when = {now}\nhow = {how}\n")?;
    note.sync_all()?;
    let was = kept.symlink_metadata().is_ok();
    if was {
        std::fs::rename(kept, &old)?;
    }
    std::fs::rename(&new, kept)?;
    if let Some(parent) = kept.parent() {
        let _ = std::fs::File::open(parent).and_then(|d| d.sync_all());
    }
    if was {
        let _ = std::fs::remove_dir_all(&old);
    }
    Ok(ids.len())
}

/// A folder or file that only `owner` can change.
fn only_owners(p: &Path, owner: u32, dir: bool) -> bool {
    p.symlink_metadata().is_ok_and(|m| (if dir { m.is_dir() } else { m.is_file() }) && m.uid() == owner && m.mode() & 0o022 == 0)
}

/// The kept copy when it can be trusted: its folders and every program in it are `owner`'s (root's) alone to change, and the
/// compositor is among them. Anything else is treated as no copy.
pub fn kept(kept: &Path, owner: u32) -> Option<Kept> {
    let bin = bin(kept);
    if ![kept, &kept.join("usr"), &bin].into_iter().all(|d| only_owners(d, owner, true)) {
        return None;
    }
    let mut programs = vec![];
    for e in std::fs::read_dir(&bin).ok()? {
        let e = e.ok()?;
        if !only_owners(&e.path(), owner, false) {
            return None;
        }
        programs.push(e.file_name().to_string_lossy().into_owned());
    }
    programs.sort();
    if !programs.iter().any(|p| p == COMPOSITOR) {
        return None;
    }
    let note = std::fs::read_to_string(kept.join("kept")).unwrap_or_default();
    let field = |key: &str| note.lines().find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix('=').map(|v| v.trim().to_string()));
    Some(Kept {
        when: field("when").and_then(|w| w.parse().ok()).unwrap_or(0),
        how: if field("how").as_deref() == Some("proven") { How::Proven } else { How::ByHand },
        programs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("known-good-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn me() -> u32 {
        // SAFETY: getuid cannot fail
        unsafe { libc::getuid() }
    }
    /// An installed desktop: three of the core programs and one that is not core.
    fn installed(d: &Path, version: &str) -> PathBuf {
        let bin = d.join("installed");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["yggdrasil-compositor", "yggdrasil-panel", "yggdrasil-lock", "yggdrasil-calculator"] {
            let p = bin.join(name);
            let _ = std::fs::remove_file(&p);
            std::fs::write(&p, format!("{name} {version}")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }

    #[test]
    fn a_mark_fits_the_files_it_was_made_from_and_no_others() {
        let d = dir("mark");
        let bin = installed(&d.0, "one");
        let ids = identities(&bin);
        assert_eq!(ids.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["yggdrasil-compositor", "yggdrasil-panel", "yggdrasil-lock"]);
        assert_eq!(parse_mark(&mark_text(&ids)), ids);
        assert!(proven(&ids, &ids));
        // an update writes new files: the old mark no longer fits
        let updated = identities(&installed(&d.0, "two, longer"));
        assert!(!proven(&updated, &ids));
        // one program replaced is enough
        let mut one_new = ids.clone();
        one_new[1].ino += 1;
        assert!(!proven(&one_new, &ids));
        // a mark may hold more than is installed, never less
        assert!(proven(&ids[..2], &ids));
        assert!(!proven(&ids, &ids[..2]));
        // no compositor: nothing a desktop could be proven with
        assert!(!proven(&ids[1..], &ids));
        assert!(!proven(&[], &ids));
    }

    /// The package manager's hook (safe/yggdrasil-safe-keep.hook) fires for every core program, and for nothing else.
    #[test]
    fn the_hook_watches_the_core_programs() {
        let hook = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/safe/yggdrasil-safe-keep.hook")).unwrap();
        let targets: Vec<&str> = hook.lines().filter_map(|l| l.strip_prefix("Target = usr/bin/")).collect();
        assert_eq!(targets, CORE);
        assert!(hook.contains("When = PreTransaction\n") && hook.contains("Exec = /usr/bin/yggdrasil-safe keep --if-proven\n"));
        assert!(!hook.contains("AbortOnFail"), "an update never stops for it");
    }

    #[test]
    fn a_mark_is_only_lines_about_core_programs() {
        let text =
            "yggdrasil-panel 7 100 5 6\nrm -rf / 1 2 3 4\nyggdrasil-calculator 1 2 3 4\nyggdrasil-lock x 2 3 4\n\nyggdrasil-lock 1 2 3\n";
        assert_eq!(parse_mark(text), [Id { name: "yggdrasil-panel".into(), ino: 7, size: 100, secs: 5, nanos: 6 }]);
    }

    #[test]
    fn a_mark_is_read_only_from_the_accounts_own_plain_file() {
        let d = dir("read");
        let ids = identities(&installed(&d.0, "one"));
        let home = d.0.join("home");
        write_mark(&home, &ids).unwrap();
        assert_eq!(read_mark(&home, me()), Some(ids.clone()));
        assert_eq!(read_mark(&home, me() + 1), None, "another account's file is no mark of this one");
        assert!(proven_by_someone(&ids, &[(me() + 1, d.0.join("nobody")), (me(), home.clone())]));
        assert!(!proven_by_someone(&ids, &[(me() + 1, home.clone())]));
        // a link is never followed
        let linked = d.0.join("linked");
        std::fs::create_dir_all(linked.join(MARK).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(home.join(MARK), linked.join(MARK)).unwrap();
        assert_eq!(read_mark(&linked, me()), None);
        // nor is something far longer than a mark
        std::fs::write(home.join(MARK), "yggdrasil-panel 7 100 5 6\n".repeat(2000)).unwrap();
        assert_eq!(read_mark(&home, me()), None);
        assert_eq!(read_mark(&d.0.join("nobody"), me()), None);
    }

    #[test]
    fn the_peoples_accounts_of_a_passwd_file() {
        let passwd = "root:x:0:0::/root:/usr/bin/bash\ngreeter:x:961:961::/var/lib/greeter:/usr/bin/nologin\n\
                      ann:x:1000:1000:Ann:/home/ann:/usr/bin/fish\nbob:x:1001:1001::relative:/bin/sh\n\
                      nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin\nbroken line\n";
        assert_eq!(users_in(passwd), [(1000, PathBuf::from("/home/ann"))]);
    }

    #[test]
    fn keeping_copies_the_core_programs_whole_and_swaps_them_in() {
        let d = dir("keep");
        let bin_one = installed(&d.0, "one");
        let kept_dir = d.0.join("var/known-good");
        std::fs::create_dir_all(kept_dir.parent().unwrap()).unwrap();
        assert_eq!(kept(&kept_dir, me()), None, "no copy yet");
        assert!(!same(&bin_one, &kept_dir));
        assert_eq!(keep(&bin_one, &kept_dir, How::Proven, 1_700_000_000).unwrap(), 3);
        let k = kept(&kept_dir, me()).unwrap();
        assert_eq!((k.when, k.how), (1_700_000_000, How::Proven));
        assert_eq!(k.programs, ["yggdrasil-compositor", "yggdrasil-lock", "yggdrasil-panel"], "the calculator is no core program");
        assert_eq!(std::fs::read_to_string(bin(&kept_dir).join("yggdrasil-panel")).unwrap(), "yggdrasil-panel one");
        assert!(same(&bin_one, &kept_dir), "kept with the files' times, so the next update has nothing to copy");
        // the update: other files installed; the copy still holds what worked, until it is kept again
        installed(&d.0, "two, broken");
        assert!(!same(&bin_one, &kept_dir));
        assert_eq!(std::fs::read_to_string(bin(&kept_dir).join("yggdrasil-compositor")).unwrap(), "yggdrasil-compositor one");
        // a half-made copy left beside it (a power cut) is in nobody's way
        std::fs::create_dir_all(d.0.join("var/known-good.new/usr/bin")).unwrap();
        std::fs::write(d.0.join("var/known-good.new/usr/bin/yggdrasil-compositor"), "half").unwrap();
        // a program the system no longer has leaves the copy too
        std::fs::remove_file(bin_one.join("yggdrasil-lock")).unwrap();
        assert_eq!(keep(&bin_one, &kept_dir, How::ByHand, 1_700_000_100).unwrap(), 2);
        let k = kept(&kept_dir, me()).unwrap();
        assert_eq!((k.when, k.how), (1_700_000_100, How::ByHand));
        assert_eq!(k.programs, ["yggdrasil-compositor", "yggdrasil-panel"]);
        assert_eq!(std::fs::read_to_string(bin(&kept_dir).join("yggdrasil-compositor")).unwrap(), "yggdrasil-compositor two, broken");
        assert!(!d.0.join("var/known-good.new").exists() && !d.0.join("var/known-good.old").exists());
        // nothing to keep without a compositor, and the copy there stays
        std::fs::remove_file(bin_one.join("yggdrasil-compositor")).unwrap();
        assert!(keep(&bin_one, &kept_dir, How::ByHand, 1_700_000_200).is_err());
        assert_eq!(kept(&kept_dir, me()).unwrap().when, 1_700_000_100);
    }

    #[test]
    fn a_copy_others_could_change_is_no_copy() {
        let d = dir("trust");
        let bin_one = installed(&d.0, "one");
        let kept_dir = d.0.join("known-good");
        keep(&bin_one, &kept_dir, How::Proven, 1).unwrap();
        assert!(kept(&kept_dir, me()).is_some());
        assert_eq!(kept(&kept_dir, me() + 1), None, "not the owner's");
        let panel = bin(&kept_dir).join("yggdrasil-panel");
        std::fs::set_permissions(&panel, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert_eq!(kept(&kept_dir, me()), None, "a program its group may write");
        std::fs::set_permissions(&panel, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(bin(&kept_dir), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(kept(&kept_dir, me()), None, "a folder anyone may write");
        std::fs::set_permissions(bin(&kept_dir), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_file(&panel).unwrap();
        std::os::unix::fs::symlink("/usr/bin/true", &panel).unwrap();
        assert_eq!(kept(&kept_dir, me()), None, "a link in place of a program");
    }
}
