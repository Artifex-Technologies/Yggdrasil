//! `yggdrasil-spell watch` in a home of its own. It is one test: a program that was just written cannot be started while another thread
//! starts one, too.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Home {
    dir: PathBuf,
    watch: Option<Child>,
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Some(c) = &mut self.watch {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait(what: &str, mut until: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !until() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has(list: &Path, word: &str) -> bool {
    std::fs::read_to_string(list).unwrap_or_default().lines().any(|l| l.split('\t').next() == Some(word))
}

#[test]
fn a_list_written_while_the_lists_are_read_counts() {
    // (the lists of the computer itself: an account that runs these tests must not change what it offers there)
    if Path::new("/var/lib/yggdrasil/spell/offered").exists() {
        eprintln!("skipped: this computer has a shared word list");
        return;
    }
    let dir = std::env::temp_dir().join(format!("ygg-spell-watch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut home = Home { dir: dir.clone(), watch: None };
    // two profiles of Firefox, read one after the other. The second one's list is a pipe: who reads it waits for the test
    let profile = |name: &str| {
        let p = dir.join(".mozilla/firefox").join(name);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("prefs.js"), "").unwrap();
        p.join("persdict.dat")
    };
    let (list, pipe) = (profile("a"), profile("b"));
    std::fs::write(&list, "Fylgja\n").unwrap();
    assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let program = dir.join("yggdrasil-spell");
    std::fs::copy(env!("CARGO_BIN_EXE_yggdrasil-spell"), &program).unwrap();
    let mut cmd = Command::new(&program);
    cmd.arg("watch").env_clear().env("HOME", &dir).env("LANG", "C").stdin(Stdio::null());
    home.watch = Some(cmd.spawn().unwrap());

    // (opens once the other end is open: the first list has been read by then)
    let held = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
    std::fs::write(&list, "Fylgja\nHeimdall\n").unwrap();
    std::fs::remove_file(&pipe).unwrap();
    drop(held);
    let words = dir.join(".local/share/yggdrasil/spell/words.txt");
    wait("the word written in between", || has(&words, "Heimdall"));
    wait("the other app's list", || has(&pipe, "Heimdall"));
    assert!(has(&list, "Heimdall") && has(&words, "Fylgja"));

    // it is quiet now: neither what it wrote itself nor another file in those folders starts a round (each writes the list anew)
    std::thread::sleep(Duration::from_millis(500));
    let written = || std::fs::metadata(&words).map(|m| (m.ino(), m.modified().unwrap())).unwrap();
    let last = written();
    std::fs::write(list.with_file_name("prefs.js"), "changed").unwrap();
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(written(), last, "it writes its list without a reason");

    // an app's list still does
    std::fs::write(&list, "Fylgja\nHeimdall\nSarina\n").unwrap();
    wait("a word added later", || has(&pipe, "Sarina"));

    // an update replaces the program: it ends, to be started anew (yggdrasil-spell.service)
    let new = dir.join("new");
    std::fs::copy(&program, &new).unwrap();
    std::fs::rename(&new, &program).unwrap();
    let mut code = None;
    wait("the end after an update", || {
        code = home.watch.as_mut().unwrap().try_wait().unwrap();
        code.is_some()
    });
    assert_eq!(code.unwrap().code(), Some(75));
}
