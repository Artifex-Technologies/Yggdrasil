//! A file opened out of an archive (a double-click): a copy of it, unpacked as Extract does it (archive.rs), in a fresh folder of
//! its own, so that this very file is opened and never one of the same name out of another archive (YGG-534).
//!
//! What is changed in such a copy never gets into the archive, and the copy goes one day. So it can only be read, and nothing can
//! be saved beside it: a program that is asked to has to offer another place. It can still be forced. So what was put there is
//! written down beside its folder (`N.was`: the file's number, size and time), and when the copies of a Minos that is gone are
//! removed, one that is not as it was is kept.

use std::fs::{self, Metadata, Permissions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::archive::{self, ExtractSpec, Out, Put};
use crate::fileops::{self, Progress};
use crate::hidden;
use crate::listing::human_size;

/// The most a file may unpack to when it is opened from inside an archive: more is refused before anything is unpacked, unless
/// the person allowed this one. Extract has the file guard's own limits.
const OPEN_LIMIT: u64 = 256 << 20;

fn not_too_large(size: u64, x: &ExtractSpec) -> Result<(), String> {
    if size > OPEN_LIMIT && !x.allow_large {
        return Err(format!(
            "it unpacks to {}, too large to open from inside the archive (Extract checks it and unpacks it)",
            human_size(size)
        ));
    }
    Ok(())
}

/// Unpacks the one file `x` names to be opened. `x.dest` holds the folders of all opened copies, each `PID/N`.
pub(crate) fn unpack(guard: Option<&Path>, x: &ExtractSpec, prog: &Progress) -> Result<Out, String> {
    let changed = clear_stale(&x.dest);
    prog.scanning.store(true, Relaxed);
    let list = archive::listing(&x.archive, true, prog)?;
    let file = list.entries.iter().find(|e| !e.is_dir && x.inner == [e.path.as_str()]);
    let size = file.ok_or_else(|| format!("{} is not in the archive", x.inner.join(", ")))?.size;
    // of a .gz it is the last four bytes, whatever they are: the guard counts what really comes out, 7-Zip alone would not stop
    if guard.is_none() || list.kind != "gzip" || !list.stream() {
        not_too_large(size, x)?;
    }
    let dir = fresh(&x.dest).map_err(|e| fileops::reason(&e))?;
    let copy = ExtractSpec { put: Put::Paste, dest: dir.clone(), ..x.clone() };
    let opened = archive::take_out(guard, &copy, prog).and_then(|at| seal(&at, &dir, x).map(|()| at));
    if opened.is_err() {
        remove(&dir);
    }
    // told only now: after a failure the next one finds them again
    opened.map(|at| Out { at, kept: changed.iter().filter_map(|c| keep(c, &x.dest)).collect() })
}

/// A new folder for one opening.
fn fresh(base: &Path) -> std::io::Result<PathBuf> {
    static N: AtomicUsize = AtomicUsize::new(1);
    let mine = base.join(std::process::id().to_string());
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&mine)?;
    loop {
        // a number may be taken: an earlier Minos can have had this process id
        let dir = mine.join(N.fetch_add(1, Relaxed).to_string());
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            made => return made.map(|()| dir),
        }
    }
}

/// Where it is written down what was put into an opening's folder.
fn note_of(dir: &Path) -> PathBuf {
    dir.with_extension("was")
}

fn note(m: &Metadata) -> String {
    format!("{} {} {} {}", m.ino(), m.len(), m.mtime(), m.mtime_nsec())
}

/// Closes an opening's folder: the file in it, and the folder itself, can only be read.
fn seal(file: &Path, dir: &Path, x: &ExtractSpec) -> Result<(), String> {
    let m = fs::symlink_metadata(file).map_err(|e| fileops::reason(&e))?;
    // a link could lead to a file of the person's own, which is not to be touched
    if !m.is_file() || m.nlink() != 1 {
        return Err("it is a link to another file".into());
    }
    // a header can lie about the size
    not_too_large(m.len(), x)?;
    let sealed = fs::write(note_of(dir), note(&m))
        .and_then(|()| fs::set_permissions(file, Permissions::from_mode(0o444)))
        .and_then(|()| fs::set_permissions(dir, Permissions::from_mode(0o500)));
    sealed.map_err(|e| fileops::reason(&e))
}

