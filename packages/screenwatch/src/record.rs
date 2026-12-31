//! What is written down about the last time a screen stood still: `~/.local/state/yggdrasil/screenwatch`, "key = value" lines. It
//! is on the disk before anything is told, since the computer may be switched off at the button next.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// How it ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum End {
    /// It has not, as far as anybody wrote down: it stands still now, or the session or the computer ended with it.
    #[default]
    Open,
    /// The screen shows frames again.
    Back,
    /// Not known: the computer slept, another terminal had the screens, or the compositor stopped saying anything of it.
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    /// when the first screen stopped, and when it was last seen so (seconds since 1970)
    pub since: u64,
    pub last: u64,
    pub screens: Vec<String>,
    /// the titles of the open windows when the compositor last told them, and when that was (0: it never did)
    pub windows: Vec<String>,
    pub asked: u64,
    /// this start of the computer, and the compositor's process
    pub boot: String,
    pub pid: u32,
    pub end: End,
    /// the next sign-in has said so
    pub told: bool,
}

const WORDS: [(End, &str); 3] = [(End::Open, "open"), (End::Back, "back"), (End::Unknown, "unknown")];

impl Record {
    pub fn text(&self) -> String {
        let end = WORDS.iter().find(|(e, _)| *e == self.end).map_or("", |(_, w)| w);
        let mut t = format!(
            "since = {}\nlast = {}\nboot = {}\npid = {}\nend = {end}\ntold = {}\nasked = {}\n",
            self.since, self.last, self.boot, self.pid, self.told, self.asked
        );
        for (key, list) in [("screen", &self.screens), ("window", &self.windows)] {
            for v in list {
                // (a title is the program's to choose: it stays on its line)
                let v: String = v.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
                t += &format!("{key} = {v}\n");
            }
        }
        t
    }

    pub fn parse(text: &str) -> Option<Record> {
        let mut r = Record::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once(" = ")) {
            match k {
                "since" => r.since = v.parse().ok()?,
                "last" => r.last = v.parse().ok()?,
                "asked" => r.asked = v.parse().ok()?,
                "pid" => r.pid = v.parse().ok()?,
                "told" => r.told = v == "true",
                "boot" => r.boot = v.into(),
                "end" => r.end = WORDS.iter().find(|(_, w)| *w == v)?.0,
                "screen" => r.screens.push(v.into()),
                "window" => r.windows.push(v.into()),
                _ => {}
            }
        }
        (r.since > 0 && !r.screens.is_empty()).then_some(r)
    }

    pub fn load(path: &Path) -> Option<Record> {
        Record::parse(&std::fs::read_to_string(path).ok()?)
    }

    /// Written whole, and on the disk when this returns.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("/"));
        std::fs::create_dir_all(dir)?;
        let new = path.with_extension("new");
        // (window titles: nobody else's to read)
        let mut f = std::fs::File::options().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
        f.write_all(self.text().as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&new, path)?;
        std::fs::File::open(dir)?.sync_all()
    }
}

pub fn path() -> Option<PathBuf> {
    let var = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let state = var("XDG_STATE_HOME").or_else(|| Some(var("HOME")?.join(".local/state")))?;
    Some(state.join("yggdrasil/screenwatch"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_again() {
        let r = Record {
            since: 1_798_700_000,
            last: 1_798_700_040,
            screens: vec!["DP-1".into(), "HDMI-A-1".into()],
            windows: vec!["notes.txt = mine".into(), "a\nend = back".into()],
            asked: 1_798_700_015,
            boot: "b1".into(),
            pid: 812,
            end: End::Unknown,
            told: true,
        };
        let dir = std::env::temp_dir().join(format!("ygg-screenwatch-record-{}", std::process::id()));
        let path = dir.join("deep/screenwatch");
        r.save(&path).unwrap();
        // (a line break in a title adds no line)
        let windows = vec!["notes.txt = mine".into(), "a end = back".into()];
        assert_eq!(Record::load(&path), Some(Record { windows, ..r.clone() }));
        for end in [End::Open, End::Back] {
            assert_eq!(Record::parse(&Record { end, ..r.clone() }.text()).unwrap().end, end);
        }
        for bad in ["", "since = 5\n", "since = x\nscreen = DP-1\n", "since = 5\nend = maybe\nscreen = DP-1\n"] {
            assert_eq!(Record::parse(bad), None, "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
