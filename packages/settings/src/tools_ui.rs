//! System > Tools: the system's own tools in one place, as Windows Tools gathers them. Each row is shown only when its program
//! is installed (Labyrinth OS and LykanOS may ship different sets), and Open starts it in a window of its own, in a process
//! group of its own, so it stays open when Settings is closed.
//!
//! A debug build with a fixture (fixture.rs) takes the programs in its `tools` as the ones installed and starts nothing.

use std::path::Path;
use std::process::{Command, Stdio};

use eframe::egui;
use yggdrasil_ui::theme::Palette;

use crate::ui;

/// One of the system's tools: its program in /usr/bin, its name and what it is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool {
    pub program: &'static str,
    pub title: &'static str,
    pub what: &'static str,
}

/// Every tool the page knows, in the order it lists them.
pub const TOOLS: [Tool; 2] = [
    Tool {
        program: "yggdrasil-taskmanager",
        title: "Task Manager",
        what: "Apps and processes, performance, startup apps, users and services (Ctrl + Shift + Esc)",
    },
    Tool {
        program: "yggdrasil-events",
        title: "Event Viewer",
        what: "The system's logs: errors and warnings, sign-ins and sudo, updates, the kernel and each service",
    },
];

/// The tools of `all` that `installed` says are there, in their order.
pub fn shown(all: &[Tool], installed: impl Fn(&str) -> bool) -> Vec<Tool> {
    all.iter().copied().filter(|t| installed(t.program)).collect()
}

/// Whether a program is installed: it is in /usr/bin (a fixture's `tools` in a made-up system).
pub fn installed(program: &str) -> bool {
    match crate::fixture::get() {
        Some(f) => f.tools.iter().any(|t| t == program),
        None => Path::new("/usr/bin").join(program).is_file(),
    }
}

/// Starts a tool in a window of its own, detached from Settings; a thread waits for it so it never lingers as a zombie.
pub fn open(program: &str) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    if crate::fixture::get().is_some() {
        return Err("A made-up system (a fixture): nothing is started.".into());
    }
    let mut child = Command::new(Path::new("/usr/bin").join(program))
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{program} could not be started: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// The page: a row for each installed tool with Open, or a line saying there is none. Err carries what went wrong opening one.
pub fn page(ui: &mut egui::Ui, pal: &Palette) -> Result<(), String> {
    let tools = shown(&TOOLS, installed);
    let mut result = Ok(());
    ui.add_space(4.0);
    if tools.is_empty() {
        ui::footnote(ui, pal, "None of the system's tools is installed. Agora has them under Apps.");
        return result;
    }
    ui::group(ui, pal, None, |ui| {
        for (n, t) in tools.iter().enumerate() {
            ui::row(ui, pal, n == 0, t.title, Some(t.what), |ui| {
                if ui::quiet(ui, pal, "Open").on_hover_text(format!("Opens {} in its own window", t.title)).clicked() {
                    result = open(t.program);
                }
            });
        }
    });
    ui::footnote(ui, pal, "Each tool opens in a window of its own and stays open when Settings is closed.");
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_tools_are_listed_in_order() {
        let none = shown(&TOOLS, |_| false);
        assert!(none.is_empty());
        let both = shown(&TOOLS, |_| true);
        assert_eq!(both.iter().map(|t| t.title).collect::<Vec<_>>(), ["Task Manager", "Event Viewer"]);
        let events_only = shown(&TOOLS, |p| p == "yggdrasil-events");
        assert_eq!(events_only.iter().map(|t| t.program).collect::<Vec<_>>(), ["yggdrasil-events"]);
    }

    /// The desktop's fixture (the screenshots' made-up system) has both installed, the laptop's neither.
    #[test]
    fn the_fixtures_say_which_tools_are_installed() {
        let read = |name: &str| -> crate::fixture::Fixture {
            let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        let desktop = read("system.json");
        assert_eq!(shown(&TOOLS, |p| desktop.tools.iter().any(|t| t == p)).len(), 2);
        let laptop = read("laptop.json");
        assert!(shown(&TOOLS, |p| laptop.tools.iter().any(|t| t == p)).is_empty());
    }

    #[test]
    fn every_tool_is_a_program_name_in_usr_bin() {
        for t in TOOLS {
            assert!(!t.program.is_empty() && !t.program.contains('/'), "{}", t.program);
            assert!(!t.title.is_empty() && !t.what.is_empty());
        }
    }
}
