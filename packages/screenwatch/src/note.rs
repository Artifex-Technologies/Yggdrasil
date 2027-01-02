//! The compositor's note, `$XDG_RUNTIME_DIR/yggdrasil-compositor-stuck` (packages/compositor/src/ladder.rs, `StuckNote`): "pid", a
//! tab and its process number, then a line a screen: its name, a tab, and for how many seconds no new frame had got to it when the note
//! was written: the driver lost one, or refuses them. It writes it anew about every ten seconds, and removes it when frames come.

use std::time::Duration;

pub const NAME: &str = "yggdrasil-compositor-stuck";

/// More screens than any computer has.
const MOST: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub pid: u32,
    /// each screen and how long it had been stuck when the note was written
    pub screens: Vec<(String, Duration)>,
}

/// None: this is no such note (one line that cannot be read makes all of it none).
pub fn parse(text: &str) -> Option<Note> {
    let mut lines = text.lines();
    let pid = lines.next()?.strip_prefix("pid\t")?.parse().ok().filter(|p| *p > 0)?;
    let screens: Vec<_> = lines.take(MOST + 1).map(screen).collect::<Option<_>>()?;
    (!screens.is_empty() && screens.len() <= MOST).then_some(Note { pid, screens })
}

fn screen(line: &str) -> Option<(String, Duration)> {
    let (name, secs) = line.split_once('\t')?;
    let plain = !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    Some((plain.then(|| name.to_string())?, Duration::try_from_secs_f64(secs.parse().ok()?).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_read_whole_or_not_at_all() {
        let secs = Duration::from_secs_f64;
        let two = Note { pid: 812, screens: vec![("DP-1".into(), secs(12.4)), ("HDMI-A-1".into(), secs(2.0))] };
        assert_eq!(parse("pid\t812\nDP-1\t12.4\nHDMI-A-1\t2.0\n"), Some(two));
        for bad in [
            "",
            "pid\t812\n",
            "pid\t0\nDP-1\t2.0\n",
            // (a compositor from before the process number)
            "DP-1\t12.4\n",
            "pid\t812\nDP-1\n",
            "pid\t812\nDP-1\t-3\n",
            "pid\t812\nDP-1\tNaN\n",
            "pid\t812\nDP-1\tinf\n",
            "pid\t812\nDP 1; rm\t3.0\n",
            "pid\t812\n\t3.0\n",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        assert_eq!(parse(&format!("pid\t812\n{}", "DP-1\t3.0\n".repeat(65))), None);
    }
}
