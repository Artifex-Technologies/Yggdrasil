//! The compositor for the panel, through yggdrasil-wm (packages/wm): the bar's desktops, the focused screen, and the program
//! behind a window. The dock's minimize and activate are wlr-foreign-toplevel's (shell.rs).

use yggdrasil_wm::{Desk, Window};

/// The screen that has the focus: its name.
pub fn focused_monitor() -> Option<String> {
    Desk::detect()?.focused_screen().map(|s| s.name)
}

/// The Steam game number of the program behind a window with this app id (from the compositor's window list, which has the
/// program's process id), for a window no desktop entry matches; see `apps::steam_game_in`.
pub fn steam_game_of(app_id: &str) -> Option<String> {
    let pid = Desk::detect()?.windows().into_iter().find(|w| w.class.eq_ignore_ascii_case(app_id))?.pid?;
    crate::apps::steam_game_in(&std::fs::read(format!("/proc/{pid}/environ")).ok()?)
}

/// Shows desktop `id`.
pub fn show_desktop(id: &str) {
    if let Some(d) = Desk::detect() {
        d.show_desktop(id);
    }
}

/// Removes desktop `id` the way the bar always did: its windows move to the desktop before it (the one after, for the first),
/// and the emptied workspace goes away by itself once it is not shown.
pub fn remove_desktop(id: &str, desktops: &[crate::status::Desktop]) {
    let Some(i) = desktops.iter().position(|d| d.id == id) else { return };
    let to = if i > 0 {
        desktops[i - 1].id.clone()
    } else if desktops.len() > 1 {
        desktops[1].id.clone()
    } else {
        return;
    };
    let Some(d) = Desk::detect() else { return };
    for w in windows_on(&d.windows(), id) {
        d.send_to_desktop(&w, &to);
    }
    d.show_desktop(&to);
}

fn windows_on(windows: &[Window], id: &str) -> Vec<String> {
    let id: i64 = id.parse().unwrap_or(0);
    windows.iter().filter(|w| w.workspace == Some(id)).map(|w| w.id.clone()).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_windows_of_a_desktop_are_found() {
        // the compositor's `clients` lines: id, app id, title, place, size, workspace, states, output, process id
        let c: Vec<yggdrasil_wm::Window> = [("11", 2), ("12", 1), ("13", 2)]
            .iter()
            .filter_map(|(id, ws)| yggdrasil_wm::own::parse_client(&format!("{id}\ta\t\t0,0\t800x600\t{ws}\tfloating\tDP-1\t0")))
            .collect();
        assert_eq!(super::windows_on(&c, "2"), ["11", "13"]);
    }
}
