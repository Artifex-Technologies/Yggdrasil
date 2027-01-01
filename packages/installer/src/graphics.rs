//! The Summary's Graphics line: what the OS's own program says of this computer's graphics chips and the drivers they will get
//! (`graphics = PROGRAM ARGUMENTS` in the installer integration; docs/INSTALLER.md). The OS chooses the drivers, so only it knows.
use std::process::{Command, Stdio};

/// Chips named, and the longest line taken: the Summary is a page for people, whatever the program writes.
const MOST: usize = 4;
const LONGEST: usize = 240;
const NOTE: &str = "NOTE:";

/// What the program said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Graphics {
    /// One line for each chip: "NVIDIA, driver nvidia-open".
    pub chips: Vec<String>,
    /// What to know before the install: a card no driver is there for.
    pub notes: Vec<String>,
}

/// The program's output: a line for each chip, and those that begin with `NOTE:` as notes.
pub fn read(text: &str) -> Graphics {
    let mut g = Graphics::default();
    for line in text.lines() {
        let line: String = yggdrasil_ui::lookalike::visible(line).chars().take(LONGEST).collect();
        let (list, words) = match line.trim().strip_prefix(NOTE) {
            Some(rest) => (&mut g.notes, rest.trim()),
            None => (&mut g.chips, line.trim()),
        };
        if !words.is_empty() && list.len() < MOST {
            list.push(words.to_string());
        }
    }
    g
}

/// Runs it, as the user the window runs as. `Err` says why there is nothing to show.
pub fn ask(argv: &[String]) -> Result<Graphics, String> {
    let (program, args) = argv.split_first().ok_or("no program")?;
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("it could not be started: {e}"))?;
    if !out.status.success() {
        return Err(format!("it ended with {}", out.status));
    }
    Ok(read(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_is_a_chip_and_a_note_is_a_note() {
        let g = read("Intel, driver Mesa\n\n  NVIDIA, no driver \nNOTE: this card is too old\nNOTE:\n");
        assert_eq!(g.chips, ["Intel, driver Mesa", "NVIDIA, no driver"]);
        assert_eq!(g.notes, ["this card is too old"]);
        assert_eq!(read(""), Graphics::default());
        // a program that goes on and on fills no page
        let g = read(&format!("{}\n", "x".repeat(10_000)).repeat(50));
        assert_eq!((g.chips.len(), g.chips[0].chars().count()), (MOST, LONGEST));
    }

    #[test]
    fn a_program_that_fails_says_nothing_of_the_chips() {
        let sh = |script: &str| ask(&["/bin/sh".into(), "-c".into(), script.into()]);
        assert_eq!(sh("echo 'AMD, driver Mesa'").unwrap().chips, ["AMD, driver Mesa"]);
        assert_eq!(sh("echo 'AMD, driver Mesa'; exit 3").unwrap_err(), "it ended with exit status: 3");
        assert!(ask(&["/no/such/program".into()]).unwrap_err().starts_with("it could not be started: "));
        assert!(ask(&[]).is_err());
    }
}
