//! The pictures on offer for the wallpaper: what is in the built-in folders and in my own. The folders are read on threads, for one can
//! be on a drive that does not answer, and the bar and the dock go on meanwhile. What was found the last time is offered until a
//! folder has answered.
//!
//! Each folder of mine has a thread of its own, and never two: one that hangs costs one thread and holds up no other folder.

use calloop::channel::Sender;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yggdrasil_conf::wallpapers::{self, Settings};

/// What a folder has: its pictures, each with its name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Has {
    /// It is there at all.
    pub there: bool,
    pub pictures: Vec<(PathBuf, String)>,
}

/// A thread has read a folder.
pub struct Read(PathBuf, Has);

type ReadFolder = dyn Fn(&Path) -> Has + Send + Sync;

#[derive(Default)]
struct Folder {
    has: Option<Has>,
    /// A thread is at it.
    busy: bool,
    /// It was asked for again meanwhile, and may have changed.
    again: bool,
}

pub struct Offered {
    tell: Sender<Read>,
    read: Arc<ReadFolder>,
    folders: HashMap<PathBuf, Folder>,
}

fn read(dir: &Path) -> Has {
    let name = |p: PathBuf| (p.clone(), yggdrasil_conf::wallfacts::name(&p));
    Has { there: dir.is_dir(), pictures: wallpapers::pictures_in(dir).into_iter().map(name).collect() }
}

impl Offered {
    pub fn new(tell: Sender<Read>) -> Offered {
        Offered { tell, read: Arc::new(read), folders: HashMap::new() }
    }

    /// Has the folders read again: all of them, or those of the slideshow.
    pub fn look(&mut self, conf: &Settings, slideshow: bool) {
        let (built_in, mine) = wallpapers::folders(conf, slideshow);
        if !slideshow {
            // (one that is not mine any more goes when it has answered)
            self.folders.retain(|dir, f| f.busy || built_in.contains(dir) || mine.contains(dir));
        }
        self.ask(built_in);
        mine.into_iter().for_each(|dir| self.ask(vec![dir]));
    }

    /// Has these read, one after the other.
    fn ask(&mut self, mut dirs: Vec<PathBuf>) {
        dirs.retain(|dir| {
            let f = self.folders.entry(dir.clone()).or_default();
            f.again |= f.busy;
            !std::mem::replace(&mut f.busy, true)
        });
        if dirs.is_empty() {
            return;
        }
        let (read, tell, asked) = (self.read.clone(), self.tell.clone(), dirs.clone());
        let thread = std::thread::Builder::new().name("wallpapers".into()).spawn(move || {
            for dir in dirs {
                let has = read(&dir);
                let _ = tell.send(Read(dir, has));
            }
        });
        if thread.is_err() {
            self.folders.iter_mut().filter(|(dir, _)| asked.contains(dir)).for_each(|(_, f)| f.busy = false);
        }
    }

    /// Takes in what a thread has read. True when that is something else than before.
    pub fn hear(&mut self, Read(dir, has): Read) -> bool {
        let Some(f) = self.folders.get_mut(&dir) else { return false };
        f.busy = false;
        let new = f.has.as_ref() != Some(&has);
        f.has = Some(has);
        if std::mem::take(&mut f.again) {
            self.ask(vec![dir]);
        }
        new
    }

    /// Whether every folder of the slideshow has answered.
    pub fn slideshow_is_read(&self, conf: &Settings) -> bool {
        let (built_in, mine) = wallpapers::folders(conf, true);
        built_in.iter().chain(&mine).all(|dir| self.folders.get(dir).is_some_and(|f| !f.busy))
    }

    /// The pictures of all folders, with their names.
    pub fn pictures(&self, conf: &Settings) -> (Vec<PathBuf>, Vec<String>) {
        let all = wallpapers::pictures_by(conf, false, |dir| self.of(dir, true));
        let has = self.folders.values().filter_map(|f| f.has.as_ref());
        let names: HashMap<&Path, &str> = has.flat_map(|h| &h.pictures).map(|(p, name)| (p.as_path(), name.as_str())).collect();
        let named = all.iter().map(|p| names.get(p.as_path()).copied().unwrap_or_default().to_string()).collect();
        (all, named)
    }

    /// The pictures the slideshow may take now: none from a folder that does not answer.
    pub fn slideshow(&self, conf: &Settings) -> Vec<PathBuf> {
        wallpapers::pictures_by(conf, true, |dir| self.of(dir, false))
    }

    fn of(&self, dir: &Path, busy: bool) -> Vec<PathBuf> {
        let has = self.folders.get(dir).filter(|f| busy || !f.busy).and_then(|f| f.has.as_ref());
        has.map(|h| h.pictures.iter().map(|(p, _)| p.clone()).collect()).unwrap_or_default()
    }

