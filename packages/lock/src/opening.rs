//! How the lock screen opens after the right password: the falling characters fade away, the paper doors slide open. The lock has to
//! end at once then (yggdrasil-idle takes it for locked as long as it runs), and nothing of it is shown once the session is unlocked.
//! So the start screen's program does it (`yggdrasil-splash --opening`), as a surface over the desktop that takes no click and no key.
//!
//! The lock starts it while the password is checked, and puts the pictures into memory they share. With the right password it says
//! so, the other program hands them to the compositor and says that it did, and the lock unlocks: the screen looks the same before
//! and after. That program's standard input is the memory, its standard output the line between the two. When the line ends before
//! that word came, it ends too, having shown nothing. A program that is not there, or slow, leaves the desktop there at once.

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use memmap2::{Mmap, MmapMut};

use crate::rain;

/// The desktop waits this long at most for the other program (longer in the compositor's tests, whose computer may be busy).
const PATIENCE: Duration = Duration::from_millis(if cfg!(feature = "test-auth") { 5000 } else { 250 });

/// A part of a screen's picture that slides away, to the edge it is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// A screen by the compositor's name for it. In the shared memory: the whole picture, then each leaf's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub name: String,
    pub size: (u32, u32),
    pub leaves: Vec<Leaf>,
}

impl Screen {
    fn to_args(&self) -> [String; 2] {
        let mut text = format!("{},{}", self.size.0, self.size.1);
        for l in &self.leaves {
            text.push_str(&format!(" {},{},{},{}", l.x, l.y, l.w, l.h));
        }
        [self.name.clone(), text]
    }

    fn of_args(name: &str, text: &str) -> Option<Screen> {
        let mut parts = text.split(' ').map(|p| p.split(',').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>());
        let &[w, h] = parts.next()??.as_slice() else { return None };
        let leaf = |p: Option<Vec<u32>>| match p?.as_slice() {
            &[x, y, lw, lh] if x.checked_add(lw)? <= w && y.checked_add(lh)? <= h => Some(Leaf { x, y, w: lw, h: lh }),
            _ => None,
        };
        Some(Screen { name: name.into(), size: (w, h), leaves: parts.map(leaf).collect::<Option<_>>()? })
    }
}

/// Where in the memory a picture is (0: the whole one, then the leaves), and how long all of them are.
fn place(screens: &[Screen], screen: usize, part: usize) -> (usize, usize) {
    let bytes = |w: u32, h: u32| w as usize * h as usize * 4;
    let sizes = |s: &Screen| std::iter::once(bytes(s.size.0, s.size.1)).chain(s.leaves.iter().map(|l| bytes(l.w, l.h))).collect::<Vec<_>>();
    let before: usize = screens[..screen].iter().flat_map(sizes).sum();
    match screens.get(screen).map(sizes) {
        Some(own) => (before + own[..part].iter().sum::<usize>(), own[part]),
        None => (before, 0),
    }
}

/// The lock's half.
pub struct Opening {
    child: Child,
    line: UnixStream,
    map: MmapMut,
    pub screens: Vec<Screen>,
    told: bool,
}

