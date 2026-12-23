//! What joined the operating system: packages that are part of it and that this computer does not have. An update brings
//! newer versions of what is installed, never a package that is new to the system; Agora installs these after its full
//! update, and Settings says that they wait. Which they are is for the operating system to say: the `joined` command of its
//! `packages` integration (docs/INTEGRATIONS.md) prints their names.

use std::process::{Command, Stdio};

/// The names the command prints, one a line: plain ones only, since they go to pacman, and none when it does not end well (it
/// says why on standard error, which is this program's own).
pub fn names(command: &[String]) -> Vec<String> {
    let said = Command::new(&command[0]).args(&command[1..]).stderr(Stdio::inherit()).output();
    let said = said.ok().filter(|o| o.status.success());
    let text = said.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().map(str::trim).filter(|n| !n.is_empty() && crate::plain_update(n, "", "")).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// YGG-353: the names go to pacman, so only plain ones count; and a command that does not end well could not tell, so
    /// nothing it printed counts.
    #[test]
    fn only_plain_names_of_a_command_that_ended_well_count() {
        let says = |script: &str| names(&["/bin/sh".to_string(), "-c".into(), script.into()]);
        assert_eq!(says("echo saga-git; echo gparted"), ["saga-git", "gparted"]);
        assert_eq!(says("echo --noconfirm; echo 'two words'; echo /tmp/a.pkg.tar.zst; echo; echo ' fine '"), ["fine"]);
        assert!(says("echo saga-git; exit 2").is_empty());
        assert!(names(&["/nowhere/os-apps".to_string(), "joined".into()]).is_empty(), "the command is not there");
    }
}
