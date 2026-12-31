//! Free up space's past cleanups: the day, what was freed and the kinds, never a file's name. A line for each in
//! `$XDG_STATE_HOME/yggdrasil/cleanups` (`2026-12-30 14200000000 caches,logs`), the newest last, readable only by its owner.

use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use yggdrasil_cleanup::{Kind, Outcome};

/// How many are kept.
const KEPT: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct Past {
    pub day: String,
    pub freed: u64,
    pub kinds: Vec<Kind>,
}

impl Past {
    /// A cleaning that ended today. None when it did nothing.
    pub fn of(all: &[Outcome]) -> Option<Past> {
        let did = all.iter().filter(|o| o.freed > 0 || o.moved > 0 || o.points > 0);
        let kinds: Vec<Kind> = did.map(|o| o.kind).collect();
        let day = jiff::Zoned::now().date().to_string();
        (!kinds.is_empty()).then(|| Past { day, freed: all.iter().map(|o| o.freed).sum(), kinds })
    }

    /// A line of the file. A kind that is not known (a newer Settings wrote it) is left out.
    pub fn parse(line: &str) -> Option<Past> {
        let mut words = line.split(' ');
        let (day, freed, kinds) = (words.next()?, words.next()?.parse().ok()?, words.next()?);
        day.parse::<jiff::civil::Date>().ok()?;
        let kinds = kinds.split(',').filter_map(|w| Kind::ALL.into_iter().find(|k| k.word() == w)).collect();
        Some(Past { day: day.into(), freed, kinds })
    }

    fn line(&self) -> String {
        let kinds: Vec<&str> = self.kinds.iter().map(|k| k.word()).collect();
        format!("{} {} {}\n", self.day, self.freed, kinds.join(","))
    }
}

/// The file, in the state folder that `var` names.
pub fn path(home: &Path, var: Option<std::ffi::OsString>) -> PathBuf {
    let state = var.map(PathBuf::from).filter(|p| p.is_absolute());
    state.unwrap_or_else(|| home.join(".local/state")).join("yggdrasil/cleanups")
}

/// The past cleanups, the newest first.
pub fn load(path: &Path) -> Vec<Past> {
    let mut all: Vec<Past> = std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(Past::parse).collect();
    all.reverse();
    all
}

/// Adds one and gives them all, the newest first. Written as a whole, beside the file and then in its place.
pub fn add(path: &Path, new: Past) -> io::Result<Vec<Past>> {
    let mut all = load(path);
    all.insert(0, new);
    all.truncate(KEPT);
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let beside = dir.join(format!(".cleanups.{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&beside)?;
    f.write_all(all.iter().rev().map(Past::line).collect::<String>().as_bytes())?;
    std::fs::rename(&beside, path)?;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn past_cleanups_are_kept_without_names() {
        let home = std::env::temp_dir().join(format!("ygg-cleanups-{}", std::process::id()));
        let file = path(&home, Some("not/absolute".into()));
        assert_eq!(file, home.join(".local/state/yggdrasil/cleanups"));
        assert_eq!(path(&home, Some("/state".into())), Path::new("/state/yggdrasil/cleanups"));
        assert!(load(&file).is_empty());
        let trash =
            Outcome { freed: 7, failed: vec!["Secret plan.odt: it belongs to root".into()], failed_count: 1, ..Outcome::new(Kind::Trash) };
        let points = Outcome { points: 3, ..Outcome::new(Kind::RestorePoints) };
        let nothing = Outcome { failed_count: 1, ..Outcome::new(Kind::Logs) };
        assert_eq!(Past::of(std::slice::from_ref(&nothing)), None);
        let past = Past::of(&[trash, nothing, points]).unwrap();
        assert_eq!((past.freed, past.kinds.as_slice()), (7, &[Kind::Trash, Kind::RestorePoints][..]));
        for n in 0..60 {
            add(&file, Past { freed: n, ..past.clone() }).unwrap();
        }
        let all = load(&file);
        assert_eq!((all.len(), all[0].freed, all[49].freed), (50, 59, 10));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("Secret") && text.ends_with(" 59 trash,restore-points\n"), "{text}");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        // what is not understood is passed over
        std::fs::write(&file, "nonsense\n2026-12-30 5 caches,something-new\n2026-99-99 5 caches\n\n").unwrap();
        assert_eq!(load(&file), [Past { day: "2026-12-30".into(), freed: 5, kinds: vec![Kind::Caches] }]);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