impl Opening {
    pub fn start(program: &std::path::Path, screens: Vec<Screen>) -> Option<Opening> {
        let fd = rustix::fs::memfd_create(c"yggdrasil-opening", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        rustix::fs::ftruncate(&fd, place(&screens, screens.len(), 0).0 as u64).ok()?;
        let file = std::fs::File::from(fd);
        // SAFETY: only this program writes into the file, and nobody makes it shorter
        let map = unsafe { MmapMut::map_mut(&file) }.ok()?;
        let (line, theirs) = UnixStream::pair().ok()?;
        line.set_read_timeout(Some(PATIENCE)).ok()?;
        let mut command = Command::new(program);
        command.arg("--opening").args(screens.iter().flat_map(Screen::to_args));
        let child = command.stdin(file).stdout(Stdio::from(OwnedFd::from(theirs))).spawn().ok()?;
        Some(Opening { child, line, map, screens, told: false })
    }

    /// The bytes (B, G, R, A) of a picture: the whole one of a screen (0), or a leaf's (1 ...).
    pub fn picture(&mut self, screen: usize, part: usize) -> &mut [u8] {
        let (at, len) = place(&self.screens, screen, part);
        &mut self.map[at..at + len]
    }

    /// The pictures are to be shown; comes back when the compositor has them.
    pub fn go(mut self) {
        self.told = self.line.write_all(b"g").is_ok() && self.line.read(&mut [0]).is_ok_and(|n| n == 1);
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        if !self.told {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// The other program's half.
pub struct Shown {
    map: Mmap,
    pub screens: Vec<Screen>,
}

impl Shown {
    /// What the lock gave: `args` are those behind `--opening`.
    pub fn read(args: &[String], memory: &std::fs::File) -> Option<Shown> {
        let (pairs, []) = args.as_chunks::<2>() else { return None };
        let screens = pairs.iter().map(|[name, text]| Screen::of_args(name, text)).collect::<Option<Vec<_>>>()?;
        // SAFETY: the lock writes into it only until it says that the pictures are to be shown, and never makes it shorter
        let map = unsafe { Mmap::map(memory) }.ok()?;
        (map.len() == place(&screens, screens.len(), 0).0 && !screens.is_empty()).then_some(Shown { map, screens })
    }

    /// How long it takes: doors are slower than a fade.
    pub fn time(&self) -> Duration {
        Duration::from_millis(if self.screens.iter().any(|s| !s.leaves.is_empty()) { 700 } else { 500 })
    }

    /// A screen's picture into a buffer of its size, `t` of the way (0 to 1): the whole grows fainter, the leaves are pushed aside.
    pub fn draw(&self, screen: usize, to: &mut [u8], t: f32) {
        let part = |n: usize| {
            let (at, len) = place(&self.screens, screen, n);
            &self.map[at..at + len]
        };
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let s = &self.screens[screen];
        // (gone a little before the doors are)
        let end = if s.leaves.is_empty() { 1.0 } else { 0.75 };
        let k = (256.0 * (1.0 - ease((t / end).clamp(0.0, 1.0)))) as u32;
        to.copy_from_slice(part(0));
        rain::fade(to, k);
        let (row, away) = (s.size.0 as usize * 4, ease(t.clamp(0.0, 1.0)));
        for (n, l) in s.leaves.iter().enumerate() {
            let gone = (l.w as f32 * away).round() as usize * 4;
            // what is left of it: the left one's right side, the right one's left side
            let (from, at) = if l.x == 0 { (gone, 0) } else { (0, l.x as usize * 4 + gone) };
            let len = l.w as usize * 4 - gone;
            if len == 0 {
                continue;
            }
            for (y, line) in part(n + 1).chunks_exact(l.w as usize * 4).enumerate() {
                let at = (l.y as usize + y) * row + at;
                for (d, s) in to[at..at + len].as_chunks_mut::<4>().0.iter_mut().zip(line[from..from + len].as_chunks::<4>().0) {
                    rain::over(d, s);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Vec<Screen> {
        let leaf = |x, w| Leaf { x, y: 1, w, h: 2 };
        vec![
            Screen { name: "DP-1".into(), size: (8, 4), leaves: vec![leaf(0, 4), leaf(6, 2)] },
            Screen { name: "a b,c".into(), size: (2, 2), leaves: vec![] },
        ]
    }

    fn args(screens: &[Screen]) -> Vec<String> {
        screens.iter().flat_map(Screen::to_args).collect()
    }

    fn memory(len: usize) -> std::fs::File {
        let fd = rustix::fs::memfd_create(c"test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, len as u64).unwrap();
        std::fs::File::from(fd)
    }

    #[test]
    fn the_other_program_reads_what_the_lock_wrote() {
        let len = (8 * 4 + 4 * 2 + 2 * 2 + 2 * 2) * 4;
        assert_eq!(place(&two(), 0, 2), ((8 * 4 + 4 * 2) * 4, 2 * 2 * 4));
        assert_eq!(place(&two(), 1, 0), (len - 16, 16));
        assert_eq!(Shown::read(&args(&two()), &memory(len)).unwrap().screens, two());
        // not what it should be: nothing is shown
        assert!(Shown::read(&args(&two()), &memory(len - 1)).is_none(), "shorter than the pictures");
        assert!(Shown::read(&[], &memory(16)).is_none());
        assert!(Shown::read(&args(&two())[..3], &memory(len)).is_none());
        for text in ["", "8", "8,4,", "8,4 1,2,3", "8,4 5,0,4,1", "8,4 0,3,1,2", "8,x", "8,4 4294967295,0,2,1"] {
            assert_eq!(Screen::of_args("x", text), None, "{text}");
        }
    }

    #[test]
    fn the_doors_slide_to_their_edges_and_the_rest_fades() {
        let screens = two();
        let mut file = memory(place(&screens, 2, 0).0);
        // the picture is white, the left leaf counts its columns in blue, the right one in green
        let leaf = |channel: usize, w: u8| {
            let column = move |x: u8| {
                let mut px = [0, 0, 0, 255];
                px[channel] = x + 1;
                px
            };
            (0..2).flat_map(move |_| (0..w).flat_map(column)).collect::<Vec<u8>>()
        };
        file.write_all(&[vec![255; 128], leaf(0, 4), leaf(1, 2), vec![200; 16]].concat()).unwrap();
        let shown = Shown::read(&args(&screens), &file).unwrap();
        let at = |t: f32| {
            let mut p = vec![9; 128];
            shown.draw(0, &mut p, t);
            // the second row, a pixel each
            p[32..64].as_chunks::<4>().0.to_vec()
        };
        let (b, g, white) = (|n| [n, 0, 0, 255], |n| [0, n, 0, 255], [255; 4]);
        assert_eq!(at(0.0), [b(1), b(2), b(3), b(4), white, white, g(1), g(2)], "as the lock screen was");
        let half = at(0.5);
        assert_eq!(half[..2], [b(3), b(4)], "the left one goes to the left");
        assert_eq!(half[7], g(1), "the right one to the right");
        assert!(half[4][3] < 128 && half[4][3] > 0 && half[4] == [half[4][3]; 4], "{half:?}");
        assert_eq!(at(1.0), [[0; 4]; 8], "nothing of it is left");
        assert_eq!(shown.time(), Duration::from_millis(700));
        let mut p = vec![9; 16];
        shown.draw(1, &mut p, 0.0);
        assert_eq!(p, [200; 16]);
    }

    /// A stand-in for the other program, in shell: `$1` ... are its arguments.
    fn stand_in(name: &str, does: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("ygg-opening-{}-{name}", std::process::id()));
        std::fs::write(&p, format!("#!/bin/sh\n{does}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        p
    }

    /// (another test's child can hold the file open for writing for a moment: ETXTBSY)
    fn start(program: &std::path::Path, screens: Vec<Screen>) -> Opening {
        (0..200)
            .find_map(|_| Opening::start(program, screens.clone()).or_else(|| (std::thread::sleep(Duration::from_millis(5)), None).1))
            .expect("started")
    }

    #[test]
    fn the_lock_waits_for_the_pictures_but_not_for_long() {
        let screens = vec![Screen { name: "DP-1".into(), size: (2, 1), leaves: vec![] }];
        let took = |program: &std::path::Path, patience: Duration| {
            let mut o = start(program, screens.clone());
            o.line.set_read_timeout(Some(patience)).unwrap();
            o.picture(0, 0).copy_from_slice(b"pictures");
            let (pid, t) = (o.child.id(), std::time::Instant::now());
            o.go();
            (pid, t.elapsed())
        };
        let runs = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
        // one that answers (and got the word, the memory and the arguments) goes on by itself
        let out = std::env::temp_dir().join(format!("ygg-opening-{}-out", std::process::id()));
        let good = stand_in(
            "good",
            &format!(
                "exec 3<&1; w=$(head -c 1 <&3); echo \"$w $* $(head -c 8)\" > '{}'; printf t; sleep 0.5; echo >> '{0}'",
                out.display()
            ),
        );
        // (a busy computer takes its time to start a shell)
        let (_, t) = took(&good, Duration::from_secs(30));
        assert!(t < Duration::from_secs(25), "{t:?}");
        assert_eq!(std::fs::read_to_string(&out).unwrap().trim_end(), "g --opening DP-1 2,1 pictures");
        let ended = || std::fs::read_to_string(&out).unwrap().ends_with("\n\n");
        assert!((0..500).any(|_| ended() || (std::thread::sleep(Duration::from_millis(20)), false).1), "it was not ended");
        // one that never answers is ended after a quarter second
        let slow = stand_in("slow", "exec sleep 20");
        let (pid, t) = took(&slow, PATIENCE);
        assert!(t >= PATIENCE && t < Duration::from_secs(10) && !runs(pid), "{t:?}");
        assert_eq!(start(&slow, screens.clone()).line.read_timeout().unwrap(), Some(PATIENCE), "as it is started, too");
        // one that ends without a word has shown nothing, and nothing of it is left
        let gone = stand_in("gone", "exit 0");
        let (pid, t) = took(&gone, Duration::from_secs(30));
        assert!(t < Duration::from_secs(25) && !runs(pid), "{t:?}");
        // and one that takes the word, closes its end without another and goes on is ended: that is no answer
        let mute = stand_in("mute", "exec 3<&1; head -c 1 <&3 > /dev/null; exec 3>&- >&-; exec sleep 20");
        let (pid, t) = took(&mute, Duration::from_secs(30));
        assert!(t < Duration::from_secs(19) && !runs(pid), "{t:?}");
        // one that is not wanted any more (a wrong password, another screen) at once
        let o = start(&slow, screens.clone());
        let pid = o.child.id();
        drop(o);
        assert!(!runs(pid));
        assert!(Opening::start(std::path::Path::new("/no/such/program"), screens.clone()).is_none());
        for p in [good, slow, gone, mute, out] {
            let _ = std::fs::remove_file(p);
        }
    }
}