    /// Those of my folders that were not there the last time.
    pub fn gone(&self, conf: &Settings) -> Vec<PathBuf> {
        let gone = |dir: &&PathBuf| self.folders.get(*dir).is_some_and(|f| f.has.as_ref().is_some_and(|h| !h.there));
        conf.folders.iter().filter(gone).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    /// Folders that answer when the test says so.
    #[derive(Default)]
    struct Drives {
        /// What each has; one that is not here does not answer.
        has: Mutex<HashMap<PathBuf, Has>>,
        more: Condvar,
        asked: Mutex<Vec<PathBuf>>,
    }

    impl Drives {
        fn read(&self, dir: &Path) -> Has {
            self.asked.lock().unwrap().push(dir.into());
            let has = self.has.lock().unwrap();
            self.more.wait_while(has, |has| !has.contains_key(dir)).unwrap().get(dir).unwrap().clone()
        }

        fn answer(&self, dir: &str, pictures: &[&str]) {
            let pictures = pictures.iter().map(|p| (Path::new(dir).join(p), p.to_uppercase())).collect();
            self.has.lock().unwrap().insert(dir.into(), Has { there: true, pictures });
            self.more.notify_all();
        }

        fn asked(&self, dir: &str) -> usize {
            self.asked.lock().unwrap().iter().filter(|d| *d == Path::new(dir)).count()
        }
    }

    struct Test {
        drives: Arc<Drives>,
        offered: Offered,
        news: calloop::channel::Channel<Read>,
        conf: Settings,
    }

    impl Test {
        /// With these folders of mine, and no built-in ones.
        fn new(mine: &[&str]) -> Test {
            let drives = Arc::new(Drives::default());
            let (tell, news) = calloop::channel::channel();
            let reads = drives.clone();
            let offered = Offered { read: Arc::new(move |dir| reads.read(dir)), ..Offered::new(tell) };
            for dir in wallpapers::folders(&Settings::default(), false).0 {
                drives.has.lock().unwrap().insert(dir, Has::default());
            }
            let conf = Settings { folders: mine.iter().map(PathBuf::from).collect(), slideshow: true, ..Settings::default() };
            Test { drives, offered, news, conf }
        }

        /// Hears what comes until `so`.
        fn until(&mut self, what: &str, so: impl Fn(&Test) -> bool) {
            let start = Instant::now();
            while !so(self) {
                match self.news.try_recv() {
                    Ok(read) => drop(self.offered.hear(read)),
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
                assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            }
        }

        fn names(&self) -> Vec<String> {
            self.offered.pictures(&self.conf).1
        }
    }

    /// YGG-647: a folder on a drive that does not answer.
    #[test]
    fn a_folder_that_never_answers_holds_up_nothing() {
        let mut t = Test::new(&["/net", "/near"]);
        t.drives.answer("/near", &["a.png", "b.png"]);
        let start = Instant::now();
        t.offered.look(&t.conf, false);
        for _ in 0..50 {
            t.offered.look(&t.conf, false);
        }
        assert!(start.elapsed() < Duration::from_secs(5), "it waits for the drive");
        t.until("the other folder is read", |t| t.names() == ["A.PNG", "B.PNG"]);
        t.until("it is asked", |t| t.drives.asked("/net") > 0);
        // the slideshow goes on without it
        assert!(!t.offered.slideshow_is_read(&t.conf));
        // (the near one is read a second time, for it was asked for while it was read)
        t.until("it has the near one", |t| t.offered.slideshow(&t.conf) == ["/near/a.png", "/near/b.png"].map(PathBuf::from));
        assert_eq!((t.drives.asked("/net"), t.offered.gone(&t.conf)), (1, vec![]), "one thread for it, however often it is asked for");
        // it answers after all, in its place; and it is read again, for it was asked for meanwhile
        t.drives.answer("/net", &["far.png"]);
        t.until("it is read again", |t| t.drives.asked("/net") == 2 && t.offered.slideshow_is_read(&t.conf));
        assert_eq!(t.names(), ["FAR.PNG", "A.PNG", "B.PNG"]);
        assert_eq!(t.offered.slideshow(&t.conf).len(), 3);
    }

    #[test]
    fn what_was_there_is_offered_until_a_folder_has_answered() {
        let mut t = Test::new(&["/mine"]);
        t.drives.answer("/mine", &["a.png"]);
        t.offered.look(&t.conf, false);
        t.until("it is read", |t| t.names() == ["A.PNG"]);
        t.until("all are", |t| t.offered.slideshow_is_read(&t.conf));
        t.drives.has.lock().unwrap().remove(Path::new("/mine"));
        t.offered.look(&t.conf, false);
        assert_eq!((t.names(), t.offered.slideshow(&t.conf)), (vec!["A.PNG".to_string()], vec![]));
        t.drives.has.lock().unwrap().insert("/mine".into(), Has::default());
        t.drives.more.notify_all();
        t.until("it is gone", |t| t.offered.gone(&t.conf) == [PathBuf::from("/mine")]);
        assert_eq!(t.names(), [""; 0]);
        // a folder that is not mine any more is forgotten
        t.conf.folders.clear();
        t.offered.look(&t.conf, false);
        assert!(!t.offered.folders.contains_key(Path::new("/mine")));
    }

    #[test]
    fn a_folder_is_read_with_its_pictures_names() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-offered-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sea.jpg"), "").unwrap();
        let has = read(&dir);
        assert_eq!(has, Has { there: true, pictures: vec![(dir.join("sea.jpg"), yggdrasil_conf::wallfacts::name(&dir.join("sea.jpg")))] });
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read(&dir), Has::default());
    }
}