/// Whether an opening's folder holds just the file that was put there, as it was, or nothing.
fn as_it_was(dir: &Path) -> bool {
    let Ok(mut there) = fs::read_dir(dir) else { return false };
    match (there.next(), there.next()) {
        (None, _) => true,
        (Some(Ok(e)), None) => e.metadata().is_ok_and(|m| fs::read_to_string(note_of(dir)).is_ok_and(|was| was == note(&m))),
        _ => false,
    }
}

fn remove(dir: &Path) {
    let _ = fs::set_permissions(dir, Permissions::from_mode(0o700));
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(note_of(dir));
}

/// The real folders in `dir` (no links).
fn folders(dir: &Path) -> Vec<PathBuf> {
    let there = fs::read_dir(dir).into_iter().flatten().flatten();
    there.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

/// Removes the copies opened by Minos processes that are gone (their folders are named by the process id). What comes back is what
/// is left of them: the folders in which somebody changed or added something.
fn clear_stale(base: &Path) -> Vec<PathBuf> {
    let mut changed = vec![];
    for old in folders(base) {
        let pid = old.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !pid.parse::<u32>().is_ok_and(|p| p != std::process::id()) || Path::new("/proc").join(&pid).exists() {
            continue;
        }
        let before = changed.len();
        for dir in folders(&old) {
            hidden::clean(&dir);
            if as_it_was(&dir) {
                remove(&dir);
            } else {
                changed.push(dir);
            }
        }
        if changed.len() > before {
            continue;
        }
        // a Minos from before YGG-534 put all it opened into this one folder: 7-Zip gave each file the time it has in its archive,
        // so what is newer than the folder was written by somebody
        let made = fs::metadata(&old).and_then(|m| m.created());
        let older = |m: Metadata| m.is_file() && made.as_ref().is_ok_and(|made| m.modified().is_ok_and(|t| t <= *made));
        if fs::read_dir(&old).is_ok_and(|mut there| there.all(|e| e.and_then(|e| e.metadata()).is_ok_and(older))) {
            remove(&old);
        } else {
            changed.push(old);
        }
    }
    changed
}

/// Puts a folder in which somebody changed something out of the way of `clear_stale`, for good, and lets it be written to: where
/// it is.
fn keep(dir: &Path, base: &Path) -> Option<PathBuf> {
    let name = dir.strip_prefix(base).ok()?.to_string_lossy().replace('/', "-");
    let _ = fs::set_permissions(dir, Permissions::from_mode(0o700));
    let kept = fileops::move_to_free_name(dir, base, &format!("kept-{name}")).ok()?;
    let _ = fs::remove_file(note_of(dir));
    // the last one leaves nothing of that Minos
    let _ = dir.parent().map(fs::remove_dir);
    Some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::{script, spec, zip_claiming};
    use crate::scratch::Scratch;
    use std::time::{Duration, SystemTime};

    /// A ZIP `name` in `d` with one file.
    fn zip(d: &Path, name: &str, file: &str, text: &str) -> PathBuf {
        let p = d.join(name);
        fs::write(&p, zip_claiming(file, text.as_bytes(), text.len() as u32)).unwrap();
        p
    }

    /// Opens `file` out of the archive `a` with 7-Zip or the stand-in `guard`: the copies are in `d/open`.
    fn open(d: &Path, guard: Option<&Path>, a: &Path, file: &str) -> Result<Out, String> {
        unpack(guard, &spec(a, &[file], Put::Open, &d.join("open")), &Progress::default())
    }

    /// The names in a folder, in their order.
    fn names(d: &Path) -> Vec<String> {
        let mut n: Vec<_> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    /// YGG-534: a file of the same name out of another archive, and the same one again, is a copy of its own.
    #[test]
    fn two_archives_that_hold_one_name_open_the_right_file() {
        if archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let s = Scratch::new("open-names");
        let (a, b) = (zip(&s.0, "a.zip", "readme.txt", "from a"), zip(&s.0, "b.zip", "readme.txt", "from b"));
        let opened: Vec<_> = [(&a, "from a"), (&b, "from b"), (&a, "from a")]
            .into_iter()
            .map(|(zip, text)| {
                let out = open(&s.0, None, zip, "readme.txt").unwrap();
                assert_eq!(fs::read_to_string(&out.at).unwrap(), text, "{} opened as {}", zip.display(), out.at.display());
                assert!(out.at.ends_with("readme.txt") && out.kept.is_empty());
                out.at
            })
            .collect();
        assert!(opened[0] != opened[1] && opened[0] != opened[2] && opened.iter().all(|f| f.exists()));
    }

    #[test]
    fn the_copy_and_its_folder_can_only_be_read() {
        if archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let s = Scratch::new("open-sealed");
        let f = open(&s.0, None, &zip(&s.0, "a.zip", "docs/note.txt", "n"), "docs/note.txt").unwrap().at;
        let dir = f.parent().unwrap();
        assert_eq!((mode(&f), mode(dir), names(dir)), (0o444, 0o500, vec!["note.txt".to_string()]));
    }

    /// What somebody forced onto the copies of a Minos that is gone since is kept and said once; the others go.
    #[test]
    fn a_copy_that_was_changed_replaced_or_joined_by_another_file_is_kept() {
        if archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let s = Scratch::new("open-kept");
        let a = zip(&s.0, "a.zip", "readme.txt", "from a");
        let (base, gone) = (s.0.join("open"), s.0.join("open/4000000000"));
        let copies: Vec<_> = (0..6).map(|_| open(&s.0, None, &a, "readme.txt").unwrap().at).collect();
        // written over (with as many letters)
        fs::set_permissions(&copies[1], Permissions::from_mode(0o600)).unwrap();
        fs::write(&copies[1], "my own").unwrap();
        for f in &copies[2..] {
            fs::set_permissions(f.parent().unwrap(), Permissions::from_mode(0o700)).unwrap();
        }
        // saved the way editors do it: a new file takes the name, here even with the time of the old one
        let new = copies[2].with_extension("new");
        fs::write(&new, "new  a").unwrap();
        let time = fs::metadata(&copies[2]).unwrap().modified().unwrap();
        fs::File::options().write(true).open(&new).unwrap().set_modified(time).unwrap();
        fs::rename(&new, &copies[2]).unwrap();
        // one beside it, before and after it in the folder's own order
        for f in &copies[3..5] {
            fs::write(f.with_file_name("mine.txt"), "mine").unwrap();
        }
        fs::rename(&copies[4], &new).unwrap();
        fs::rename(&new, &copies[4]).unwrap();
        // taken away
        fs::remove_file(&copies[5]).unwrap();
        fs::rename(base.join(std::process::id().to_string()), &gone).unwrap();
        // and copies of a Minos that runs are left alone
        let runs = base.join(std::os::unix::process::parent_id().to_string()).join("1");
        fs::create_dir_all(&runs).unwrap();
        // a failure says nothing of them
        assert!(open(&s.0, None, &a, "gone.txt").is_err());
        let out = open(&s.0, None, &a, "readme.txt").unwrap();
        let mut texts: Vec<_> =
            out.kept.iter().map(|k| names(k).iter().map(|n| fs::read_to_string(k.join(n)).unwrap()).collect::<Vec<_>>()).collect();
        texts.sort();
        assert_eq!(texts, [vec!["mine", "from a"], vec!["mine", "from a"], vec!["my own"], vec!["new  a"]]);
        assert!(out.kept.iter().all(|k| k.starts_with(&base) && mode(k) == 0o700), "they can be worked with: {:?}", out.kept);
        assert!(!gone.exists() && runs.exists());
        // said once, and never cleared later
        let again = open(&s.0, None, &a, "readme.txt").unwrap();
        assert!(again.kept.is_empty() && out.kept.iter().all(|k| k.exists()), "{again:?}");
    }

    /// Minos before YGG-534 put all it opened straight into the folder with its process id.
    #[test]
    fn the_folder_of_an_older_minos_is_kept_when_something_in_it_is_newer() {
        if archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let s = Scratch::new("open-older");
        let base = s.0.join("open");
        for (pid, time) in
            [("4000000001", SystemTime::now() - Duration::from_secs(3600)), ("4000000002", SystemTime::now() + Duration::from_secs(5))]
        {
            fs::create_dir_all(base.join(pid)).unwrap();
            fs::File::create(base.join(pid).join("readme.txt")).unwrap().set_modified(time).unwrap();
        }
        // a link named like one is never followed
        fs::create_dir_all(s.0.join("mine")).unwrap();
        std::os::unix::fs::symlink(s.0.join("mine"), base.join("4000000003")).unwrap();
        let out = open(&s.0, None, &zip(&s.0, "a.zip", "a", "a"), "a").unwrap();
        assert_eq!(out.kept, [base.join("kept-4000000002")]);
        assert!(!base.join("4000000001").exists() && s.0.join("mine").exists() && base.join("4000000003").is_symlink());
    }

    /// Minos before YGG-534 refused these too, by the archive's listing and by what came out.
    #[test]
    fn a_file_too_large_to_open_is_refused_and_nothing_of_it_stays() {
        if archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let s = Scratch::new("open-limit");
        let big = s.0.join("big.zip");
        fs::write(&big, zip_claiming("huge.bin", b"hello", 1 << 30)).unwrap();
        let e = open(&s.0, None, &big, "huge.bin").unwrap_err();
        assert_eq!(e, "it unpacks to 1.0 GB, too large to open from inside the archive (Extract checks it and unpacks it)");
        assert!(!s.0.join("open").exists(), "nothing was unpacked");
        // what comes out is larger than the listing says; Allow lets it through
        let huge = "#!/bin/sh\n[ \"$1\" = extract ] || exit 9\nfor last; do :; done\nmkdir \"$last\" && truncate -s 300M \"$last/a\"\necho \"{\\\"files\\\":[{\\\"path\\\":\\\"$last/a\\\"}],\\\"refused\\\":null}\"\n";
        let (guard, a) = (script(&s.0, "huge", huge), zip(&s.0, "a.zip", "a", "a"));
        let e = open(&s.0, Some(&guard), &a, "a").unwrap_err();
        assert!(e.starts_with("it unpacks to 300 MB, too large"), "{e}");
        let mine = s.0.join("open").join(std::process::id().to_string());
        assert_eq!(names(&mine), [""; 0]);
        let x = ExtractSpec { allow_large: true, ..spec(&a, &["a"], Put::Open, &s.0.join("open")) };
        assert_eq!(fs::metadata(unpack(Some(&guard), &x, &Progress::default()).unwrap().at).unwrap().len(), 300 << 20);
    }

    /// The size 7-Zip lists for a .gz is its last four bytes, whatever they are. Heimdall counts what really comes out.
    #[test]
    fn the_size_a_gz_claims_refuses_nothing() {
        let s = Scratch::new("open-gz-size");
        if archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let a = s.0.join("garb.txt.gz");
        let made = "echo text | gzip -n > \"$0\" && printf 'garbage!abcd' >> \"$0\"";
        assert!(std::process::Command::new("sh").args(["-c", made]).arg(&a).status().unwrap().success());
        let guard = crate::archive::tests::one_file_guard(&s.0);
        let at = open(&s.0, Some(&guard), &a, "garb.txt").unwrap().at;
        assert!(at.ends_with("garb.txt"), "{}", at.display());
    }

    /// A link that comes out is not opened, and what it leads to stays as it is.
    #[test]
    fn a_link_out_of_an_archive_is_not_opened() {
        if archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let s = Scratch::new("open-link");
        let mine = s.0.join("mine.txt");
        fs::write(&mine, "mine").unwrap();
        fs::set_permissions(&mine, Permissions::from_mode(0o640)).unwrap();
        let a = zip(&s.0, "a.zip", "a", "a");
        for how in ["ln -s", "ln"] {
            let body = format!(
                "#!/bin/sh\n[ \"$1\" = extract ] || exit 9\nfor last; do :; done\nmkdir \"$last\" && {how} '{}' \"$last/a\"\necho \"{{\\\"files\\\":[{{\\\"path\\\":\\\"$last/a\\\"}}],\\\"refused\\\":null}}\"\n",
                mine.display()
            );
            let e = open(&s.0, Some(&script(&s.0, "link", &body)), &a, "a").unwrap_err();
            assert_eq!(e, "it is a link to another file", "{how}");
            assert_eq!((mode(&mine), fs::read_to_string(&mine).unwrap().as_str()), (0o640, "mine"));
        }
    }
}
